// Standalone interactive acceptance fixture, not an installer or production tool.
// No dependencies; Node.js 22+ on a disposable offline Windows VM only.
import { spawn, spawnSync } from 'node:child_process'
import { createHash, generateKeyPairSync } from 'node:crypto'
import { createReadStream, existsSync, lstatSync, mkdirSync, readFileSync, readdirSync, realpathSync, writeFileSync } from 'node:fs'
import { dirname, join, resolve, sep } from 'node:path'
import { fileURLToPath } from 'node:url'
import { createInterface } from 'node:readline/promises'
import { setTimeout as delay } from 'node:timers/promises'

const SOURCE = '776656d4ffd17b7b8b8ea0e98f863e5908d6f4c0'
const TREE = 'cd09053e8f7ce7c681a078b3f74fccfe40a3cbd9'
const PARENT = '9565d72a0e24c5b6759ee88281bc825c52bd5e3d'
const PROJECT = 'Bridge-fixture-project'
const ROOT = resolve(dirname(fileURLToPath(import.meta.url)))
const INSTALL = join(ROOT,'install')
const DATA = join(ROOT,'fixture-data')
const PROFILE = join(ROOT,'fixture-profile')
const PROJECT_PATH = join(ROOT,PROJECT)
const CONTEXT = join(DATA,'runtime','session.json')
const SHELL = join(INSTALL,'EvoHime.exe')
const CLI = join(INSTALL,'eva.exe')
const requiredImages = ['install/EvoHime.exe','install/evohime-core.exe','install/evohime-supervisor.exe','install/eva.exe','install/resources/app.asar']
const statusFields = ['active_agents','attention_count','capabilities','label','last_scan_ms','observed_at_ms','paused','project_id','queen_status','reason_code','schema_version','survey_stale'].sort()
let shell = null
let io = null
let success = false

