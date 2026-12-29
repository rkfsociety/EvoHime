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
const ordinaryId='shell-project-'+'a'.repeat(64)
const revision='b'.repeat(64)
const viewChatId='local-assistant-chat-dddddddd-dddd-4ddd-8ddd-dddddddddddd'
const viewGeneration='eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee'
const ordinarySettings={permission_mode:'read_only',isolation_mode:'shared_workspace',
  provider_selection:'core_default',model_selection:'core_default',reasoning_selection:'core_default'}

// Only the expected argv forms are supported by this fixture. The fake
// owner-controlled file enables proposals; all state is disposable.
const fake=`#!/usr/bin/env node
const fs=require('node:fs'),path=require('node:path'),crypto=require('node:crypto')
if(process.env.MCP_TEST_SECRET||process.env.EVOHIME_LAUNCH_CONTEXT)process.exit(8)
const argv=process.argv.slice(2), input=fs.readFileSync(0,'utf8')
const pubFile=path.join(__dirname,'public.txt')
const ownerFlag=path.join(__dirname,'owner-proposals')
const inventoryFlag=path.join(__dirname,'owner-inventory')
const fullFlag=path.join(__dirname,'owner-full')
const denyTaskFlag=path.join(__dirname,'owner-task-deny')
const ordinarySettings=${JSON.stringify(ordinarySettings)}
const updaterFlag=path.join(__dirname,'owner-updater')
const logFile=path.join(__dirname,'calls.jsonl')
const proposalFile=path.join(__dirname,'proposals.json')
const taskFile=path.join(__dirname,'tasks.json')
const viewFile=path.join(__dirname,'views.json')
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
}else if(argv.length===6&&argv[0]==='bridge'&&argv[2]==='${id}'&&argv[4]==='--project'&&['task-submit','task-status'].includes(argv[1])){
  const submitting=argv[1]==='task-submit', data=submitting?JSON.parse(input):null
  validateKey(submitting?data.private_key_pkcs8_hex:input);admit();log()
  if(!fs.existsSync(fullFlag)||argv[5]!=='${ordinaryId}')process.exit(7)
  const records=fs.existsSync(taskFile)?JSON.parse(fs.readFileSync(taskFile,'utf8')):{}
  const operation_id=argv[3];let row=records[operation_id]
  if(submitting){
    if(Object.keys(data).sort().join(',')!=='goal,private_key_pkcs8_hex')process.exit(7)
    if(row&&row.goal!==data.goal)process.exit(7)
    if(!row){row={schema_version:1,project_id:argv[5],operation_id,state:'pending',goal:data.goal};records[operation_id]=row;fs.writeFileSync(taskFile,JSON.stringify(records))}
    if(operation_id==='${lostProposal}')process.exit(7)
 }else if(!row)process.exit(7)
  console.log(JSON.stringify({...row,effective_settings:ordinarySettings,path:'PRIVATE_PATH_FIXTURE',raw_log:'PRIVATE_LOG_FIXTURE'}))
}else if(argv[0]==='bridge'&&argv[2]==='${id}'&&((argv.length===5&&argv[1]==='update-request')||(argv.length===4&&argv[1]==='update-receipt'))){
  validateKey(input);admit();log();if(!fs.existsSync(fullFlag)||!fs.existsSync(updaterFlag))process.exit(7)
  const action=argv[1]==='update-request'?argv[4]:'check'
  if(!['status','check'].includes(action))process.exit(7)
  const state=argv[1]==='update-request'?'queued':'completed'
  console.log(JSON.stringify({schema_version:1,operation_id:argv[3],action,state,created_at_ms:10,updated_at_ms:21,result:state==='queued'?null:{phase:'available',installed_modules:[{module:'core',version:'0.0.999',path:'PRIVATE_PATH_FIXTURE'}],available_modules:[],restart_required:false,observed_at_ms:20,check_outcome:'observed'},secret:'PRIVATE_SECRET_FIXTURE'}))
}else if(argv[0]==='bridge'&&argv[2]==='${id}'&&((['ui-view-request'].includes(argv[1])&&[5,7].includes(argv.length))||(argv[1]==='ui-view-receipt'&&argv.length===4))){
  validateKey(input);admit();log();if(!fs.existsSync(fullFlag))process.exit(7)
  const records=fs.existsSync(viewFile)?JSON.parse(fs.readFileSync(viewFile,'utf8')):{}
  const operation_id=argv[3];let row=records[operation_id]
  if(argv[1]==='ui-view-request'){
    const view=argv[4],chat_id=argv.length===7?argv[6]:null
    if(!(['scheduled','operations','listening','hive','settings'].includes(view)&&chat_id===null||
        ['chat','chat_context','chat_summary'].includes(view)&&argv[5]==='--chat'&&chat_id==='${viewChatId}'))process.exit(7)
    if(row&&(row.view!==view||row.chat_id!==chat_id))process.exit(7)
    if(!row){row={schema_version:1,operation_id,view,chat_id,state:'pending',created_at_ms:10,updated_at_ms:10,view_generation:null};records[operation_id]=row;fs.writeFileSync(viewFile,JSON.stringify(records))}
    if(operation_id==='${lostProposal}')process.exit(7)
  }else if(!row)process.exit(7)
  if(argv[1]==='ui-view-receipt')row={...row,state:'applied',updated_at_ms:20,view_generation:'${viewGeneration}'}
  if(row.view==='settings')row={...row,state:'applied',view_generation:null}
  console.log(JSON.stringify({...row,private_path:'PRIVATE_PATH_FIXTURE',chat_text:'PRIVATE_CHAT_FIXTURE',secret:'PRIVATE_SECRET_FIXTURE'}))
}else if(argv.length===3&&argv[0]==='bridge'&&argv[1]==='project-inventory'&&argv[2]==='${id}'){
  validateKey(input);admit();log();if(!fs.existsSync(fullFlag))process.exit(7)
  console.log(JSON.stringify({schema_version:1,projects:[{project_id:'${ordinaryId}',label:'Ordinary project',identity_digest:'${revision}',path:'PRIVATE_PATH_FIXTURE'}],truncated:false,ordinary_task_settings:ordinarySettings,ordinary_task_scope_allowed:!fs.existsSync(denyTaskFlag)}))
}else if(argv.length===5&&argv[0]==='bridge'&&argv[1]==='schedule-inventory'&&argv[2]==='${id}'&&argv[3]==='--project'){
  validateKey(input);admit();log();if(!fs.existsSync(fullFlag)||argv[4]!=='other-project')process.exit(7)
  const schedule={schedule_id:'schedule-1',definition_id:'definition-1',definition_revision:1,expected_revision:'${revision}',enabled:true,kind:'daily',hour:12,minute:30,timezone_minutes:120,last_slot_present:false,path:'PRIVATE_PATH_FIXTURE'}
  console.log(JSON.stringify({schema_version:1,project_id:argv[4],schedules:[schedule],runs:[{run_id:'r1',definition_id:'definition-1',definition_revision:1,generation:1,state:'completed'}],truncated:false,runs_truncated:false,scope_filtered:false}))
}else if(argv.length===9&&argv[0]==='bridge'&&argv[1]==='schedule-set-enabled'&&argv[2]==='${id}'&&argv[7]==='--project'){
  validateKey(input);admit();log();if(!fs.existsSync(fullFlag)||argv[8]!=='other-project'||argv[4]!=='schedule-1'||argv[5]!=='${revision}')process.exit(7)
  const schedule={schedule_id:argv[4],definition_id:'definition-1',definition_revision:1,expected_revision:'d'.repeat(64),enabled:argv[6]==='true',kind:'daily',hour:12,minute:30,timezone_minutes:120,last_slot_present:false}
  console.log(JSON.stringify({schema_version:1,project_id:argv[8],operation_id:argv[3],schedule,changed:true,replayed:false,affects_future_firings_only:true}))
}else if(argv.length===7&&argv[0]==='bridge'&&argv[1]==='hive-lifecycle'&&argv[2]==='${id}'&&argv[5]==='--project'){
  validateKey(input);admit();log()
  if(!fs.existsSync(fullFlag)||!['pause','resume'].includes(argv[4])||argv[6]!=='other-project')process.exit(7)
  console.log(JSON.stringify({schema_version:1,project_id:argv[6],operation_id:argv[3],action:argv[4],paused:argv[4]==='pause',settings_revision:5,observed_at_ms:100,secret:'PRIVATE_SECRET_FIXTURE'}))
}else if(argv.length===5&&argv[0]==='bridge'&&argv[1]==='status'&&argv[2]==='${id}'&&argv[3]==='--project'){
  validateKey(input);admit();log()
  if(!fs.existsSync(fullFlag)||!['safe-project','other-project','wrong-projection'].includes(argv[4]))process.exit(7)
  const target=argv[4]==='wrong-projection'?'other-project':argv[4]
  console.log(JSON.stringify({schema_version:1,observed_at_ms:12345,project_id:target,label:'Fixture',paused:false,queen_status:'active',reason_code:null,active_agents:2,attention_count:0,survey_stale:false,last_scan_ms:null,capabilities:${JSON.stringify(caps)}}))
}else if(argv.length===6&&argv[0]==='bridge'&&argv[2]==='${id}'&&argv[4]==='--project'&&['${proposal}','${lostProposal}'].includes(argv[3])){
  const target=argv[5], proposalId=argv[3], records=rows()
  if(!fs.existsSync(fullFlag)||!['safe-project','other-project'].includes(target))process.exit(7)
  const key=target+':'+proposalId; let row=records[key]
  if(argv[1]==='submit-proposal'){
    const data=JSON.parse(input);if(Object.keys(data).sort().join(',')!=='goal,private_key_pkcs8_hex')process.exit(5)
    validateKey(data.private_key_pkcs8_hex);admit();log()
    if(row&&row.goal!==data.goal)process.exit(6)
    if(!row){row={proposal_id:proposalId,project_id:target,state:'pending',created_at_ms:12,updated_at_ms:12,goal:data.goal};records[key]=row;save(records)}
    if(proposalId==='${lostProposal}')process.exit(7)
  }else if(argv[1]==='proposal-status'||argv[1]==='cancel-proposal'){
    validateKey(input);admit();log()
    if(!row)process.exit(7)
    if(argv[1]==='cancel-proposal'){row.state='cancelled';row.updated_at_ms=15;save(records)}
  }else process.exit(4)
  console.log(JSON.stringify({...row,path:'PRIVATE_PATH_FIXTURE'}))
}else if(argv.length===3&&argv[0]==='bridge'&&argv[1]==='status'&&argv[2]==='${id}'){
  validateKey(input);admit();log()
  if(fs.existsSync(inventoryFlag)||fs.existsSync(fullFlag))process.exit(7)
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
    if(!permitted()||fs.existsSync(inventoryFlag)||fs.existsSync(fullFlag))process.exit(7)
    if(row&&row.goal!==data.goal)process.exit(6)
    if(!row){row={proposal_id:proposalId,project_id:'safe-project',state:'pending',created_at_ms:12,updated_at_ms:12,goal:data.goal};records[proposalId]=row;save(records)}
    // Simulate persistence followed by a missing/failed response.
    if(proposalId==='${lostProposal}') process.exit(7)
  }else if(argv[1]==='proposal-status'||argv[1]==='cancel-proposal'){
    validateKey(input);admit();log()
    if(!permitted()||!row||fs.existsSync(inventoryFlag)||fs.existsSync(fullFlag))process.exit(7)
    if(argv[1]==='cancel-proposal'){row.state='cancelled';row.updated_at_ms=15;save(records)}
  }else process.exit(4)
  console.log(JSON.stringify({...row,path:'PRIVATE_PATH_FIXTURE',secret:'PRIVATE_SECRET_FIXTURE'}))
}else process.exit(4)
`

