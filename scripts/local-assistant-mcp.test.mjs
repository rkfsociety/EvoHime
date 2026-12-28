// Реальный stdio-адаптер с синтетическим CLI. Нет установленной Eva, реальных ключей или сети.
import test from 'node:test'
import assert from 'node:assert/strict'
import { spawn } from 'node:child_process'
import { mkdtemp, writeFile, chmod, rm, readFile } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { createInterface } from 'node:readline'

const id='local-assistant-aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa'
const proposal='bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb'
const lostProposal='cccccccc-cccc-4ccc-8ccc-cccccccccccc'
const caps=['project_status','submit_proposal','get_proposal_status','cancel_proposal']

// Only the expected argv forms are supported by this fixture. The fake
// owner-controlled file enables proposals; all state is disposable.
const fake=`#!/usr/bin/env node
const fs=require('node:fs'),path=require('node:path'),crypto=require('node:crypto')
if(process.env.MCP_TEST_SECRET||process.env.EVOHIME_LAUNCH_CONTEXT)process.exit(8)
const argv=process.argv.slice(2), input=fs.readFileSync(0,'utf8')
const pubFile=path.join(__dirname,'public.txt')
const ownerFlag=path.join(__dirname,'owner-proposals')
const inventoryFlag=path.join(__dirname,'owner-inventory')
const logFile=path.join(__dirname,'calls.jsonl')
const proposalFile=path.join(__dirname,'proposals.json')
const gateFile=path.join(__dirname,'signed-gate.txt')
// Reproduce Core's shared signed-operation admission boundary.
const admit=()=>{ const now=Date.now(); if(fs.existsSync(gateFile)&&now-Number(fs.readFileSync(gateFile,'utf8'))<1000)process.exit(9); fs.writeFileSync(gateFile,String(now)) }
const permitted=()=>fs.existsSync(ownerFlag)
const validateKey=secret=>{
  const key=crypto.createPrivateKey({key:Buffer.from(secret,'hex'),format:'der',type:'pkcs8'})
  const publicHex=crypto.createPublicKey(key).export({format:'der',type:'spki'}).subarray(12).toString('hex')
  if(publicHex!==fs.readFileSync(pubFile,'utf8'))process.exit(3)
}
const log=()=>fs.appendFileSync(logFile,JSON.stringify(argv)+'\\n')
const rows=()=>fs.existsSync(proposalFile)?JSON.parse(fs.readFileSync(proposalFile,'utf8')):{}
const save=rows=>fs.writeFileSync(proposalFile,JSON.stringify(rows))
if(argv.length===2 && argv[0]==='bridge' && argv[1]==='request'){
  if(!/^[a-f0-9]{64}$/.test(input)) process.exit(2)
  fs.writeFileSync(pubFile,input);log()
  console.log(JSON.stringify({connection_id:'${id}',fingerprint:crypto.createHash('sha256').update(Buffer.from(input,'hex')).digest('hex'),state:'pairing',version:1,expires_at_ms:12345,project_id:'DO_NOT_LEAK_PAIRING'}))
}else if(argv.length===3&&argv[0]==='bridge'&&argv[1]==='status'&&argv[2]==='${id}'){
  validateKey(input);admit();log()
  if(fs.existsSync(inventoryFlag))process.exit(7)
  console.log(JSON.stringify({schema_version:1,observed_at_ms:12345,project_id:'safe-project',label:'Fixture',paused:false,queen_status:'active',reason_code:null,active_agents:2,attention_count:0,survey_stale:false,last_scan_ms:null,capabilities:permitted()?${JSON.stringify(caps)}:['project_status'],path:'PRIVATE_PATH_FIXTURE',secret:'PRIVATE_SECRET_FIXTURE'}))
}else if(argv.length===3&&argv[0]==='bridge'&&argv[1]==='inventory'&&argv[2]==='${id}'){
  validateKey(input);admit();log()
  if(!fs.existsSync(inventoryFlag))process.exit(7)
  const projects=[{project_id:'safe-project',label:'Fixture',paused:false,status_available:true,queen_status:'active',reason_code:null,active_agents:2,attention_count:0,survey_stale:false,last_scan_ms:null,path:'PRIVATE_PATH_FIXTURE'}, {project_id:'unknown-project',label:'Unknown',paused:true,status_available:false,queen_status:null,reason_code:null,active_agents:null,attention_count:null,survey_stale:null,last_scan_ms:null,secret:'PRIVATE_SECRET_FIXTURE'}]
  if(fs.readFileSync(inventoryFlag,'utf8')==='malformed')projects[1].active_agents=0
  console.log(JSON.stringify({schema_version:1,observed_at_ms:12345,projects,total_projects:2,truncated:false,capabilities:['hive_inventory'],secret:'PRIVATE_SECRET_FIXTURE'}))
}else if(argv.length===4&&argv[0]==='bridge'&&argv[2]==='${id}'&&['${proposal}','${lostProposal}'].includes(argv[3])){
  const proposalId=argv[3], records=rows();let row=records[proposalId]
  if(argv[1]==='submit-proposal'){
    const data=JSON.parse(input);if(Object.keys(data).sort().join(',')!=='goal,private_key_pkcs8_hex')process.exit(5)
    validateKey(data.private_key_pkcs8_hex);admit();log()
    if(!permitted()||fs.existsSync(inventoryFlag))process.exit(7)
    if(row&&row.goal!==data.goal)process.exit(6)
    if(!row){row={proposal_id:proposalId,project_id:'safe-project',state:'pending',created_at_ms:12,updated_at_ms:12,goal:data.goal};records[proposalId]=row;save(records)}
    // Simulate persistence followed by a missing/failed response.
    if(proposalId==='${lostProposal}') process.exit(7)
  }else if(argv[1]==='proposal-status'||argv[1]==='cancel-proposal'){
    validateKey(input);admit();log()
    if(!permitted()||!row||fs.existsSync(inventoryFlag))process.exit(7)
    if(argv[1]==='cancel-proposal'){row.state='cancelled';row.updated_at_ms=15;save(records)}
  }else process.exit(4)
  console.log(JSON.stringify({...row,path:'PRIVATE_PATH_FIXTURE',secret:'PRIVATE_SECRET_FIXTURE'}))
}else process.exit(4)
`

