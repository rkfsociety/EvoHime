// Локальный MCP-адаптер для подтверждённого владельцем канала Eva.
// Только stdio: никакого сетевого listener, shell, сырых инструментов или ключей в аргументах.
import { createHash, generateKeyPairSync } from 'node:crypto'
import { spawn } from 'node:child_process'
import { isAbsolute, basename, dirname } from 'node:path'
import { lstatSync } from 'node:fs'
import { once } from 'node:events'
import { setTimeout as sleep } from 'node:timers/promises'

const MAX_LINE = 64 * 1024
const MAX_REPLY = 64 * 1024
const MAX_GOAL_BYTES = 2000
const TIMEOUT_MS = 35_000
// The Core shares a one-second admission gate across signed local calls.
const SIGNED_CALL_GAP_MS = 1100
const utf8 = new TextDecoder('utf-8', { fatal: true })
const executable = process.argv[2]
if (process.argv.length !== 3 || typeof executable !== 'string' || !isAbsolute(executable)
 || !/^eva(?:\.exe)?$/i.test(basename(executable))) {
  process.stderr.write('Usage: node local-assistant-mcp.mjs <absolute path to installed eva.exe>\n')
  process.exit(2)
}
try {
  if (!lstatSync(executable).isFile()) throw new Error('not regular file')
} catch {
  process.stderr.write('Eva CLI is unavailable.\n')
  process.exit(2)
}
const { privateKey, publicKey } = generateKeyPairSync('ed25519')
const publicDer = publicKey.export({ type:'spki', format:'der' })
const expectedPrefix = Buffer.from('302a300506032b6570032100','hex')
if (publicDer.length !== 44 || !publicDer.subarray(0,12).equals(expectedPrefix)) {
  process.stderr.write('Unexpected public key encoding.\n')
  process.exit(2)
}
const publicBytes = publicDer.subarray(12)
const publicHex = publicBytes.toString('hex')
const fingerprint = createHash('sha256').update(publicBytes).digest('hex')
const proposalIdPattern = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/
const grantIdPattern = /^local-assistant-[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/
const objectValue = value => value !== null && typeof value === 'object' && !Array.isArray(value)
let grantId = null
// Не пересылаем в дочерний процесс переменные провайдеров или dev-подмену
// EVOHIME_LAUNCH_CONTEXT. CLI использует обычный контекст текущего Windows-владельца.
const inheritedNames=new Set(['PATH','SYSTEMROOT','WINDIR','LOCALAPPDATA','APPDATA','USERPROFILE','TEMP','TMP'])
const childEnv=Object.fromEntries(Object.entries(process.env).filter(([name])=>inheritedNames.has(name.toUpperCase())))

function runCli(args, secretInput) {
  return new Promise((resolve,reject) => {
    const child = spawn(executable,args,{ cwd:dirname(executable), env:childEnv, shell:false, windowsHide:true, stdio:['pipe','pipe','pipe'] })
    let stdout = Buffer.alloc(0)
    let settled = false
    const finish = (error,value) => {
      if (settled) return
      settled = true
      clearTimeout(timer)
      if (error) reject(new Error(error))
      else resolve(value)
    }
    const timer = setTimeout(() => { child.kill(); finish('local_bridge_timeout') }, TIMEOUT_MS)
    child.on('error',() => finish('local_bridge_unavailable'))
    child.stdin.on('error',() => { child.kill(); finish('local_bridge_unavailable') })
    child.stdout.on('error',() => { child.kill(); finish('local_bridge_unavailable') })
    child.stderr.on('error',() => { child.kill(); finish('local_bridge_unavailable') })
    child.stdout.on('data',chunk => {
      if (stdout.length + chunk.length > MAX_REPLY) {
        child.kill(); finish('local_bridge_response_limit'); return
      }
      stdout = Buffer.concat([stdout,chunk])
    })
    // Не пересылать stderr: он может содержать локальную диагностику.
    child.stderr.resume()
    child.on('close',code => {
      if (code !== 0) { finish('local_bridge_rejected_or_unavailable'); return }
      try {
        const value = JSON.parse(utf8.decode(stdout))
        if (!objectValue(value)) throw new Error('shape')
        finish(null,value)
      } catch { finish('local_bridge_invalid_response') }
    })
    child.stdin.end(secretInput)
  })
}

const noArgsSchema = {type:'object',properties:{},additionalProperties:false}
const proposalIdSchema = {type:'string',pattern:proposalIdPattern.source,description:'Stable lowercase UUID v4 chosen by the caller. Reuse this exact ID for checking an uncertain outcome.'}
const proposalArgsSchema = {type:'object',properties:{proposal_id:proposalIdSchema},required:['proposal_id'],additionalProperties:false}
const submitArgsSchema = {type:'object',properties:{proposal_id:proposalIdSchema,
  goal:{type:'string',minLength:1,maxLength:MAX_GOAL_BYTES,description:'Plain proposal text, at most 2000 UTF-8 bytes. The local owner reviews it; no execution is triggered.'}},required:['proposal_id','goal'],additionalProperties:false}
const toolList = [
  {name:'request_pairing',description:'Request local access. Compare the returned public fingerprint in Eva and let the owner explicitly choose one project or read-only Hive inventory access. No automatic consent.',inputSchema:noArgsSchema},
  {name:'hive_inventory',description:'Read the bounded list and safe statuses of Hive projects only with explicit owner inventory access. Does not read files, open chats, submit proposals or start tasks.',inputSchema:noArgsSchema},
  {name:'project_status',description:'Read the one approved Hive project status and the grant capabilities. Does not start tasks or change settings.',inputSchema:noArgsSchema},
  {name:'submit_proposal',description:'Submit owner-reviewable text only if the owner explicitly enabled proposals for this grant. No task execution, target selection or permission changes. Keep the same ID and exact text if an uncertain result is retried.',inputSchema:submitArgsSchema},
  {name:'get_proposal_status',description:'Read the bounded status of one own proposal, only with the owner-approved proposal scope. Never returns the proposal text or logs.',inputSchema:proposalArgsSchema},
  {name:'cancel_proposal',description:'Cancel one own pending proposal, only with the owner-approved proposal scope. Does not stop running jobs or cancel other grants.',inputSchema:proposalArgsSchema},
]
const write = value => process.stdout.write(JSON.stringify(value)+'\n')
// Back-pressure avoids queuing unbounded output if the MCP host stops reading.
const flushOutput = async () => { if (process.stdout.writableNeedDrain) await once(process.stdout,'drain') }
const reply = (id,result) => write({jsonrpc:'2.0',id,result})
const error = (id,code,message) => write({jsonrpc:'2.0',id,error:{code,message}})
const resultText = (value,isError=false) => ({isError,content:[{type:'text',text:JSON.stringify(value)}]})
const safeCode = value => value === null || (typeof value === 'string' && /^[a-z0-9_]{1,80}$/.test(value))
const safeCount = value => Number.isSafeInteger(value) && value>=0
const safeProjectId = value => typeof value === 'string' && value.length>0 && Buffer.byteLength(value,'utf8') <=128 && !/\p{Cc}/u.test(value)
const exactKeys = (value,keys) => objectValue(value) && Object.keys(value).length === keys.length && keys.every(k=>Object.hasOwn(value,k))
const validGoal = goal => typeof goal === 'string' && goal.trim().length>0 && Buffer.byteLength(goal,'utf8')<=MAX_GOAL_BYTES && !/[\p{Cc}\p{Cs}]/u.test(goal.replace(/[\n\r\t]/g,''))
const proposalCapabilities = ['submit_proposal','get_proposal_status','cancel_proposal']
function projectProjection(result) {
  const caps = result.capabilities
  const allCaps = ['project_status', ...proposalCapabilities]
  if (!Array.isArray(caps) || !caps.includes('project_status') ||
      !(caps.length===1 || (caps.length===4 && allCaps.every(name=>caps.includes(name)))) ||
      result.schema_version !== 1 || !safeProjectId(result.project_id) ||
      typeof result.label !== 'string' || [...result.label].length>160 || /\p{Cc}/u.test(result.label) ||
      typeof result.paused !== 'boolean' || !safeCode(result.queen_status) || !safeCode(result.reason_code) ||
      !safeCount(result.active_agents) || !safeCount(result.attention_count) ||
      typeof result.survey_stale !== 'boolean' || !safeCount(result.observed_at_ms) ||
      (result.last_scan_ms!==null && !safeCount(result.last_scan_ms))) {
    throw new Error('local_bridge_invalid_response')
  }
  return {schema_version:1,observed_at_ms:result.observed_at_ms,
    project_id:result.project_id,label:result.label,paused:result.paused,
    queen_status:result.queen_status,reason_code:result.reason_code,
    active_agents:result.active_agents,attention_count:result.attention_count,
    survey_stale:result.survey_stale,last_scan_ms:result.last_scan_ms,
    capabilities:caps.length===4?allCaps:['project_status']}
}
function inventoryProjection(result) {
  const {projects,total_projects,truncated,capabilities}=result
  if (result.schema_version!==1 || !safeCount(result.observed_at_ms) ||
      !Array.isArray(capabilities) || capabilities.length!==1 || capabilities[0]!=='hive_inventory' ||
      !Array.isArray(projects) || projects.length>64 || !safeCount(total_projects) || total_projects>256 ||
      projects.length!==Math.min(total_projects,64) || typeof truncated!=='boolean' || truncated!==(total_projects>64)) {
    throw new Error('local_bridge_invalid_response')
  }
  const seen=new Set()
  const rows=projects.map(row=>{
    const {project_id,label,paused,status_available,queen_status,reason_code,active_agents,attention_count,survey_stale,last_scan_ms}=row??{}
    if (!objectValue(row) || !safeProjectId(project_id) || seen.has(project_id) ||
        typeof label!=='string' || [...label].length>80 || /\p{Cc}/u.test(label) ||
        typeof paused!=='boolean' || typeof status_available!=='boolean' ||
        (status_available ? (!safeCode(queen_status) || !safeCode(reason_code) ||
          !safeCount(active_agents) || active_agents>65535 || !safeCount(attention_count) || attention_count>65535 || typeof survey_stale!=='boolean' ||
          (last_scan_ms!==null && !safeCount(last_scan_ms))) :
          [queen_status,reason_code,active_agents,attention_count,survey_stale,last_scan_ms].some(value=>value!==null))) {
      throw new Error('local_bridge_invalid_response')
    }
    seen.add(project_id)
    return {project_id,label,paused,status_available,queen_status,reason_code,active_agents,attention_count,survey_stale,last_scan_ms}
  })
  return {schema_version:1,observed_at_ms:result.observed_at_ms,projects:rows,total_projects,truncated,capabilities:['hive_inventory']}
}
function proposalProjection(result,proposalId) {
  if (result.proposal_id!==proposalId || !safeProjectId(result.project_id) ||
      !['pending','cancelled','reviewed','dismissed'].includes(result.state) ||
      !safeCount(result.created_at_ms) || !safeCount(result.updated_at_ms) || result.updated_at_ms<result.created_at_ms) {
    throw new Error('local_bridge_invalid_response')
  }
  return {proposal_id:proposalId,project_id:result.project_id,state:result.state,
    created_at_ms:result.created_at_ms,updated_at_ms:result.updated_at_ms}
}
let nextSignedCallAt = 0
async function usingKey(args,goal) {
  // The stdio dispatcher is serial. Pace actual calls, including errors,
  // before requesting a fresh challenge; never retry a mutation automatically.
  const wait = nextSignedCallAt - performance.now()
  if (wait > 0) await sleep(Math.ceil(wait))
  // Export only to the exact local CLI stdin. Never write to disk or pass argv.
  const bytes=privateKey.export({type:'pkcs8',format:'der'})
  try {
    const key=bytes.toString('hex')
    return await runCli(args,goal===undefined?key:JSON.stringify({private_key_pkcs8_hex:key,goal}))
  } finally {
    bytes.fill(0)
    nextSignedCallAt = performance.now() + SIGNED_CALL_GAP_MS
  }
}
let initialized = false
let sawInitialize = false
async function handle(request) {
  if (!objectValue(request) || request.jsonrpc !== '2.0' || typeof request.method !== 'string') {
    error(null,-32600,'Invalid request'); return
  }
  if (request.method === 'notifications/initialized' && request.id === undefined) { initialized=sawInitialize; return }
  // Other notifications cannot cause side effects or tool calls.
  if (request.id === undefined) return
  const {id,method,params} = request
  if (!(typeof id === 'string' || Number.isSafeInteger(id)) || (typeof id==='string' && id.length>128)) {
    error(null,-32600,'Invalid id'); return
  }
  if (method === 'initialize') {
    if (sawInitialize) { error(id,-32600,'Already initialized'); return }
    const supported=['2025-03-26','2024-11-05']
    const version=supported.includes(params?.protocolVersion) ? params.protocolVersion : supported[0]
    sawInitialize=true
    reply(id,{protocolVersion:version,capabilities:{tools:{}},serverInfo:{name:'eva-local-assistant',version:'0.3.0'},
      instructions:'Request pairing, compare the public fingerprint in Eva, approve one project and optional proposal scope, or read-only Hive inventory. The granted scope is authoritative. Proposal tools submit owner-reviewable text only, not tasks. No automatic execution, approval or raw commands.'})
    return
  }
  if (method === 'ping') { reply(id,{}); return }
  if (!initialized) { error(id,-32002,'Initialize first'); return }
  if (method === 'tools/list') { reply(id,{tools:toolList}); return }
  if (method !== 'tools/call') { error(id,-32601,'Method not found'); return }
  if (!objectValue(params) || typeof params.name !== 'string') { error(id,-32602,'Invalid tool call'); return }
  const args = params.arguments ?? {}
  const name = params.name
  if (!toolList.some(tool=>tool.name===name)) { error(id,-32602,'Unknown tool'); return }
  const isProposal=proposalCapabilities.includes(name)
  const expected=name==='submit_proposal'?['proposal_id','goal']:isProposal?['proposal_id']:[]
  if (!exactKeys(args,expected) ||
      (isProposal && (typeof args.proposal_id!=='string' || args.proposal_id.length!==36 || !proposalIdPattern.test(args.proposal_id))) ||
      (name==='submit_proposal' && !validGoal(args.goal))) {
    error(id,-32602,'Invalid tool arguments'); return
  }
  try {
    if (name==='request_pairing') {
      const result = await runCli(['bridge','request'],publicHex)
      if (typeof result.connection_id !== 'string' || result.connection_id.length!==52 || !grantIdPattern.test(result.connection_id)
          || result.fingerprint!==fingerprint
          || !['pairing','active'].includes(result.state) || !safeCount(result.expires_at_ms)
          || result.expires_at_ms===0 || !safeCount(result.version) || result.version===0) {
        throw new Error('local_bridge_invalid_response')
      }
      grantId=result.connection_id
      reply(id,resultText({connection_id:grantId,fingerprint:result.fingerprint,state:result.state,version:result.version,expires_at_ms:result.expires_at_ms}))
      return
    }
    if (!grantId) { reply(id,resultText({error:'request_pairing_first'},true)); return }
    if (name==='hive_inventory') {
      reply(id,resultText(inventoryProjection(await usingKey(['bridge','inventory',grantId]))))
      return
    }
    if (name==='project_status') {
      reply(id,resultText(projectProjection(await usingKey(['bridge','status',grantId]))))
      return
    }
    // Owner-bound Core is authoritative for scope. No local optimistic state
    // or mutable project ID; each command obtains and signs a fresh challenge.
    const operation=name==='submit_proposal'?'submit-proposal':name==='get_proposal_status'?'proposal-status':'cancel-proposal'
    const result=await usingKey(['bridge',operation,grantId,args.proposal_id],name==='submit_proposal'?args.goal:undefined)
    reply(id,resultText(proposalProjection(result,args.proposal_id)))
  } catch {
    // For mutating operations the response can disappear after Core saves it.
    // Return the request identity and never auto-retry or claim rejection/commit.
    if (name==='submit_proposal' || name==='cancel_proposal') {
      reply(id,resultText({error:'local_bridge_rejected_or_result_unavailable',outcome:'unconfirmed',proposal_id:args.proposal_id,next:'get_proposal_status'},true))
    } else {
      reply(id,resultText({error:'local_bridge_rejected_or_unavailable'},true))
    }
  }
}

let pending=Buffer.alloc(0)
for await (const chunk of process.stdin) {
  if (pending.length+chunk.length>MAX_LINE*2) {
    process.stderr.write('MCP request exceeds the bounded transport.\n'); process.exit(2)
  }
  pending=Buffer.concat([pending,chunk])
  let index
  while ((index=pending.indexOf(10))>=0) {
    if (index>MAX_LINE) { process.stderr.write('MCP line too large.\n'); process.exit(2) }
    const bytes=pending.subarray(0,index)
    pending=pending.subarray(index+1)
    let request
    try {
      const line=utf8.decode(bytes).trim()
      if (!line) continue
      request=JSON.parse(line)
    } catch { error(null,-32700,'Parse error'); await flushOutput(); continue }
    await handle(request)
    await flushOutput()
  }
  if (pending.length>MAX_LINE) { process.stderr.write('MCP line too large.\n'); process.exit(2) }
}