test('local MCP adapter uses fixed CLI argv, validates scope, redacts outputs and reports uncertain proposal outcomes', {skip:process.platform === 'win32',timeout:100_000},async()=>{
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
    assert.deepEqual((await rpc('tools/list')).result.tools.map(tool=>tool.name),['request_pairing','hive_inventory',...caps.slice(0,3),'hive_lifecycle','control_task_submit','control_task_status','project_inventory','schedule_inventory','schedule_set_enabled','update_request','update_receipt','ui_view_request','ui_view_receipt',caps[3]])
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
      {proposal_id:proposal,goal:'test',project_id:'bad\u0000project'},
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
    assert.equal((await tool('ui_view_request',{operation_id:proposal,view:'hive'})).value.outcome,'unconfirmed')
    assert.equal((await tool('ui_view_receipt',{operation_id:proposal})).isError,true)
    await writeFile(join(root,'owner-full'),'explicit full scope')
    assert.equal((await tool('project_status')).isError,true)
    assert.equal((await tool('project_status',{project_id:'other-project'})).value.project_id,'other-project')
    assert.equal((await tool('project_status',{project_id:'wrong-projection'})).isError,true)
    const targeted=await tool('submit_proposal',{proposal_id:proposal,project_id:'other-project',goal:'targeted proposal'})
    assert.equal(targeted.value.project_id,'other-project')
    assert.equal((await tool('get_proposal_status',{proposal_id:proposal,project_id:'other-project'})).value.state,'pending')
    assert.equal((await tool('get_proposal_status',{proposal_id:proposal,project_id:'safe-project'})).isError,true)
    assert.equal((await tool('cancel_proposal',{proposal_id:proposal,project_id:'other-project'})).value.state,'cancelled')
    const uncertainTarget=await tool('submit_proposal',{proposal_id:lostProposal,project_id:'other-project',goal:'targeted lost result'})
    assert.equal(uncertainTarget.value.outcome,'unconfirmed')
    assert.equal(uncertainTarget.value.project_id,'other-project')
    assert.equal((await tool('get_proposal_status',{proposal_id:lostProposal,project_id:'other-project'})).value.state,'pending')
    assert.equal((await tool('hive_lifecycle',{project_id:'other-project',operation_id:proposal,action:'start'})).rpcError,-32602)
    assert.equal((await tool('hive_lifecycle',{operation_id:proposal,action:'pause'})).rpcError,-32602)
    const paused=await tool('hive_lifecycle',{project_id:'other-project',operation_id:proposal,action:'pause'})
    assert.deepEqual(paused.value,{schema_version:1,operation_id:proposal,project_id:'other-project',action:'pause',paused:true,settings_revision:5,observed_at_ms:100})
    assert.equal((await tool('hive_lifecycle',{project_id:'other-project',operation_id:lostProposal,action:'resume'})).value.paused,false)
    const uncertainLifecycle=await tool('hive_lifecycle',{project_id:'wrong-project',operation_id:lostProposal,action:'resume'})
    assert.equal(uncertainLifecycle.value.outcome,'unconfirmed')
    assert.equal(uncertainLifecycle.value.project_id,'wrong-project')
    const ordinary=(await tool('project_inventory')).value
    assert.deepEqual(ordinary.projects,[{project_id:ordinaryId,label:'Ordinary project',identity_digest:revision}])
    assert.deepEqual(ordinary.ordinary_task_settings,ordinarySettings)
    assert.equal(ordinary.ordinary_task_scope_allowed,true)
    const beforeTaskCalls=(await readFile(join(root,'calls.jsonl'),'utf8')).split('\n').filter(Boolean).length
    assert.equal((await tool('control_task_submit',{project_id:ordinaryId,operation_id:proposal,goal:'read only',mode:'write'})).rpcError,-32602)
    assert.equal((await tool('control_task_submit',{project_id:ordinaryId,operation_id:proposal,goal:'read only',
      settings:{...ordinarySettings,permission_mode:'full'}})).rpcError,-32602)
    assert.equal((await tool('control_task_submit',{project_id:ordinaryId,operation_id:proposal,goal:'read only',
      settings:{...ordinarySettings,model_selection:'some-model'}})).rpcError,-32602)
    assert.equal((await tool('control_task_status',{project_id:'other-project',operation_id:proposal})).rpcError,-32602)
    assert.equal((await readFile(join(root,'calls.jsonl'),'utf8')).split('\n').filter(Boolean).length,beforeTaskCalls)
    const taskArgs={project_id:ordinaryId,operation_id:proposal,goal:'read only'}
    await writeFile(join(root,'owner-task-deny'),'ordinary tasks disabled')
    const denied=(await tool('control_task_submit',{...taskArgs,settings:ordinarySettings})).value
    assert.deepEqual(denied,{error:'task_settings_not_available'})
    const deniedCalls=(await readFile(join(root,'calls.jsonl'),'utf8')).split('\n').filter(Boolean).map(line=>JSON.parse(line))
    assert.equal(deniedCalls.filter(argv=>argv[1]==='task-submit'&&argv[3]===proposal).length,0)
    await rm(join(root,'owner-task-deny'))
    const task=(await tool('control_task_submit',{...taskArgs,settings:ordinarySettings})).value
    assert.deepEqual(task,{schema_version:1,project_id:ordinaryId,operation_id:proposal,state:'pending',effective_settings:ordinarySettings})
    assert.deepEqual((await tool('control_task_submit',taskArgs)).value,task)
    assert.deepEqual((await tool('control_task_status',{project_id:ordinaryId,operation_id:proposal})).value,task)
    assert.equal((await tool('control_task_submit',{...taskArgs,goal:'different text'})).value.outcome,'unconfirmed')
    const uncertainTask=(await tool('control_task_submit',{...taskArgs,operation_id:lostProposal})).value
    assert.equal(uncertainTask.outcome,'unconfirmed')
    assert.equal(uncertainTask.next,'control_task_status')
    assert.equal(uncertainTask.operation_id,lostProposal)
    assert.equal((await tool('control_task_status',{project_id:ordinaryId,operation_id:lostProposal})).value.state,'pending')
    const taskCalls=(await readFile(join(root,'calls.jsonl'),'utf8')).split('\n').filter(Boolean).map(line=>JSON.parse(line))
    assert.equal(taskCalls.filter(argv=>argv[1]==='task-submit'&&argv[3]===lostProposal).length,1)
    assert(!JSON.stringify(taskCalls).includes('read only'))
    assert.equal((await tool('update_request',{operation_id:proposal,action:'apply'})).rpcError,-32602)
    assert.equal((await tool('update_request',{operation_id:proposal,action:'check',project_id:'other-project'})).rpcError,-32602)
    assert.equal((await tool('update_request',{operation_id:proposal,action:'check'})).isError,true)
    await writeFile(join(root,'owner-updater'),'explicit updater opt-in')
    assert.equal((await tool('update_request',{operation_id:proposal,action:'check'})).value.state,'queued')
    const updateReceipt=(await tool('update_receipt',{operation_id:proposal})).value
    assert.equal(updateReceipt.state,'completed')
    assert.deepEqual(updateReceipt.result.installed_modules,[{module:'core',version:'0.0.999'}])
    assert.equal(updateReceipt.secret,undefined)
    const beforeViewCalls=(await readFile(join(root,'calls.jsonl'),'utf8')).split('\n').filter(Boolean).length
    for(const args of [
      {operation_id:proposal,view:'run_command'},
      {operation_id:proposal,view:'hive',chat_id:viewChatId},
      {operation_id:proposal,view:'chat'},
      {operation_id:proposal,view:'chat_context',chat_id:'local-assistant-chat-not-an-id'},
      {operation_id:proposal,view:'chat_summary',chat_id:viewChatId+'\n'},
      {operation_id:proposal+'\n',view:'operations'},
      {operation_id:proposal,view:'operations',project_id:'other-project'},
      {operation_id:proposal,view:'settings',path:'PRIVATE_PATH_FIXTURE'},
    ])assert.equal((await tool('ui_view_request',args)).rpcError,-32602)
    assert.equal((await tool('ui_view_receipt',{operation_id:proposal,view:'hive'})).rpcError,-32602)
    assert.equal((await readFile(join(root,'calls.jsonl'),'utf8')).split('\n').filter(Boolean).length,beforeViewCalls)
    const viewPending=(await tool('ui_view_request',{operation_id:proposal,view:'operations'})).value
    assert.deepEqual(viewPending,{schema_version:1,operation_id:proposal,view:'operations',chat_id:null,state:'pending',created_at_ms:10,updated_at_ms:10,view_generation:null})
    const viewApplied=(await tool('ui_view_receipt',{operation_id:proposal})).value
    assert.deepEqual(viewApplied,{...viewPending,state:'applied',updated_at_ms:20,view_generation:viewGeneration})
    const viewLost=(await tool('ui_view_request',{operation_id:lostProposal,view:'chat_context',chat_id:viewChatId})).value
    assert.equal(viewLost.outcome,'unconfirmed')
    assert.equal(viewLost.next,'ui_view_receipt')
    assert.equal((await tool('ui_view_receipt',{operation_id:lostProposal})).value.chat_id,viewChatId)
    assert.equal((await tool('ui_view_request',{operation_id:'ffffffff-ffff-4fff-8fff-ffffffffffff',view:'settings'})).isError,true)
    const viewCalls=(await readFile(join(root,'calls.jsonl'),'utf8')).split('\n').filter(Boolean).map(line=>JSON.parse(line)).filter(argv=>argv[1].startsWith('ui-view-'))
    assert.equal(viewCalls.filter(argv=>argv[1]==='ui-view-request'&&argv[3]===lostProposal).length,1)
    assert.deepEqual(viewCalls.find(argv=>argv[1]==='ui-view-request'&&argv[3]===lostProposal),['bridge','ui-view-request',id,lostProposal,'chat_context','--chat',viewChatId])
    assert.deepEqual(viewCalls.find(argv=>argv[1]==='ui-view-receipt'&&argv[3]===lostProposal),['bridge','ui-view-receipt',id,lostProposal])
    assert(!JSON.stringify(viewCalls).includes('PRIVATE_'))
    const schedules=await tool('schedule_inventory',{project_id:'other-project'})
    assert.equal(schedules.value.schedules[0].path,undefined)
    assert.equal(schedules.value.schedules[0].expected_revision,revision)
    assert.equal((await tool('schedule_set_enabled',{project_id:'other-project',operation_id:proposal,schedule_id:'schedule-1',expected_revision:'bad',enabled:false})).rpcError,-32602)
    const disabled=await tool('schedule_set_enabled',{project_id:'other-project',operation_id:proposal,schedule_id:'schedule-1',expected_revision:revision,enabled:false})
    assert.equal(disabled.value.schedule.enabled,false)
    assert.equal(disabled.value.affects_future_firings_only,true)
    child.stdin.end()
    assert.equal(await closed,0)
  }finally{
    if(child.exitCode===null){child.kill();await closed}
    await rm(root,{recursive:true,force:true})
  }
})