test('local MCP adapter uses fixed CLI argv, validates scope, redacts outputs and reports uncertain proposal outcomes', {skip:process.platform === 'win32',timeout:45_000},async()=>{
  const root=await mkdtemp(join(tmpdir(),'eva-local-bridge-fixture-'))
  const executable=join(root,'eva')
  await writeFile(executable,fake)
  await chmod(executable,0o700)
  const adapter=fileURLToPath(new URL('./local-assistant-mcp.mjs',import.meta.url))
  const child=spawn(process.execPath,[adapter,executable],{stdio:['pipe','pipe','pipe'],shell:false,env:{...process.env,MCP_TEST_SECRET:'SYNTHETIC_SECRET',EVOHIME_LAUNCH_CONTEXT:'SYNTHETIC_DEV_OVERRIDE'}})
  const lines=createInterface({input:child.stdout})[Symbol.asyncIterator]()
  const closed=new Promise((resolve,reject)=>{child.on('close',code=>resolve(code));child.on('error',reject)})
  child.stderr.resume()
  let counter=0
  async function rpc(method,params={}) {
    const id=++counter
    child.stdin.write(JSON.stringify({jsonrpc:'2.0',id,method,params})+'\n')
    const line=await lines.next()
    assert.equal(line.done,false)
    const result=JSON.parse(line.value)
    assert.equal(result.id,id)
    return result
  }
  async function tool(name,args={}) {
    const response=await rpc('tools/call',{name,arguments:args})
    if(response.error) return {rpcError:response.error.code}
    return {isError:response.result.isError,value:JSON.parse(response.result.content[0].text)}
  }
  try{
    assert.equal((await rpc('tools/list')).error.code,-32002)
    await rpc('initialize',{protocolVersion:'2025-03-26'})
    child.stdin.write(JSON.stringify({jsonrpc:'2.0',method:'notifications/initialized'})+'\n')
    assert.deepEqual((await rpc('tools/list')).result.tools.map(tool=>tool.name),['request_pairing','hive_inventory',...caps])
    assert.equal((await tool('project_status')).isError,true)
    assert.equal((await tool('submit_proposal',{proposal_id:proposal,goal:'test'})).value.error,'request_pairing_first')
    assert.equal((await tool('approve',{proposal_id:proposal})).rpcError,-32602)
    const pairing=(await tool('request_pairing')).value
    assert.equal(pairing.connection_id,id)
    assert.equal(pairing.version,1)
    assert.match(pairing.fingerprint,/^[a-f0-9]{64}$/)
    assert.equal(pairing.project_id,undefined)
    const status=(await tool('project_status')).value
    assert.equal(status.project_id,'safe-project')
    assert.equal(status.active_agents,2)
    assert.equal(status.path,undefined)
    assert.equal(status.secret,undefined)
    assert.deepEqual(status.capabilities,['project_status'])
    assert.equal((await tool('hive_inventory')).isError,true)
    // Read-only grant refuses proposal operations. They remain unavailable
    // until the separate owner-controlled test flag is set.
    assert.equal((await tool('submit_proposal',{proposal_id:proposal,goal:'test'})).isError,true)
    assert.equal((await tool('get_proposal_status',{proposal_id:proposal})).isError,true)
    const beforeInvalid=(await readFile(join(root,'calls.jsonl'),'utf8')).split('\n').filter(Boolean).length
    for(const args of [
      {proposal_id:proposal,goal:'test',project_id:'forged'},
      {proposal_id:proposal,goal:'test',approval:true},
      {proposal_id:proposal+'\n',goal:'test'},
      {proposal_id:'not-uuid',goal:'test'},
      {proposal_id:proposal,goal:'é'.repeat(1001)},
      {proposal_id:proposal,goal:'\u0000x'},
      {proposal_id:proposal,goal:'\ud800'},
      {proposal_id:proposal,goal:' \t'},
    ]) assert.equal((await tool('submit_proposal',args)).rpcError,-32602)
    assert.equal((await readFile(join(root,'calls.jsonl'),'utf8')).split('\n').filter(Boolean).length,beforeInvalid)
    await writeFile(join(root,'owner-proposals'),'explicit fixture opt-in')
    assert.deepEqual((await tool('project_status')).value.capabilities,caps)
    const goal='Проверить сборку\nбез запуска'
    const submitted=await tool('submit_proposal',{proposal_id:proposal,goal})
    assert.equal(submitted.isError,false)
    assert.deepEqual(submitted.value,{proposal_id:proposal,project_id:'safe-project',state:'pending',created_at_ms:12,updated_at_ms:12})
    assert.deepEqual((await tool('submit_proposal',{proposal_id:proposal,goal})).value,submitted.value)
    assert.equal((await tool('submit_proposal',{proposal_id:proposal,goal:'different text'})).isError,true)
    assert.equal((await tool('get_proposal_status',{proposal_id:proposal})).value.state,'pending')
    assert.equal((await tool('cancel_proposal',{proposal_id:proposal})).value.state,'cancelled')
    const uncertain=await tool('submit_proposal',{proposal_id:lostProposal,goal:'one request'})
    assert.equal(uncertain.isError,true)
    assert.equal(uncertain.value.outcome,'unconfirmed')
    assert.equal(uncertain.value.next,'get_proposal_status')
    assert.equal(uncertain.value.proposal_id,lostProposal)
    assert.equal((await tool('get_proposal_status',{proposal_id:lostProposal})).value.state,'pending')
    const calls=(await readFile(join(root,'calls.jsonl'),'utf8')).split('\n').filter(Boolean).map(line=>JSON.parse(line))
    assert.equal(calls.filter(argv=>argv[1]==='submit-proposal' && argv[3]===lostProposal).length,1)
    assert.equal(calls.some(argv=>argv.includes(goal) || argv.includes('one request')),false)
    await writeFile(join(root,'owner-inventory'),'explicit fixture inventory opt-in')
    const inventory=await tool('hive_inventory')
    assert.equal(inventory.isError,false)
    assert.deepEqual(inventory.value.capabilities,['hive_inventory'])
    assert.equal(inventory.value.total_projects,2)
    assert.equal(inventory.value.truncated,false)
    assert.equal(inventory.value.projects[0].active_agents,2)
    assert.equal(inventory.value.projects[1].active_agents,null)
    assert.equal(inventory.value.projects[1].status_available,false)
    assert.equal(inventory.value.projects[0].path,undefined)
    assert.equal(inventory.value.projects[1].secret,undefined)
    assert.equal(inventory.value.secret,undefined)
    assert.equal((await tool('project_status')).isError,true)
    assert.equal((await tool('submit_proposal',{proposal_id:proposal,goal})).isError,true)
    await writeFile(join(root,'owner-inventory'),'malformed')
    assert.equal((await tool('hive_inventory')).isError,true)
    child.stdin.end()
    assert.equal(await closed,0)
  }finally{
    if(child.exitCode===null){child.kill();await closed}
    await rm(root,{recursive:true,force:true})
  }
})