function check(condition,label) {
  if(!condition) throw new Error(label)
}
function validRelative(path) {
  if(typeof path!=='string'||path.length===0||path.length>1024||path.includes('\\')||path.startsWith('/')||path.includes(':'))return false
  return path.split('/').every(part=>{
    if(!/^[A-Za-z0-9._ -]{1,255}$/.test(part)||part==='.'||part==='..'||part.endsWith('.')||part.endsWith(' ')||part.startsWith(' '))return false
    const base=part.split('.')[0].trimEnd().toUpperCase()
    return !/^(CON|PRN|AUX|NUL|COM[0-9]|LPT[0-9]|CONIN\$|CONOUT\$)$/.test(base)
  })
}
function ownedPath(path) {
  const full=resolve(path)
  check(full.startsWith(ROOT+sep),'Fixture path is not inside the verified extraction directory.')
  check(!lstatSync(path).isSymbolicLink()&&realpathSync(path)===full,'Fixture path is a symbolic link or alias.')
  return full
}
function windowsPowerShell(script, extra, timeout=30_000) {
  const ps=join(process.env.SystemRoot??process.env.SYSTEMROOT??'C:\\Windows','System32','WindowsPowerShell','v1.0','powershell.exe')
  const result=spawnSync(ps,['-NoProfile','-NonInteractive','-Command',script],{
    env:{SystemRoot:process.env.SystemRoot??process.env.SYSTEMROOT,WINDIR:process.env.WINDIR,...extra},
    encoding:'utf8',timeout,maxBuffer:64*1024,windowsHide:true,shell:false})
  return !result.error&&result.status===0
}
function verifyNoReparsePoints() {
  // Node's symlink check alone does not cover every Windows reparse attribute.
  // Read actual Windows metadata, starting with ancestors, then enumerate
  // one directory at a time; never recurse into an unverified child.
  const script=`
    $ErrorActionPreference='Stop'
    $root=[IO.Path]::GetFullPath($env:EVOHIME_EXACT_FIXTURE_ROOT)
    $ancestors=[System.Collections.Generic.Stack[string]]::new()
    $current=$root
    while ($current) {
      $ancestors.Push($current)
      $current=[IO.Path]::GetDirectoryName($current)
    }
    while ($ancestors.Count -gt 0) {
      $item=Get-Item -LiteralPath ($ancestors.Pop()) -Force
      if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) { exit 1 }
    }
    $stack=[System.Collections.Generic.Stack[string]]::new()
    $stack.Push($root)
    $count=0
    while ($stack.Count -gt 0) {
      $dir=$stack.Pop()
      $item=Get-Item -LiteralPath $dir -Force
      if (-not $item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) { exit 1 }
      foreach ($child in @(Get-ChildItem -LiteralPath $dir -Force)) {
        $count++
        if ($count -gt 8193 -or ($child.Attributes -band [IO.FileAttributes]::ReparsePoint)) { exit 1 }
        if ($child.PSIsContainer) { $stack.Push($child.FullName) }
      }
    }
    exit 0
  `
  check(windowsPowerShell(script,{EVOHIME_EXACT_FIXTURE_ROOT:ROOT}),'Windows fixture ancestry/descendant reparse check failed.')
  check(realpathSync(ROOT)===ROOT,'Fixture root is not the exact canonical directory.')
}
function inventory() {
  const files=new Map()
  const directories=new Set()
  const seen=new Set()
  const stack=[join(ROOT)]
  while(stack.length) {
    const dir=stack.pop()
    for(const entry of readdirSync(dir,{withFileTypes:true})) {
      const full=join(dir,entry.name)
      const relative=full.slice(ROOT.length+1).split(sep).join('/')
      check(validRelative(relative),'Invalid fixture relative path.')
      const folded=relative.toUpperCase()
      check(!seen.has(folded)&&seen.size<8193,'Fixture path collision or inventory bound exceeded.')
      seen.add(folded)
      const stat=lstatSync(full)
      ownedPath(full)
      if(stat.isDirectory()) {directories.add(relative);stack.push(full)}
      else {
        check(stat.isFile()&&Number.isSafeInteger(stat.size)&&stat.size>=0&&stat.size<=512*1024*1024,'Invalid regular fixture file.')
        files.set(relative,{full,size:stat.size,mtime:stat.mtimeMs,ino:stat.ino})
      }
    }
  }
  return {files,directories}
}
async function sha256File(path) {
  const hash=createHash('sha256')
  for await (const chunk of createReadStream(path)) hash.update(chunk)
  return hash.digest('hex')
}
function gitBlobIdentity(path) {
  const stat=lstatSync(path)
  check(stat.size<=128*1024,'Reviewed harness/manual file exceeds bound.')
  const bytes=readFileSync(path)
  return createHash('sha1').update('blob '+bytes.length+'\0').update(bytes).digest('hex')
}
async function verifyPackage() {
  check(/^[A-Za-z]:\\/.test(ROOT),'Fixture root must be a local Windows drive directory.')
  verifyNoReparsePoints()
  const actual=inventory()
  const manifestFile=actual.files.get('manifest.json')
  check(manifestFile&&manifestFile.size<=2*1024*1024,'Fixture manifest exceeds bound or is missing.')
  const manifest=JSON.parse(new TextDecoder('utf-8',{fatal:true}).decode(readFileSync(manifestFile.full)))
  check(manifest.schema===1&&manifest.source_commit===SOURCE&&manifest.source_tree===TREE&&manifest.source_parent===PARENT&&manifest.synthetic_fixture===true&&manifest.unsigned===true,'Wrong fixture source identity.')
  check(Array.isArray(manifest.files)&&manifest.files.length>=requiredImages.length&&manifest.files.length<=4096&&
    Array.isArray(manifest.directories)&&manifest.directories.length<=4096&&
    manifest.payload_files===manifest.files.length&&manifest.payload_directories===manifest.directories.length&&
    Number.isSafeInteger(manifest.payload_bytes)&&manifest.payload_bytes>=0&&manifest.payload_bytes<=2*1024*1024*1024,'Invalid fixture file manifest.')
  const listed=new Set()
  const manifestDirs=new Set()
  const manifestNames=new Set()
  let total=0
  for(const directory of manifest.directories) {
    check(validRelative(directory)&&!manifestNames.has(directory.toUpperCase())&&actual.directories.has(directory),'Fixture directory inventory mismatch.')
    manifestNames.add(directory.toUpperCase());manifestDirs.add(directory)
  }
  for(const entry of manifest.files) {
    check(entry&&typeof entry==='object'&&Object.keys(entry).sort().join(',')==='path,sha256,size'&&
      validRelative(entry.path)&&entry.path.toLowerCase()!=='manifest.json'&&!manifestNames.has(entry.path.toUpperCase())&&
      Number.isSafeInteger(entry.size)&&entry.size>=0&&entry.size<=512*1024*1024&&typeof entry.sha256==='string'&&/^[0-9a-f]{64}$/.test(entry.sha256),'Invalid fixture file manifest.')
    manifestNames.add(entry.path.toUpperCase());listed.add(entry.path)
    const observed=actual.files.get(entry.path)
    check(observed&&observed.size===entry.size,'Fixture file inventory or size mismatch.')
    check(await sha256File(observed.full)===entry.sha256,'Fixture file digest mismatch.')
    const after=lstatSync(observed.full)
    check(after.isFile()&&after.size===observed.size&&after.mtimeMs===observed.mtime&&after.ino===observed.ino,'Fixture file changed during verification.')
    total+=entry.size
    check(total<=2*1024*1024*1024,'Fixture payload exceeds bound.')
  }
  check(total===manifest.payload_bytes&&actual.files.size===listed.size+1&&actual.directories.size===manifestDirs.size,'Fixture contains missing or extra files/directories.')
  for(const name of requiredImages) check(listed.has(name),'Missing required fixture binary.')
  for(const [name,identity] of [['manual-local-assistant-smoke.mjs',manifest.harness_git_blob],['MANUAL-ACCEPTANCE.md',manifest.manual_git_blob]]) {
    check(typeof identity==='string'&&/^[0-9a-f]{40}$/.test(identity)&&listed.has(name)&&gitBlobIdentity(actual.files.get(name).full)===identity,'Reviewed harness/manual Git blob mismatch.')
  }
  for(const path of [DATA,PROFILE,PROJECT_PATH]) check(!existsSync(path),'Fixture is not fresh. Use a new verified extraction in the disposable VM.')
  verifyNoReparsePoints()
  const finalInventory=inventory()
  check(finalInventory.files.size===actual.files.size&&finalInventory.directories.size===actual.directories.size,'Fixture inventory changed before launch.')
  for(const [name,entry] of actual.files) {
    const final=finalInventory.files.get(name)
    check(final&&final.size===entry.size&&final.mtime===entry.mtime&&final.ino===entry.ino,'Fixture file changed before launch.')
  }
  for(const name of actual.directories) check(finalInventory.directories.has(name),'Fixture directory changed before launch.','Fixture root must be a local Windows drive directory.')
  console.log('PASS: complete fixture file/directory inventory and SHA-256 verified before launch.')
}
function isolatedEnvironment() {
  const allow=new Set(['systemroot','windir','path','pathext','comspec','processor_architecture','number_of_processors'])
  const env={}
  for(const [key,value] of Object.entries(process.env)) if(allow.has(key.toLowerCase())) env[key]=value
  for(const path of [DATA,PROFILE,PROJECT_PATH,join(PROFILE,'AppData','Local'),join(PROFILE,'AppData','Roaming'),join(PROFILE,'tmp')]) mkdirSync(path,{recursive:true})
  writeFileSync(join(PROJECT_PATH,'README.md'),'# Synthetic read-only local assistant acceptance project\n','utf8')
  return {...env,USERPROFILE:PROFILE,HOME:PROFILE,LOCALAPPDATA:join(PROFILE,'AppData','Local'),
    APPDATA:join(PROFILE,'AppData','Roaming'),TEMP:join(PROFILE,'tmp'),TMP:join(PROFILE,'tmp'),EVOHIME_DATA_DIR:DATA}
}
async function prompt(text,expected) {
  const answer=await io.question(text,{signal:AbortSignal.timeout(10*60_000)})
  check(answer.trim()===expected,'Manual fixture stopped by operator or unexpected acknowledgement.')
}
function cli(args,input,env) {
  const result=spawnSync(CLI,args,{input,env:{...env,EVOHIME_LAUNCH_CONTEXT:CONTEXT},cwd:INSTALL,
    encoding:'utf8',timeout:20_000,maxBuffer:64*1024,windowsHide:true,shell:false})
  check(!result.error&&result.status!==null,'Fixture CLI transport failed or timed out.')
  return result
}
function accepted(args,input,env,label) {
  const r=cli(args,input,env)
  check(r.status===0,label)
  try {
    const v=JSON.parse(r.stdout)
    check(v&&typeof v==='object'&&!Array.isArray(v),label)
    return v
  } catch {throw new Error(label)}
}
function refused(args,input,env,code,label) {
  const r=cli(args,input,env)
  check(r.status!==0&&r.stdout.trim()===''&&r.stderr.trim()===code,label)
}
async function waitForContext() {
  const until=Date.now()+60_000
  while(!existsSync(CONTEXT)&&shell?.exitCode===null&&Date.now()<until) await delay(100)
  check(shell?.exitCode===null&&existsSync(CONTEXT),'Fixture Shell did not launch its own supervisor context.')
  ownedPath(CONTEXT)
}
function fixtureProcessesGone() {
  const script=`
    $ErrorActionPreference='Stop'
    $names=@('EvoHime.exe','evohime-supervisor.exe','evohime-core.exe','eva.exe')
    $paths=$names | ForEach-Object { Join-Path $env:EVOHIME_EXACT_FIXTURE_INSTALL $_ }
    foreach ($process in @(Get-CimInstance Win32_Process)) {
      if ($names -contains $process.Name) {
        if (-not $process.ExecutablePath -or $paths -contains $process.ExecutablePath) { exit 1 }
      }
    }
    exit 0
  `
  return windowsPowerShell(script,{EVOHIME_EXACT_FIXTURE_INSTALL:INSTALL},10_000)
}
async function closeFixture() {
  if(!shell) return true
  if(shell.exitCode===null) {
    console.log('Close ONLY the fixture Eva using its normal tray Quit command, then return here.')
    try { await prompt('After closing fixture Eva, type CLOSED: ','CLOSED') } catch { return false }
    const until=Date.now()+30_000
    while(shell.exitCode===null&&Date.now()<until) await delay(100)
  }
  if(shell.exitCode!==null&&fixtureProcessesGone()) {
    console.log('PASS: exact owned fixture Shell/supervisor/Core/CLI processes are gone. Discard the offline VM.')
    return true
  }
  console.log('Fixture process cleanup unconfirmed. No process killed automatically; keep VM offline and discard it.')
  return false
}
async function main() {
  check(process.platform==='win32'&&process.stdin.isTTY&&process.stdout.isTTY,'Interactive Windows VM terminal required.')
  io=createInterface({input:process.stdin,output:process.stdout})
  console.log('UNSIGNED TEST FIXTURE. Not an installer. Do not run on the normal Windows desktop or against existing Eva.')
  await prompt('Confirm archive/run digests verified, disposable Windows VM offline, no other Eva running. Type OFFLINE VM: ','OFFLINE VM')
  await verifyPackage()
  const env=isolatedEnvironment()
  shell=spawn(SHELL,['--evohime-updater-checked',`--user-data-dir=${join(PROFILE,'electron')}`],{
    env,cwd:INSTALL,stdio:'ignore',windowsHide:false,shell:false})
  let spawnFailed=false
  shell.on('error',()=>{spawnFailed=true})
  shell.unref()
  await waitForContext()
  check(!spawnFailed,'Fixture Shell launch failed.')
  console.log('In the visible fixture Eva, open Hive settings and add only this synthetic folder:')
  console.log(PROJECT_PATH)
  await prompt('Wait for the connected UI and visible registered fixture project. Type PROJECT READY: ','PROJECT READY')

  const pair=generateKeyPairSync('ed25519')
  const publicKey=pair.publicKey.export({format:'der',type:'spki'}).subarray(12)
  const publicHex=publicKey.toString('hex')
  const privateHex=pair.privateKey.export({format:'der',type:'pkcs8'}).toString('hex')
  const fingerprint=createHash('sha256').update(publicKey).digest('hex')
  const pending=accepted(['bridge','request'],publicHex,env,'Pairing request rejected.')
  const id=pending.connection_id
  check(typeof id==='string'&&/^local-assistant-[0-9a-f-]{36}$/.test(id)&&pending.state==='pairing'&&pending.version===1&&pending.fingerprint===fingerprint&&!Object.hasOwn(pending,'project_id'),'Invalid pending pairing receipt.')
  refused(['bridge','status',id],privateHex,env,'grant_not_active','Pre-consent status was not correctly refused.')
  console.log('PASS: pending pairing, no scope disclosed, signed status refused before consent.')
  console.log('PUBLIC fingerprint (not a private key): '+fingerprint)
  console.log('In the visible fixture Eva: Settings → Integrations → Local assistant access → Refresh pairing requests.')
  console.log('Compare the full fingerprint; choose only '+PROJECT+'; verify the approval button is disabled until confirmation; explicitly check and approve.')
  await prompt('After personally approving in Eva, type APPROVED: ','APPROVED')
  const status=accepted(['bridge','status',id],privateHex,env,'Signed project status was rejected.')
  check(status.schema_version===1&&status.label===PROJECT&&typeof status.project_id==='string'&&status.project_id.length>0&&
    Object.keys(status).sort().join('\n')===statusFields.join('\n')&&Array.isArray(status.capabilities)&&status.capabilities.length===1&&status.capabilities[0]==='project_status','Unexpected or wrong project status scope.')
  const other=generateKeyPairSync('ed25519').privateKey.export({format:'der',type:'pkcs8'}).toString('hex')
  refused(['bridge','status',id],other,env,'proof_rejected','Wrong private key was not correctly refused.')
  const retry=accepted(['bridge','request'],publicHex,env,'Unsigned retry rejected unexpectedly.')
  check(retry.connection_id===id&&!Object.hasOwn(retry,'project_id'),'Unsigned retry leaked project scope.')
  console.log('PASS: actual signed read-only status for selected fixture project, wrong key refused, no scope leaked on unsigned retry.')
  console.log('Personally revoke this exact fingerprint in the Eva Integrations panel.')
  await prompt('After Eva confirms revoked status, type REVOKED: ','REVOKED')
  refused(['bridge','status',id],privateHex,env,'grant_not_active','Revoked credential still accepted or returned wrong failure.')
  refused(['bridge','request'],publicHex,env,'fresh_key_required','Revoked public key could request an existing grant.')
  console.log('PASS: revoked signed status and old public-key retry refused.')
  success=true
}
try { await main() }
catch(error) {
  const message=error instanceof Error?error.message:'Unknown acceptance fixture failure.'
  // Errors are fixed fixture categories; never print CLI stdout/stderr,
  // context, private key, project payload or stack.
  const allowed=['Interactive Windows VM terminal required.','Fixture path is not inside the verified extraction directory.','Fixture path is a symbolic link.','Fixture manifest exceeds bound.','Wrong fixture source identity.','Invalid fixture file manifest.','Missing or ambiguous required fixture binary.','Invalid fixture binary size.','Fixture executable digest mismatch.','Fixture is not fresh. Use a new verified extraction in the disposable VM.','Manual fixture stopped by operator or unexpected acknowledgement.','Fixture CLI transport failed or timed out.','Fixture Shell did not launch its own supervisor context.','Fixture Shell launch failed.','Pairing request rejected.','Invalid pending pairing receipt.','Pre-consent status was not correctly refused.','Signed project status was rejected.','Unexpected or wrong project status scope.','Wrong private key was not correctly refused.','Unsigned retry rejected unexpectedly.','Unsigned retry leaked project scope.','Revoked credential still accepted or returned wrong failure.','Revoked public key could request an existing grant.',"Fixture path is a symbolic link or alias.","Windows fixture ancestry/descendant reparse check failed.","Fixture root is not the exact canonical directory.","Invalid fixture relative path.","Fixture path collision or inventory bound exceeded.","Invalid regular fixture file.","Fixture manifest exceeds bound or is missing.","Fixture directory inventory mismatch.","Fixture file inventory or size mismatch.","Fixture file digest mismatch.","Fixture file changed during verification.","Fixture payload exceeds bound.","Fixture contains missing or extra files/directories.","Missing required fixture binary.","Reviewed harness/manual Git blob mismatch.","Reviewed harness/manual file exceeds bound.","Fixture inventory changed before launch.","Fixture file changed before launch.","Fixture directory changed before launch."]
  console.error('FAIL: '+(allowed.includes(message)?message:'Fixture operation failed; do not infer acceptance.'))
}
finally {
  let cleanupOk=true
  if(io) {
    cleanupOk=await closeFixture()
    io.close()
  }
  process.exitCode=success&&cleanupOk?0:1
}
