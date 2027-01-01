// Реальный stdio-адаптер с синтетическим CLI. Нет установленной Eva, реальных ключей или сети.
import test from 'node:test'
import assert from 'node:assert/strict'
import { spawn } from 'node:child_process'
import { mkdtemp, writeFile, chmod, rm, readFile, unlink } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { createInterface } from 'node:readline'
import { deflateSync } from 'node:zlib'
import { validSnapshotPng, projectSnapshotImage } from './local-assistant-snapshot-image.mjs'
import { createLocalAssistantCredentialStore, loadLocalAssistantIdentity, localAssistantCredentialTarget } from './local-assistant-credential.mjs'

const id='local-assistant-aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa'
const profileId='12345678-1234-4234-8234-123456789abc'
const proposal='bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb'
const lostProposal='cccccccc-cccc-4ccc-8ccc-cccccccccccc'
const projectCancelled='aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa'
const projectUncertain='99999999-9999-4999-8999-999999999999'
const followupProofDenied='11111111-1111-4111-8111-111111111111'
const followupStale='22222222-2222-4222-8222-222222222222'
const followupStorageUnknown='33333333-3333-4333-8333-333333333333'
const followupPrivateDiagnostic='44444444-4444-4444-8444-444444444444'
const caps=['project_status','submit_proposal','get_proposal_status','cancel_proposal']
const ordinaryId='shell-project-'+'a'.repeat(64)
const revision='b'.repeat(64)
const viewChatId='local-assistant-chat-dddddddd-dddd-4ddd-8ddd-dddddddddddd'
const snapshotNav='12345678-1234-4234-8234-123456789abc'
const snapshotOp='87654321-4321-4321-8321-cba987654321'
const windowSnapshotOp='99999999-4444-4444-8444-999999999999'
const deniedWindowOp='99999999-4444-4444-8444-999999999998'
const diagnosticWindowOp='99999999-4444-4444-8444-999999999997'
const viewGeneration='eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee'
const readbackChat='aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee'
const readbackTask='bbbbbbbb-cccc-4ddd-8eee-ffffffffffff'
const makeValidRgbPngBase64=(()=>{
  const crc=data=>{let c=0xffffffff;for(const b of data){c^=b;for(let i=0;i<8;i++)c=(c>>>1)^((c&1)?0xedb88320:0)}return (c^0xffffffff)>>>0}
  const chunk=(type,data)=>{const code=Buffer.from(type,'latin1'),len=Buffer.alloc(4),sum=Buffer.alloc(4);len.writeUInt32BE(data.length);sum.writeUInt32BE(crc(Buffer.concat([code,data])));return Buffer.concat([len,code,data,sum])}
  const ihdr=Buffer.alloc(13);ihdr.writeUInt32BE(1,0);ihdr.writeUInt32BE(1,4);ihdr[8]=8;ihdr[9]=2
  const phys=Buffer.from([0,0,0x0b,0x13,0,0,0x0b,0x13,1])
  return Buffer.concat([Buffer.from([137,80,78,71,13,10,26,10]),chunk('IHDR',ihdr),chunk('pHYs',phys),chunk('IDAT',deflateSync(Buffer.from([0,12,24,36]))),chunk('IEND',Buffer.alloc(0))]).toString('base64')
})()
const ordinarySettings={permission_mode:'read_only',isolation_mode:'shared_workspace',
  provider_selection:'core_default',model_selection:'core_default',reasoning_selection:'core_default'}
const selectedSettings={route_id:proposal,revision:lostProposal,provider:'openai_compatible',profile_id:'rout',
  model:'qwen/qwen4-35b',reasoning_selection:'core_default'}
test('local assistant identity survives client restart and Eva update without exporting the signer', async()=>{
  let protectedBlob=null
  let storeCalls=0
  let createCalls=0
  const credentialStore={
    async read(){storeCalls++;return protectedBlob===null?null:Buffer.from(protectedBlob)},
    async createIfAbsent(candidate){
      createCalls++
      if(protectedBlob===null)protectedBlob=Buffer.from(candidate)
      return Buffer.from(protectedBlob)
    },
  }
  const first=await loadLocalAssistantIdentity(profileId,credentialStore)
  const afterRestart=await loadLocalAssistantIdentity(profileId,credentialStore)
  const afterUpdate=await loadLocalAssistantIdentity(profileId,credentialStore)
  assert.equal(storeCalls,3)
  assert.equal(createCalls,1)
  assert.equal(first.fingerprint,afterRestart.fingerprint)
  assert.equal(first.fingerprint,afterUpdate.fingerprint)
  assert.equal(first.publicHex,afterRestart.publicHex)
  assert.equal(localAssistantCredentialTarget(profileId),`EvoHime.LocalAssistant.Ed25519.v1.${profileId}`)
  assert.notEqual(localAssistantCredentialTarget(profileId),localAssistantCredentialTarget('87654321-4321-4321-8321-cba987654321'))
  const publicProjection={fingerprint:first.fingerprint,public_key:first.publicHex}
  assert.equal(JSON.stringify(publicProjection).includes('private_key'),false)
  assert.equal(JSON.stringify(publicProjection).includes(first.privateKey.export({type:'pkcs8',format:'der'}).toString('hex')),false)
  protectedBlob.fill(0)
})

test('production credential store exposes one profile-scoped identity and grant store',()=>{
  const store=createLocalAssistantCredentialStore(profileId)
  for(const method of ['read','createIfAbsent','readGrantId','saveGrantId']) assert.equal(typeof store[method],'function')
  assert.throws(()=>createLocalAssistantCredentialStore('invalid-profile'),/invalid_local_assistant_profile/)
})

test('local assistant identity is device scoped and corrupt credentials fail closed', async()=>{
  let deviceABlob=null
  let deviceBBlob=null
  const deviceA={read:async()=>deviceABlob===null?null:Buffer.from(deviceABlob),createIfAbsent:async candidate=>{
    if(deviceABlob===null)deviceABlob=Buffer.from(candidate)
    return Buffer.from(deviceABlob)
  }}
  const deviceB={read:async()=>deviceBBlob===null?null:Buffer.from(deviceBBlob),createIfAbsent:async candidate=>{
    if(deviceBBlob===null)deviceBBlob=Buffer.from(candidate)
    return Buffer.from(deviceBBlob)
  }}
  const first=await loadLocalAssistantIdentity(profileId,deviceA)
  const second=await loadLocalAssistantIdentity('87654321-4321-4321-8321-cba987654321',deviceB)
  assert.notEqual(first.fingerprint,second.fingerprint)
  const corrupt=Buffer.from('not-an-ed25519-private-key')
  let corruptCreates=0
  await assert.rejects(loadLocalAssistantIdentity(profileId,{read:async()=>Buffer.from(corrupt),createIfAbsent:async()=>{
    corruptCreates++
    return Buffer.from(corrupt)
  }}),/stored_identity_invalid/)
  assert.equal(corruptCreates,0)
  deviceABlob.fill(0)
  deviceBBlob.fill(0)
  corrupt.fill(0)
})

const selectedOperation='55555555-5555-4555-8555-555555555555'
const selectedLost='66666666-6666-4666-8666-666666666666'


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
const specialistsFlag=path.join(__dirname,'owner-specialists')
const autonomyFlag=path.join(__dirname,'owner-autonomy')
const autonomyRejectFlag=path.join(__dirname,'owner-autonomy-reject')
const autonomyRunIdleFlag=path.join(__dirname,'owner-autonomy-run-idle')
const autonomyStopIdleFlag=path.join(__dirname,'owner-autonomy-stop-idle')
const autonomyMalformedFlag=path.join(__dirname,'owner-autonomy-malformed')
const denyTaskFlag=path.join(__dirname,'owner-task-deny')
const ordinarySettings=${JSON.stringify(ordinarySettings)}
const selectedSettings=${JSON.stringify(selectedSettings)}
const selectedFlag=path.join(__dirname,'owner-selected-seed')
const updaterFlag=path.join(__dirname,'owner-updater')
const windowSnapshotFlag=path.join(__dirname,'owner-window-snapshot')
const logFile=path.join(__dirname,'calls.jsonl')
const activeGrantFlag=path.join(__dirname,'owner-grant-active')
const grantFailureFlag=path.join(__dirname,'grant-failure')
const proposalFile=path.join(__dirname,'proposals.json')
const taskFile=path.join(__dirname,'tasks.json')
const followupFlag=path.join(__dirname,'owner-followup')
const followupRouteDownFlag=path.join(__dirname,'followup-route-down')
const followupFile=path.join(__dirname,'followup.json')
const chatLifecycleFile=path.join(__dirname,'chat-lifecycle.json')
const chatManagementFlag=path.join(__dirname,'owner-chat-management')
const chatDeletionFlag=path.join(__dirname,'owner-chat-deletion')
const ordinaryCreateFlag=path.join(__dirname,'owner-ordinary-create')
const ordinaryCreateStatusFlag=path.join(__dirname,'owner-ordinary-create-status')
const ordinaryCreateOfflineFlag=path.join(__dirname,'owner-ordinary-create-offline')
const ordinaryCreateDenyFlag=path.join(__dirname,'owner-ordinary-create-deny')
const ordinaryCreateFile=path.join(__dirname,'ordinary-create.json')
const readbackFlag=path.join(__dirname,'owner-readback')
const readbackMalformedFlag=path.join(__dirname,'owner-readback-malformed')
const readbackUnsupportedFlag=path.join(__dirname,'owner-readback-unsupported')
const readbackStateFile=path.join(__dirname,'readback-state.txt')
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
  console.log(JSON.stringify({connection_id:'${id}',fingerprint:crypto.createHash('sha256').update(Buffer.from(input,'hex')).digest('hex'),state:fs.existsSync(activeGrantFlag)?'active':'pairing',version:1,expires_at_ms:12345,project_id:'DO_NOT_LEAK_PAIRING'}))
}else if(argv.length===6&&argv[0]==='bridge'&&argv[1]==='hive-autonomy'&&argv[2]==='${id}'){
  validateKey(input);admit();log()
  if(!fs.existsSync(fullFlag)||!fs.existsSync(autonomyFlag)||!['status','run','drain','stop'].includes(argv[4])||!['0','4','5'].includes(argv[5]))process.exit(7)
  if(fs.existsSync(autonomyRejectFlag)){console.error(fs.readFileSync(autonomyRejectFlag,'utf8'));process.exit(7)}
  const action=argv[4],operation_id=argv[3]
  if(action==='stop')process.exit(7)
  if(action==='run'&&argv[5]==='4')console.log(JSON.stringify({schema_version:1,operation_id,action,state:'applied',expected_settings_revision:4,settings_revision:5,
    observed_at_ms:100,replayed:false,read_back:{mode:'run',settings_revision:'5',autonomous_admission_enabled:true,
      proactive_evolution_enabled:true,autonomous_admission_paused:false}}))
  if(action==='status'&&fs.existsSync(autonomyMalformedFlag)){
    const malformed=fs.readFileSync(autonomyMalformedFlag,'utf8')
    const draining=malformed==='draining_unknown'
    console.log(JSON.stringify({schema_version:1,operation_id,action,mode:draining?'drain':'run',settings_revision:5,
      autonomous_admission_enabled:!draining,proactive_evolution_enabled:true,autonomous_admission_paused:draining,
      drain_observation:{state:draining?'draining':'not_draining',idle_confirmed:false,active_root_tasks:draining?1:0,
        active_child_workers:0,attention_observations:0,delivery_status:draining?'unknown':'pending',evidence:'coordinator_activity_only'}}))
  }else if(action==='status'&&fs.existsSync(autonomyRunIdleFlag))console.log(JSON.stringify({schema_version:1,operation_id,action,mode:'run',settings_revision:5,
    autonomous_admission_enabled:true,proactive_evolution_enabled:true,autonomous_admission_paused:false,
    drain_observation:{state:'not_draining',idle_confirmed:false,active_root_tasks:0,active_child_workers:0,attention_observations:0,delivery_status:'unknown',evidence:'coordinator_activity_only'}}))
  else if(action==='status'&&fs.existsSync(autonomyStopIdleFlag))console.log(JSON.stringify({schema_version:1,operation_id,action,mode:'stop',settings_revision:5,
    autonomous_admission_enabled:false,proactive_evolution_enabled:false,autonomous_admission_paused:false,
    drain_observation:{state:'not_draining',idle_confirmed:false,active_root_tasks:0,active_child_workers:0,attention_observations:0,delivery_status:'unknown',evidence:'coordinator_activity_only'}}))
  else if(action==='status'&&argv[5]==='4')console.log(JSON.stringify({schema_version:1,operation_id,action,mode:'drain',settings_revision:4,
    autonomous_admission_enabled:false,proactive_evolution_enabled:true,autonomous_admission_paused:true,
    drain_observation:{state:'draining',idle_confirmed:false,active_root_tasks:1,active_child_workers:0,attention_observations:0,delivery_status:'pending',evidence:'coordinator_activity_only'}}))
  else if(action==='status')console.log(JSON.stringify({schema_version:1,operation_id,action,mode:'drain',settings_revision:5,
    autonomous_admission_enabled:false,proactive_evolution_enabled:true,autonomous_admission_paused:true,
    drain_observation:{state:'unknown',idle_confirmed:false,active_root_tasks:0,active_child_workers:0,attention_observations:0,delivery_status:'unknown',evidence:'coordinator_activity_only'},secret:'PRIVATE_SECRET_FIXTURE'}))
  else if(action!=='run')console.log(JSON.stringify({schema_version:1,operation_id,action,state:'applied',expected_settings_revision:5,settings_revision:6,
    observed_at_ms:100,replayed:false,read_back:{mode:action,settings_revision:6,autonomous_admission_enabled:action==='run',
      proactive_evolution_enabled:true,autonomous_admission_paused:action==='drain'},secret:'PRIVATE_SECRET_FIXTURE'}))
}else if(argv.length===6&&argv[0]==='bridge'&&argv[2]==='${id}'&&argv[4]==='--project'&&['task-submit','task-submit-selected','task-status'].includes(argv[1])){
  const selected=argv[1]==='task-submit-selected', submitting=argv[1]!=='task-status', data=submitting?JSON.parse(input):null
  validateKey(submitting?data.private_key_pkcs8_hex:input);admit();log()
  if(!fs.existsSync(fullFlag)||argv[5]!=='${ordinaryId}')process.exit(7)
  const records=fs.existsSync(taskFile)?JSON.parse(fs.readFileSync(taskFile,'utf8')):{}
  const operation_id=argv[3];let row=records[operation_id]
  if(submitting){
    if(Object.keys(data).sort().join(',')!==(selected?'goal,private_key_pkcs8_hex,settings':'goal,private_key_pkcs8_hex'))process.exit(7)
    if(selected&&(!fs.existsSync(selectedFlag)||JSON.stringify(data.settings)!==JSON.stringify(selectedSettings)))process.exit(7)
    const digest=selected?crypto.createHash('sha256').update(JSON.stringify(data.settings),'utf8').digest('hex'):null
    if(row&&(row.goal!==data.goal||(row.settings_digest??null)!==digest))process.exit(7)
    if(!row){
      row={schema_version:1,project_id:argv[5],operation_id,state:'pending',goal:data.goal,
        effective_settings:selected?{permission_mode:'read_only',isolation_mode:'shared_workspace',route_policy:'verified_free_only',...data.settings}:ordinarySettings,
        ...(selected?{settings_digest:digest}:{})}
      records[operation_id]=row;fs.writeFileSync(taskFile,JSON.stringify(records))
    }
    if(operation_id==='${lostProposal}'||operation_id==='${selectedLost}')process.exit(7)
 }else if(!row)process.exit(7)
 else if(row.settings_digest&&operation_id==='${selectedOperation}'){
   const seed='eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee'
   const legacyShape=fs.existsSync(path.join(__dirname,'selected-legacy-shape'))
   row={...row,state:'admitted',execution_state:'queued',chat_id:'local-assistant-chat-'+seed,
     task_id:(legacyShape?'local-assistant-task-':'local-assistant-task-selected-')+seed}
 }
  console.log(JSON.stringify({...row,path:'PRIVATE_PATH_FIXTURE',raw_log:'PRIVATE_LOG_FIXTURE'}))
}else if(argv[0]==='bridge'&&argv[2]==='${id}'&&((argv.length===5&&argv[1]==='update-request')||(argv.length===4&&argv[1]==='update-receipt'))){
  validateKey(input);admit();log();if(!fs.existsSync(fullFlag)||!fs.existsSync(updaterFlag))process.exit(7)
  const action=argv[1]==='update-request'?argv[4]:'check'
  if(!['status','check'].includes(action))process.exit(7)
  const state=argv[1]==='update-request'?'queued':'completed'
  console.log(JSON.stringify({schema_version:1,operation_id:argv[3],action,state,created_at_ms:10,updated_at_ms:21,result:state==='queued'?null:{phase:'available',installed_modules:[{module:'core',version:'0.0.999',path:'PRIVATE_PATH_FIXTURE'}],available_modules:[],restart_required:false,observed_at_ms:20,check_outcome:'observed'},secret:'PRIVATE_SECRET_FIXTURE'}))
}else if(argv[0]==='bridge'&&argv[2]==='${id}'&&['ui-snapshot-request','ui-snapshot-receipt'].includes(argv[1])){
  validateKey(input);admit();log();if(!fs.existsSync(fullFlag))process.exit(7)
  const request=argv[1]==='ui-snapshot-request'
  if([ '${windowSnapshotOp}', '${deniedWindowOp}', '${diagnosticWindowOp}' ].includes(argv[3])){
    if(argv.length!==5||argv[4]!=='app-window'||!fs.existsSync(windowSnapshotFlag))process.exit(7)
    const blocked=argv[3]==='${diagnosticWindowOp}'&&!request
    console.log(JSON.stringify({schema_version:1,operation_id:argv[3],navigation_operation_id:null,view_generation:null,region:'app_window',state:blocked?'blocked':request?'pending':'captured',...(blocked?{diagnostic_reason:'renderer_attestation_rejected'}:!request?{mime_type:'image/png',width:1,height:1,image_base64:'${makeValidRgbPngBase64}'}:{})}))
  }else if(argv[3]==='${snapshotOp}'){
    if(request&&(argv.length!==6||argv[4]!=='${snapshotNav}'||argv[5]!=='${viewGeneration}')||!request&&argv.length!==4)process.exit(7)
    console.log(JSON.stringify({schema_version:1,operation_id:argv[3],navigation_operation_id:'${snapshotNav}',view_generation:'${viewGeneration}',region:'appearance_theme_cards',state:request?'pending':'captured',...(!request?{mime_type:'image/png',width:1,height:1,image_base64:'PRIVATE_NOT_PNG'}:{})}))
  }else process.exit(7)
}else if(argv[0]==='bridge'&&argv[2]==='${id}'&&((argv[1]==='chat-lifecycle-request'&&argv.length===7)||(argv[1]==='chat-lifecycle-receipt'&&argv.length===6))){
  validateKey(input);admit();log()
  if(!fs.existsSync(fullFlag)||!fs.existsSync(chatManagementFlag)||argv[4]!=='${ordinaryId}'||argv[5]!=='${viewChatId}')process.exit(7)
  const records=fs.existsSync(chatLifecycleFile)?JSON.parse(fs.readFileSync(chatLifecycleFile,'utf8')):{}
  const operation_id=argv[3];let row=records[operation_id]
  if(argv[1]==='chat-lifecycle-request'){
    if(!['inspect','archive','unarchive','delete'].includes(argv[6])||argv[6]==='delete'&&!fs.existsSync(chatDeletionFlag)||row&&row.action!==argv[6])process.exit(7)
    if(!row){row={schema_version:1,operation_id,project_id:argv[4],chat_id:argv[5],action:argv[6],state:'pending',archived:null,deleted:null,created_at_ms:10,updated_at_ms:10};records[operation_id]=row;fs.writeFileSync(chatLifecycleFile,JSON.stringify(records))}
    if(operation_id==='${lostProposal}')process.exit(7)
  }else if(!row)process.exit(7)
  else row={...row,state:'applied',archived:row.action==='delete'?null:row.action==='archive',deleted:row.action==='delete',updated_at_ms:20}
  console.log(JSON.stringify({...row,path:'PRIVATE_PATH_FIXTURE',chat_text:'PRIVATE_CHAT_FIXTURE'}))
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
  if(row.view==='settings'&&operation_id!=='${snapshotNav}')row={...row,state:'applied',view_generation:null}
  console.log(JSON.stringify({...row,private_path:'PRIVATE_PATH_FIXTURE',chat_text:'PRIVATE_CHAT_FIXTURE',secret:'PRIVATE_SECRET_FIXTURE'}))
}else if((argv.length===8||argv.length===10)&&argv[0]==='bridge'&&argv[2]==='${id}'&&argv[4]==='--project'&&argv[6]==='--chat'&&['task-enqueue','task-queue-status','task-enqueue-selected','task-queue-status-selected'].includes(argv[1])){
  const selected=argv[1].endsWith('-selected'),submitting=argv[1].startsWith('task-enqueue'),data=submitting?JSON.parse(input):null
  const model=selected?argv[9]:'qwen/qwen4-35b'
  if(selected&&(!fs.existsSync(selectedFlag)||argv.length!==10||argv[8]!=='--model'||model!=='fixture/other-model'))process.exit(7)
  if(!selected&&argv.length!==8)process.exit(7)
  validateKey(submitting?data.private_key_pkcs8_hex:input);admit();log()
  if(!fs.existsSync(fullFlag)||!fs.existsSync(followupFlag)||submitting&&fs.existsSync(followupRouteDownFlag)||argv[5]!=='${ordinaryId}'||argv[7]!=='${viewChatId}')process.exit(7)
  const records=fs.existsSync(followupFile)?JSON.parse(fs.readFileSync(followupFile,'utf8')):{}
  const operation_id=argv[3];let row=records[operation_id]
  if(row&&(row.selected!==selected||row.model!==model))process.exit(7)
  if(submitting){
    if(Object.keys(data).sort().join(',')!=='goal,private_key_pkcs8_hex'||row&&row.goal!==data.goal)process.exit(7)
    if(operation_id==='${followupProofDenied}'){process.stderr.write('core_followup_rejected_verified_free_refresh_not_authorized\\n');process.exit(7)}
    if(operation_id==='${followupStale}'){process.stderr.write('core_followup_rejected_verified_free_task_authority_stale\\n');process.exit(7)}
    if(operation_id==='${followupPrivateDiagnostic}'){process.stderr.write('core_followup_rejected_proof_rejected\\nPRIVATE_PROVIDER_DIAGNOSTIC\\n');process.exit(7)}
    if(!row){row={schema_version:1,project_id:argv[5],chat_id:argv[7],operation_id,state:'queued',goal:data.goal,selected,model};records[operation_id]=row;fs.writeFileSync(followupFile,JSON.stringify(records))}
    if(operation_id==='${lostProposal}')process.exit(7)
    if(operation_id==='${followupStorageUnknown}'){process.stderr.write('core_followup_rejected_storage_failed\\n');process.exit(7)}
  }else if(!row){process.stderr.write('core_followup_rejected_task_request_not_available\\n');process.exit(7)}
  else row={...row,state:'admitted',task_id:'local-assistant-task-followup-'+argv[7].slice('local-assistant-chat-'.length)+'-eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee',execution_state:'completed'}
  console.log(JSON.stringify({...row,effective_settings:{permission_mode:'read_only',isolation_mode:'shared_workspace',provider:'openai_compatible',profile_id:'rout',model:row.model,reasoning_selection:'core_default',route_policy:'verified_free_only'},private_path:'PRIVATE_PATH_FIXTURE',chat_text:'PRIVATE_CHAT_FIXTURE'}))
}else if(argv.length===3&&argv[0]==='bridge'&&argv[1]==='project-inventory'&&argv[2]==='${id}'){
  validateKey(input);admit();log();if(!fs.existsSync(fullFlag))process.exit(7)
  console.log(JSON.stringify({schema_version:1,projects:[{project_id:'${ordinaryId}',label:'Ordinary project',identity_digest:'${revision}',path:'PRIVATE_PATH_FIXTURE',...(fs.existsSync(ordinaryCreateFlag)?{project_version:3}:{})}],truncated:false,ordinary_task_settings:ordinarySettings,ordinary_task_scope_allowed:!fs.existsSync(denyTaskFlag),ordinary_task_selected_scope_allowed:!fs.existsSync(denyTaskFlag)&&fs.existsSync(selectedFlag),ordinary_chat_readback_supported:!fs.existsSync(readbackUnsupportedFlag),ordinary_chat_readback_scope_allowed:fs.existsSync(readbackFlag),...(fs.existsSync(ordinaryCreateStatusFlag)?{ordinary_project_create_status_scope_allowed:!fs.existsSync(ordinaryCreateDenyFlag)}:{}),...(fs.existsSync(ordinaryCreateFlag)?{ordinary_project_create_scope_allowed:!fs.existsSync(ordinaryCreateOfflineFlag)&&!fs.existsSync(ordinaryCreateDenyFlag)}:{}),...(!fs.existsSync(denyTaskFlag)?{ordinary_route_catalog:{scope:'configured_followup_compatible_default_only',selection_available:fs.existsSync(selectedFlag),state:'configured',truncated:false,routes:[{route_id:'${proposal}',revision:'${lostProposal}',provider:'openai_compatible',profile_id:'rout',model:'qwen/qwen4-35b',availability:'configured',reasoning_effort_configurable:false,secret:'PRIVATE_SECRET_FIXTURE'}]},ordinary_route_catalog_v2:{scope:'configured_verified_free_candidates',selection_available:fs.existsSync(selectedFlag),state:'configured',truncated:false,routes:[{route_id:'${proposal}',revision:'${lostProposal}',provider:'openai_compatible',profile_id:'rout',model:'qwen/qwen4-35b',availability:'configured',reasoning_effort_configurable:false,secret:'PRIVATE_SECRET_FIXTURE'},{route_id:'aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee',revision:'aaaaaaaa-bbbb-4ccc-8ddd-ffffffffffff',provider:'openai_compatible',profile_id:'rout',model:'fixture/other-model',availability:'configured',reasoning_effort_configurable:false}]}}:{}),...(fs.existsSync(chatManagementFlag)?{chat_management_scope_allowed:true}:{}),...(fs.existsSync(chatDeletionFlag)?{chat_deletion_scope_allowed:true}:{}),...(fs.existsSync(followupFlag)?{ordinary_followup_scope_allowed:!fs.existsSync(denyTaskFlag)&&!fs.existsSync(followupRouteDownFlag),ordinary_followup_status_scope_allowed:!fs.existsSync(denyTaskFlag),
    ordinary_selected_followup_scope_allowed:!fs.existsSync(denyTaskFlag)&&fs.existsSync(selectedFlag)&&!fs.existsSync(followupRouteDownFlag),
    ordinary_selected_followup_status_scope_allowed:!fs.existsSync(denyTaskFlag)&&fs.existsSync(selectedFlag)}:{})}))
}else if(argv[0]==='bridge'&&argv[1]==='ordinary-chat-readback'&&argv[2]==='${id}'){
  validateKey(input);admit();log()
  if(!fs.existsSync(readbackFlag)||argv[3]!=='--project'||argv[4]!=='${ordinaryId}')process.exit(7)
  const inventory=argv[5]==='inventory'&&argv.length===6
  const snapshot=argv[5]==='snapshot'&&argv[6]==='--chat'&&argv[7]==='${readbackChat}'&&argv[8]==='--task'&&argv[9]==='${readbackTask}'&&argv.length===10
  if(!inventory&&!snapshot)process.exit(7)
  if(fs.existsSync(readbackMalformedFlag)){console.log(JSON.stringify({schema_version:1,project_id:'${ordinaryId}',chats:[],truncated:false,chat_text:'PRIVATE_CHAT_FIXTURE'}));process.exit(0)}
  console.log(JSON.stringify(inventory?{schema_version:1,project_id:'${ordinaryId}',chats:[{chat_id:'${readbackChat}',created_at_ms:1,updated_at_ms:2}],truncated:false}:{schema_version:1,project_id:'${ordinaryId}',chat:{chat_id:'${readbackChat}',created_at_ms:1,updated_at_ms:2},task_id:'${readbackTask}',task_state:fs.existsSync(readbackStateFile)?fs.readFileSync(readbackStateFile,'utf8'):'unknown',goals:[],goals_truncated:false}))
}else if(argv[0]==='bridge'&&argv[1]==='ordinary-project-create'&&argv[2]==='${id}'&&argv.length===4){
  const data=JSON.parse(input);validateKey(data.private_key_pkcs8_hex);admit();log();if(!fs.existsSync(ordinaryCreateFlag)||fs.existsSync(ordinaryCreateOfflineFlag)||fs.existsSync(ordinaryCreateDenyFlag)||data.schema_version!==1||Object.keys(data).sort().join(',')!=='private_key_pkcs8_hex,project_name,project_path_intent,schema_version')process.exit(7)
  const operation_id=argv[3],request_digest=crypto.createHash('sha256').update(JSON.stringify({schema_version:data.schema_version,operation_id,project_path_intent:data.project_path_intent,project_name:data.project_name}),'utf8').digest('hex')
  const records=fs.existsSync(ordinaryCreateFile)?JSON.parse(fs.readFileSync(ordinaryCreateFile,'utf8')):{}
  if(records[operation_id]){if(records[operation_id].request_digest!==request_digest){process.stderr.write('core_ordinary_project_create_rejected_idempotency_conflict\\n');process.exit(7)}console.log(JSON.stringify(records[operation_id].receipt));process.exit(0)}
  const receipt=data.project_path_intent==='C:/cancelled'?{schema_version:1,operation_id,state:'rejected',error_code:'owner_cancelled',created_at_ms:10,updated_at_ms:11}:
    data.project_path_intent==='C:/uncertain'?{schema_version:1,operation_id,state:'unknown',error_code:'owner_outcome_unknown',created_at_ms:10,updated_at_ms:12}:
    {schema_version:1,operation_id,state:'completed',error_code:null,created_at_ms:10,updated_at_ms:11,project_id:'shell-project-'+'f'.repeat(64),project_version:1,identity_digest:'${revision}'}
  records[operation_id]={request_digest,receipt};fs.writeFileSync(ordinaryCreateFile,JSON.stringify(records));
  if(data.project_path_intent==='C:/uncertain')process.exit(7)
  console.log(JSON.stringify(receipt))
}else if(argv[0]==='bridge'&&argv[1]==='ordinary-create-status'&&argv[2]==='${id}'&&argv.length===4){
  validateKey(input);admit();log();if(!fs.existsSync(fullFlag)||!fs.existsSync(ordinaryCreateStatusFlag)||fs.existsSync(ordinaryCreateDenyFlag)||!fs.existsSync(ordinaryCreateFile))process.exit(7)
  const records=JSON.parse(fs.readFileSync(ordinaryCreateFile,'utf8')),record=records[argv[3]];if(!record)process.exit(7);console.log(JSON.stringify(record.receipt))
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
}else if(argv.length===7&&argv[0]==='bridge'&&argv[1]==='hive-specialists'&&argv[2]==='${id}'&&argv[5]==='--project'){
  const data=JSON.parse(input);if(Object.keys(data).sort().join(',')!=='payload,private_key_pkcs8_hex')process.exit(5)
  validateKey(data.private_key_pkcs8_hex);admit();log()
  if(!fs.existsSync(specialistsFlag)||argv[6]!==JSON.parse(data.payload).project_id)process.exit(7)
  const request=JSON.parse(data.payload);if(!['list','save','set_state'].includes(request.operation))process.exit(7)
  const mode=fs.readFileSync(specialistsFlag,'utf8')
  const page={project_binding_digest:'a'.repeat(64),rows:[],next_after:null}
  if(request.include_route_catalog===true&&mode!=='legacy-owner-page') {
    page.configured_routes=[{settings:{route:{backend:'model_gateway',route_ref:'hive',provider:'openai_compatible',provider_profile:'rout'},
      model:'qwen/qwen4-35b',reasoning_effort:null},selectable:true,unsupported_reason:null}]
    page.inherited_runtime_unavailable_reason=null
  }
  const response={request_id:'fixture',accepted:true,project_id:argv[6],operation_id:argv[3],result:{kind:'list',page}}
  if(request.operation!=='list'){
    const create=argv[4]==='create'
    const specialistId=create?'specialist-'+argv[3]:request.specialist_id
    const receipt={operation_id:argv[3],project_id:argv[6],project_binding_digest:request.expected_binding_digest,
      specialist_id:specialistId,binding_revision:create?1:request.expected.binding_revision+1,
      agent:{revision:create?1:request.expected.agent.revision+1,hash:'b'.repeat(64)},
      profile_id:'specialist-profile-'+specialistId.slice('specialist-'.length),profile:create?{revision:1,hash:'c'.repeat(64)}:request.expected.profile,
      state:request.operation==='save'?request.draft.state:request.state,committed_at_ms:100}
    if(mode==='wrong-receipt-id')receipt.specialist_id='specialist-wrong'
    response.result={kind:'save',receipt}
  }
  if(mode==='bad-route-catalog')page.configured_routes=[{settings:{route:{backend:'model_gateway',route_ref:'hive_fallback',provider:'openai_compatible',provider_profile:'rout'},
    model:'qwen/qwen4-35b',reasoning_effort:null},selectable:true,unsupported_reason:null}]
  if(mode==='bad-reason-selectable'&&page.configured_routes?.[0])page.configured_routes[0].unsupported_reason='specialist_reasoning_unavailable'
  if(mode==='private-route-catalog'&&page.configured_routes?.[0])page.configured_routes[0].url='https://private.invalid'
  if(mode==='specialist-route-rejected') { Object.assign(response,{accepted:false,error_code:'specialist_model_or_effort_not_configured'}); delete response.result }
  if(mode==='specialist-storage-unknown') { Object.assign(response,{accepted:false,error_code:'specialist_storage_unavailable'}); delete response.result }
  if(mode==='specialist-unknown-reason') { Object.assign(response,{accepted:false,error_code:'private_provider_diagnostic'}); delete response.result }
  if(mode==='specialist-rejection-wrong-operation') { Object.assign(response,{accepted:false,error_code:'specialist_route_not_configured',operation_id:'wrong-operation'}); delete response.result }
  if(mode==='wrong-kind')response.result={kind:'get',specialist:{instruction:'PRIVATE_SECRET_FIXTURE'}}
  if(mode==='wrong-project')response.project_id='wrong-project'
  console.log(JSON.stringify(response))
}else if(argv.length===5&&argv[0]==='bridge'&&argv[1]==='status'&&argv[2]==='${id}'&&argv[3]==='--project'){
  validateKey(input);admit();log()
  if(!fs.existsSync(fullFlag)||!['safe-project','other-project','wrong-projection'].includes(argv[4]))process.exit(7)
  const target=argv[4]==='wrong-projection'?'other-project':argv[4]
  const specialistMode=fs.existsSync(specialistsFlag)?fs.readFileSync(specialistsFlag,'utf8'):''
  const projectCaps=specialistMode==='forged-scope'?['project_status','project_specialists']:[...${JSON.stringify(caps)},...(specialistMode?['project_specialists']:[])]
  console.log(JSON.stringify({schema_version:1,observed_at_ms:12345,project_id:target,label:'Fixture',paused:false,queen_status:'active',reason_code:null,active_agents:2,attention_count:0,survey_stale:false,last_scan_ms:null,capabilities:projectCaps}))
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
  if(fs.existsSync(grantFailureFlag)){console.error(fs.readFileSync(grantFailureFlag,'utf8'));process.exit(7)}
  if(fs.existsSync(inventoryFlag)||fs.existsSync(fullFlag))process.exit(7)
  console.log(JSON.stringify({schema_version:1,observed_at_ms:12345,project_id:'safe-project',label:'Fixture',paused:false,queen_status:'active',reason_code:null,active_agents:2,attention_count:0,survey_stale:false,last_scan_ms:null,capabilities:permitted()?[...${JSON.stringify(caps)},...(fs.existsSync(specialistsFlag)?['project_specialists']:[])]:['project_status'],path:'PRIVATE_PATH_FIXTURE',secret:'PRIVATE_SECRET_FIXTURE'}))
}else if(argv.length===3&&argv[0]==='bridge'&&argv[1]==='inventory'&&argv[2]==='${id}'){
  validateKey(input);admit();log()
  if(fs.existsSync(grantFailureFlag)){console.error(fs.readFileSync(grantFailureFlag,'utf8'));process.exit(7)}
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

async function withBridgeFixture(run) {
  const root=await mkdtemp(join(tmpdir(),'eva-local-bridge-fixture-'))
  const executable=join(root,'eva')
  await writeFile(executable,fake)
  await chmod(executable,0o700)
  const adapter=fileURLToPath(new URL('./local-assistant-mcp-test-runner.mjs',import.meta.url))
  let child,lines,closed
  const start=clientProfile=>{
    child=spawn(process.execPath,[adapter,executable,clientProfile],{stdio:['pipe','pipe','pipe'],shell:false,env:{...process.env,MCP_TEST_SECRET:'SYNTHETIC_SECRET',EVOHIME_LAUNCH_CONTEXT:'SYNTHETIC_DEV_OVERRIDE'}})
    lines=createInterface({input:child.stdout})[Symbol.asyncIterator]()
    closed=new Promise((resolve,reject)=>{child.on('close',code=>resolve(code));child.on('error',reject)})
    child.stderr.resume()
  }
  start(profileId)
  const stop=()=>{if(child.exitCode===null)child.stdin.end();return closed}
  const restart=async(clientProfile=profileId)=>{const code=await stop();start(clientProfile);return code}
  let counter=0
  async function rpc(method,params={}) {
    const id=++counter
    child.stdin.write(JSON.stringify({jsonrpc:'2.0',id,method,params})+'\n')
    for(;;) {
      const line=await lines.next()
      assert.equal(line.done,false)
      const result=JSON.parse(line.value)
      if(result.method==='notifications/tools/list_changed'&&result.id===undefined)continue
      assert.equal(result.id,id)
      return result
    }
  }
  async function tool(name,args={}) {
    const response=await rpc('tools/call',{name,arguments:args})
    if(response.error) return {rpcError:response.error.code}
    return {isError:response.result.isError,value:JSON.parse(response.result.content[0].text)}
  }
  const notifyInitialized=()=>child.stdin.write(JSON.stringify({jsonrpc:'2.0',method:'notifications/initialized'})+'\n')
  try{
    const expectedExitCode=await run({root,rpc,tool,notifyInitialized,restart,stop})??0
    assert.equal(await stop(),expectedExitCode)
  }finally{
    if(child.exitCode===null){child.kill();await closed}
    await rm(root,{recursive:true,force:true})
  }
}

test('local MCP adapter uses fixed CLI argv, validates scope, redacts outputs and reports uncertain proposal outcomes', {timeout:150_000},async()=>{
  await withBridgeFixture(async({root,rpc,tool,notifyInitialized})=>{
    assert.equal((await rpc('tools/list')).error.code,-32002)
    await rpc('initialize',{protocolVersion:'2025-03-26'})
    notifyInitialized()
    assert.deepEqual((await rpc('tools/list')).result.tools.map(tool=>tool.name),['request_pairing','hive_inventory',...caps.slice(0,3),'hive_lifecycle','global_hive_autonomy','control_task_submit','control_task_status','project_inventory','schedule_inventory','schedule_set_enabled','update_request','update_receipt','ui_view_request','ui_view_receipt','ui_snapshot_request','ui_snapshot_receipt','chat_lifecycle_request','chat_lifecycle_receipt',caps[3]])
    assert.equal((await tool('project_status')).isError,true)
    assert.equal((await tool('submit_proposal',{proposal_id:proposal,goal:'test'})).value.error,'request_pairing_first')
    assert.equal((await tool('approve',{proposal_id:proposal})).rpcError,-32602)
    const pairing=(await tool('request_pairing')).value
    assert.equal(pairing.connection_id,id)
    assert.equal(pairing.version,1)
    assert.match(pairing.fingerprint,/^[a-f0-9]{64}$/)
    assert.equal(pairing.project_id,undefined)
    const sameProfilePairing=(await tool('request_pairing')).value
    assert.equal(sameProfilePairing.connection_id,pairing.connection_id)
    assert.equal(sameProfilePairing.fingerprint,pairing.fingerprint)
    assert.equal(sameProfilePairing.version,pairing.version)
    assert.equal(sameProfilePairing.expires_at_ms,pairing.expires_at_ms)
    assert.equal(sameProfilePairing.project_id,undefined)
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
    await writeFile(join(root,'owner-autonomy'),'explicit global autonomy capability')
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
    assert.equal((await tool('global_hive_autonomy',{operation_id:proposal,action:'drain'})).rpcError,-32602)
    assert.equal((await tool('global_hive_autonomy',{operation_id:proposal,action:'run',expected_settings_revision:-1})).rpcError,-32602)
    assert.equal((await tool('global_hive_autonomy',{operation_id:proposal,action:'apply',expected_settings_revision:5})).rpcError,-32602)
    await writeFile(join(root,'owner-autonomy-reject'),'revision_conflict')
    assert.deepEqual((await tool('global_hive_autonomy',{operation_id:proposal,action:'status',expected_settings_revision:0})),{
      isError:true,value:{error:'revision_conflict',outcome:'request_rejected',operation_id:proposal,action:'status'}
    })
    await writeFile(join(root,'owner-autonomy-reject'),'storage_failed')
    assert.deepEqual((await tool('global_hive_autonomy',{operation_id:lostProposal,action:'run',expected_settings_revision:5})),{
      isError:true,value:{error:'storage_failed',outcome:'unconfirmed',operation_id:lostProposal,action:'run',
        expected_settings_revision:5,next:'global_hive_autonomy'}
    })
    await writeFile(join(root,'owner-autonomy-reject'),'operation_id_conflict')
    assert.deepEqual((await tool('global_hive_autonomy',{operation_id:proposal,action:'drain',expected_settings_revision:5})),{
      isError:true,value:{error:'operation_id_conflict',outcome:'request_rejected',operation_id:proposal,action:'drain',
        expected_settings_revision:5,next:'global_hive_autonomy'}
    })
    await unlink(join(root,'owner-autonomy-reject'))
    const autonomyStatus=(await tool('global_hive_autonomy',{operation_id:proposal,action:'status',expected_settings_revision:5})).value
    assert.equal((await tool('global_hive_autonomy',{operation_id:proposal,action:'status',expected_settings_revision:0})).value.settings_revision,5)
    assert.equal(autonomyStatus.drain_observation.state,'unknown')
    assert.equal(autonomyStatus.drain_observation.delivery_status,'unknown')
    assert.equal(autonomyStatus.drain_observation.idle_confirmed,false)
    assert.equal(autonomyStatus.secret,undefined)
    const drainActive=(await tool('global_hive_autonomy',{operation_id:proposal,action:'status',expected_settings_revision:4})).value
    assert.equal(drainActive.mode,'drain')
    assert.equal(drainActive.drain_observation.state,'draining')
    assert.equal(drainActive.drain_observation.active_root_tasks,1)
    assert.equal((await tool('global_hive_autonomy',{operation_id:proposal,action:'run',expected_settings_revision:4})).isError,true)
    const autonomyDrain=(await tool('global_hive_autonomy',{operation_id:lostProposal,action:'drain',expected_settings_revision:5})).value
    assert.equal(autonomyDrain.read_back.mode,'drain')
    assert.equal(autonomyDrain.secret,undefined)
    await writeFile(join(root,'owner-autonomy-run-idle'),'zero workers in run mode')
    const autonomyRunIdle=(await tool('global_hive_autonomy',{operation_id:proposal,action:'status',expected_settings_revision:0})).value
    assert.equal(autonomyRunIdle.mode,'run')
    assert.equal(autonomyRunIdle.drain_observation.state,'not_draining')
    assert.equal(autonomyRunIdle.drain_observation.delivery_status,'unknown')
    assert.equal(autonomyRunIdle.drain_observation.idle_confirmed,false)
    await unlink(join(root,'owner-autonomy-run-idle'))
    await writeFile(join(root,'owner-autonomy-stop-idle'),'zero workers in stop mode')
    const autonomyStopIdle=(await tool('global_hive_autonomy',{operation_id:proposal,action:'status',expected_settings_revision:0})).value
    assert.equal(autonomyStopIdle.mode,'stop')
    assert.equal(autonomyStopIdle.drain_observation.state,'not_draining')
    assert.equal(autonomyStopIdle.drain_observation.delivery_status,'unknown')
    assert.equal(autonomyStopIdle.drain_observation.idle_confirmed,false)
    await unlink(join(root,'owner-autonomy-stop-idle'))
    await writeFile(join(root,'owner-autonomy-malformed'),'non_draining_pending')
    assert.equal((await tool('global_hive_autonomy',{operation_id:proposal,action:'status',expected_settings_revision:0})).isError,true)
    await writeFile(join(root,'owner-autonomy-malformed'),'draining_unknown')
    assert.equal((await tool('global_hive_autonomy',{operation_id:proposal,action:'status',expected_settings_revision:0})).isError,true)
    await unlink(join(root,'owner-autonomy-malformed'))
    assert.equal((await tool('global_hive_autonomy',{operation_id:'dddddddd-dddd-4ddd-8ddd-dddddddddddd',action:'stop',expected_settings_revision:5})).isError,true)
    const ordinary=(await tool('project_inventory')).value
    assert.deepEqual(ordinary.projects,[{project_id:ordinaryId,label:'Ordinary project',identity_digest:revision}])
    assert.deepEqual(ordinary.ordinary_task_settings,ordinarySettings)
    assert.equal(ordinary.ordinary_task_scope_allowed,true)
    assert.equal(ordinary.ordinary_route_catalog.selection_available,false)
    assert.equal(ordinary.ordinary_route_catalog.routes[0].model,'qwen/qwen4-35b')
    assert(!JSON.stringify(ordinary.ordinary_route_catalog).includes('PRIVATE_SECRET_FIXTURE'))
    assert(!(await rpc('tools/list')).result.tools.some(row=>['ordinary_project_create','ordinary_create_status'].includes(row.name)))
    await writeFile(join(root,'owner-ordinary-create'),'owner create handler capability')
    const createOnlyInventory=(await tool('project_inventory')).value
    assert.equal(createOnlyInventory.ordinary_project_create_scope_allowed,true)
    assert.equal(createOnlyInventory.ordinary_project_create_status_scope_allowed,undefined)
    assert(!(await rpc('tools/list')).result.tools.some(row=>['ordinary_project_create','ordinary_create_status'].includes(row.name)))
    await writeFile(join(root,'owner-ordinary-create-status'),'owner exact receipt scope')
    const createInventory=(await tool('project_inventory')).value
    assert.equal(createInventory.ordinary_project_create_scope_allowed,true)
    assert.equal(createInventory.ordinary_project_create_status_scope_allowed,true)
    const createTools=(await rpc('tools/list')).result.tools.map(row=>row.name)
    assert(createTools.includes('ordinary_project_create'));assert(createTools.includes('ordinary_create_status'))
    const createdProject=(await tool('ordinary_project_create',{operation_id:lostProposal,project_path_intent:'C:/authorized/work',project_name:'Test'})).value
    assert.equal(createdProject.state,'completed');assert.equal(createdProject.project_version,1)
    assert.equal(JSON.stringify(createdProject).includes('C:/authorized/work'),false)
    assert.equal(createdProject.project_path,undefined);assert.equal(createdProject.path,undefined)
    const createdProjectStatus=(await tool('ordinary_create_status',{operation_id:lostProposal})).value
    assert.equal(createdProjectStatus.project_id,createdProject.project_id);assert.equal(createdProjectStatus.state,'completed')
    assert.equal(createdProjectStatus.path,undefined);assert.equal(createdProjectStatus.project_path,undefined)
    const changedIntent=await tool('ordinary_project_create',{operation_id:lostProposal,project_path_intent:'C:/changed/work',project_name:'Test'})
    assert.equal(changedIntent.isError,true);assert.equal(changedIntent.value.outcome,'request_rejected')
    assert.equal(changedIntent.value.error,'idempotency_conflict');assert.equal(changedIntent.value.operation_id,lostProposal)
    assert.equal(changedIntent.value.next,undefined);assert.equal(changedIntent.value.project_id,undefined)
    assert.equal(changedIntent.value.path,undefined);assert.equal(changedIntent.value.project_path,undefined)
    assert.equal((await tool('ordinary_create_status',{operation_id:projectCancelled,project_id:ordinaryId})).rpcError,-32602)
    const cancelledProject=(await tool('ordinary_project_create',{operation_id:projectCancelled,project_path_intent:'C:/cancelled',project_name:'Cancelled'})).value
    assert.equal(cancelledProject.state,'rejected');assert.equal(cancelledProject.error_code,'owner_cancelled')
    const uncertainProject=await tool('ordinary_project_create',{operation_id:projectUncertain,project_path_intent:'C:/uncertain',project_name:'Uncertain'})
    assert.equal(uncertainProject.isError,true);assert.equal(uncertainProject.value.outcome,'unconfirmed')
    assert.equal(uncertainProject.value.operation_id,projectUncertain);assert.equal(uncertainProject.value.next,'ordinary_create_status')
    const unknownProject=(await tool('ordinary_create_status',{operation_id:projectUncertain})).value
    assert.equal(unknownProject.state,'unknown');assert.equal(unknownProject.error_code,'owner_outcome_unknown')
    await writeFile(join(root,'owner-ordinary-create-offline'),'simulate owner shell offline')
    const offlineInventory=(await tool('project_inventory')).value
    assert.equal(offlineInventory.ordinary_project_create_scope_allowed,false)
    assert.equal(offlineInventory.ordinary_project_create_status_scope_allowed,true)
    const offlineTools=(await rpc('tools/list')).result.tools.map(row=>row.name)
    assert(!offlineTools.includes('ordinary_project_create'));assert(offlineTools.includes('ordinary_create_status'))
    const offlineCancelled=(await tool('ordinary_create_status',{operation_id:projectCancelled})).value
    assert.equal(offlineCancelled.state,'rejected');assert.equal(offlineCancelled.error_code,'owner_cancelled')
    await rm(join(root,'owner-ordinary-create-offline'))
    await writeFile(join(root,'owner-ordinary-create-deny'),'simulate revoked create and status scope')
    const deniedInventory=(await tool('project_inventory')).value
    assert.equal(deniedInventory.ordinary_project_create_scope_allowed,false)
    assert.equal(deniedInventory.ordinary_project_create_status_scope_allowed,false)
    assert.equal((await tool('ordinary_project_create',{operation_id:projectUncertain,project_path_intent:'C:/denied',project_name:'Denied'})).rpcError,-32602)
    assert.equal((await tool('ordinary_create_status',{operation_id:projectCancelled})).rpcError,-32602)
    await rm(join(root,'owner-ordinary-create-deny'))
    await tool('project_inventory')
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
    assert(!(await rpc('tools/list')).result.tools.some(row=>row.name==='control_task_submit_selected'))
    const selectedArgs={project_id:ordinaryId,operation_id:selectedOperation,goal:'selected read-only',settings:selectedSettings}
    assert.equal((await tool('control_task_submit_selected',selectedArgs)).rpcError,-32602)
    await writeFile(join(root,'owner-selected-seed'),'explicit selected opt-in')
    const selectedInventory=(await tool('project_inventory')).value
    assert.equal(selectedInventory.ordinary_task_selected_scope_allowed,true)
    assert.equal(selectedInventory.ordinary_route_catalog.selection_available,true)
    assert.equal(selectedInventory.ordinary_route_catalog.routes.length,1)
    assert.equal(selectedInventory.ordinary_route_catalog_v2.routes.length,2)
    assert.equal(selectedInventory.ordinary_route_catalog_v2.routes[1].model,'fixture/other-model')
    const mismatchedModel=(await tool('control_task_submit_selected',{...selectedArgs,settings:{...selectedSettings,model:'fixture/other-model'}})).value
    assert.equal(mismatchedModel.error,'task_settings_not_available')
    assert.equal((await tool('control_task_submit_selected',{...selectedArgs,settings:{...selectedSettings,model:'fixture/model@fastest'}})).rpcError,-32602)
    assert((await rpc('tools/list')).result.tools.some(row=>row.name==='control_task_submit_selected'))
    assert.equal((await tool('control_task_submit_selected',{...selectedArgs,settings:{...selectedSettings,model:'paid'}})).rpcError,-32602)
    const staleSelected=(await tool('control_task_submit_selected',{...selectedArgs,settings:{...selectedSettings,revision:selectedLost}})).value
    assert.equal(staleSelected.error,'task_settings_not_available')
    const selectedSchema=(await rpc('tools/list')).result.tools.find(row=>row.name==='control_task_submit_selected').inputSchema.properties.settings
    assert.deepEqual(selectedSchema.properties.permission_mode.enum,['read_only'])
    assert(!selectedSchema.required.includes('permission_mode'))
    for(const permission_mode of ['ask','requests','full','read-only',null,false]) {
      assert.equal((await tool('control_task_submit_selected',{...selectedArgs,
        settings:{...selectedSettings,permission_mode}})).rpcError,-32602)
    }
    const explicitReadOnly={...selectedArgs,settings:{...selectedSettings,permission_mode:'read_only'}}
    const selected=(await tool('control_task_submit_selected',explicitReadOnly)).value
    assert.equal(selected.effective_settings.permission_mode,'read_only')
    assert.equal(selected.state,'pending')
    assert.equal(selected.effective_settings.model,selectedSettings.model)
    assert.equal(selected.effective_settings.route_id,selectedSettings.route_id)
    assert.match(selected.settings_digest,/^[0-9a-f]{64}$/)
    const selectedStatus=(await tool('control_task_status',{project_id:ordinaryId,operation_id:selectedOperation})).value
    assert.deepEqual(selectedStatus,{...selected,state:'admitted',execution_state:'queued',
      chat_id:'local-assistant-chat-eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee',
      task_id:'local-assistant-task-selected-eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee'})
    await writeFile(join(root,'selected-legacy-shape'),'legacy downgrade fixture')
    assert.equal((await tool('control_task_status',{project_id:ordinaryId,operation_id:selectedOperation})).isError,true)
    await rm(join(root,'selected-legacy-shape'))
    const selectedUnknown=(await tool('control_task_submit_selected',{...selectedArgs,operation_id:selectedLost})).value
    assert.equal(selectedUnknown.outcome,'unconfirmed')
    assert.equal(selectedUnknown.next,'control_task_status')
    await rm(join(root,'owner-selected-seed'))
    assert.equal((await tool('control_task_submit_selected',explicitReadOnly)).value.error,'task_settings_not_available')
    assert(!(await rpc('tools/list')).result.tools.some(row=>row.name==='control_task_submit_selected'))
    assert.equal((await tool('control_task_status',{project_id:ordinaryId,operation_id:selectedLost})).value.state,'pending')
    const finalSelectedCalls=(await readFile(join(root,'calls.jsonl'),'utf8')).split('\n').filter(Boolean).map(line=>JSON.parse(line))
    assert.equal(finalSelectedCalls.filter(argv=>argv[1]==='task-submit-selected'&&argv[3]===selectedOperation).length,1)
    assert.equal(finalSelectedCalls.filter(argv=>argv[1]==='task-submit-selected'&&argv[3]===selectedLost).length,1)
    assert(!JSON.stringify(finalSelectedCalls).includes('qwen/qwen4-35b'))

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
    const snapArgs={operation_id:snapshotOp,navigation_operation_id:snapshotNav,view_generation:viewGeneration}
    assert.equal((await tool('ui_snapshot_request',snapArgs)).isError,true)
    assert.equal((await tool('ui_snapshot_receipt',{operation_id:snapshotOp})).isError,true)
    assert.equal((await tool('ui_snapshot_request',{...snapArgs,coordinates:[0,0]})).rpcError,-32602)
    assert.equal((await tool('ui_view_request',{operation_id:snapshotNav,view:'settings'})).value.state,'pending')
    assert.equal((await tool('ui_view_receipt',{operation_id:snapshotNav})).value.view_generation,viewGeneration)
    assert.equal((await tool('ui_snapshot_request',{...snapArgs,view_generation:proposal})).isError,true)
    assert.equal((await tool('ui_snapshot_request',snapArgs)).value.state,'pending')
    assert.equal((await tool('ui_snapshot_request',snapArgs)).value.error,'snapshot_use_existing_receipt')
    assert.equal((await tool('ui_snapshot_receipt',{operation_id:snapshotOp})).isError,true)
    assert.equal((await tool('ui_snapshot_request',{operation_id:windowSnapshotOp,region:'desktop'})).rpcError,-32602)
    assert.equal((await tool('ui_snapshot_request',{operation_id:windowSnapshotOp,region:'app_window',navigation_operation_id:snapshotNav,view_generation:viewGeneration})).rpcError,-32602)
    assert.equal((await tool('ui_snapshot_request',{operation_id:windowSnapshotOp})).rpcError,-32602)
    assert.equal((await tool('ui_snapshot_receipt',{operation_id:windowSnapshotOp})).value.error,'snapshot_binding_not_available')
    assert.equal((await tool('ui_snapshot_request',{operation_id:deniedWindowOp,region:'app_window'})).isError,true)
    await writeFile(join(root,'owner-window-snapshot'),'approved')
    const winPending=(await tool('ui_snapshot_request',{operation_id:windowSnapshotOp,region:'app_window'})).value
    assert.equal(winPending.region,'app_window')
    assert.equal(winPending.state,'pending')
    assert.equal(winPending.navigation_operation_id,null)
    assert.equal((await tool('ui_snapshot_request',{operation_id:windowSnapshotOp,region:'app_window'})).value.error,'snapshot_use_existing_receipt')
    const winReceipt=await rpc('tools/call',{name:'ui_snapshot_receipt',arguments:{operation_id:windowSnapshotOp}})
    assert.equal(winReceipt.result.isError,false)
    assert.equal(winReceipt.result.content[1].type,'image')
    assert.equal(winReceipt.result.content[1].mimeType,'image/png')
    assert.equal(winReceipt.result.content[1].data,makeValidRgbPngBase64)
    await tool('ui_snapshot_request',{operation_id:diagnosticWindowOp,region:'app_window'})
    const blockedReceipt=(await tool('ui_snapshot_receipt',{operation_id:diagnosticWindowOp})).value
    assert.equal(blockedReceipt.state,'blocked')
    assert.equal(blockedReceipt.diagnostic_reason,'renderer_attestation_rejected')
    const snapshotCalls=(await readFile(join(root,'calls.jsonl'),'utf8')).split('\n').filter(Boolean).map(line=>JSON.parse(line)).filter(argv=>argv[1].startsWith('ui-snapshot-'))
    assert.deepEqual(snapshotCalls,[
      ['bridge','ui-snapshot-request',id,snapshotOp,snapshotNav,viewGeneration],
      ['bridge','ui-snapshot-receipt',id,snapshotOp],
      ['bridge','ui-snapshot-request',id,deniedWindowOp,'app-window'],
      ['bridge','ui-snapshot-request',id,windowSnapshotOp,'app-window'],
      ['bridge','ui-snapshot-receipt',id,windowSnapshotOp,'app-window'],
      ['bridge','ui-snapshot-request',id,diagnosticWindowOp,'app-window'],
      ['bridge','ui-snapshot-receipt',id,diagnosticWindowOp,'app-window']
    ])
    const chatArgs={operation_id:proposal,project_id:ordinaryId,chat_id:viewChatId}
    assert.equal((await tool('chat_lifecycle_request',{...chatArgs,action:'purge'})).rpcError,-32602)
    assert.equal((await tool('chat_lifecycle_request',{...chatArgs,chat_id:'foreign',action:'archive'})).rpcError,-32602)
    const rawChatArgs={...chatArgs,chat_id:'eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee'}
    assert.equal((await tool('chat_lifecycle_request',{...rawChatArgs,action:'archive'})).value.outcome,'unconfirmed')
    assert.equal((await tool('chat_lifecycle_request',{...rawChatArgs,action:'delete'})).rpcError,-32602)
    assert.equal((await tool('chat_lifecycle_request',{...chatArgs,action:'archive'})).value.outcome,'unconfirmed')
    await writeFile(join(root,'owner-chat-management'),'explicit fixture opt-in')
    const archivePending=(await tool('chat_lifecycle_request',{...chatArgs,action:'archive'})).value
    assert.equal(archivePending.state,'pending')
    assert.equal(archivePending.archived,null)
    const archiveApplied=(await tool('chat_lifecycle_receipt',chatArgs)).value
    assert.equal(archiveApplied.state,'applied')
    assert.equal(archiveApplied.archived,true)
    assert.equal(archiveApplied.chat_text,undefined)
    const lostArgs={...chatArgs,operation_id:lostProposal}
    assert.equal((await tool('chat_lifecycle_request',{...lostArgs,action:'unarchive'})).value.next,'chat_lifecycle_receipt')
    assert.equal((await tool('chat_lifecycle_receipt',lostArgs)).value.archived,false)
    const deletionArgs={...chatArgs,operation_id:'dddddddd-dddd-4ddd-8ddd-dddddddddddd'}
    assert.equal((await tool('project_inventory')).value.chat_deletion_scope_allowed,false)
    assert.equal((await tool('chat_lifecycle_request',{...deletionArgs,operation_id:'ffffffff-ffff-4fff-8fff-ffffffffffff',action:'delete'})).value.outcome,'unconfirmed')
    await writeFile(join(root,'owner-chat-deletion'),'separate explicit fixture opt-in')
    assert.equal((await tool('project_inventory')).value.chat_deletion_scope_allowed,true)
    const deletionPending=(await tool('chat_lifecycle_request',{...deletionArgs,action:'delete'})).value
    assert.equal(deletionPending.deleted,null)
    assert.equal(deletionPending.archived,null)
    const deletionApplied=(await tool('chat_lifecycle_receipt',deletionArgs)).value
    assert.equal(deletionApplied.state,'applied')
    assert.equal(deletionApplied.archived,null)
    assert.equal(deletionApplied.deleted,true)
    assert.equal((await tool('chat_lifecycle_request',{...deletionArgs,action:'archive'})).isError,true)
    const followupArgs={project_id:ordinaryId,chat_id:viewChatId,operation_id:proposal}
    assert.equal((await tool('control_task_enqueue',{...followupArgs,goal:'followup'})).rpcError,-32602)
    assert.equal((await tool('project_inventory')).value.ordinary_followup_scope_allowed,false)
    await writeFile(join(root,'owner-followup'),'supported signed backend')
    assert.equal((await tool('project_inventory')).value.ordinary_followup_scope_allowed,true)
    assert((await rpc('tools/list')).result.tools.some(row=>row.name==='control_task_enqueue'))
    assert.equal((await tool('control_task_enqueue',{...followupArgs,goal:'followup',model:'other'})).rpcError,-32602)
    assert.equal((await tool('control_task_enqueue',{...followupArgs,chat_id:'foreign',goal:'followup'})).rpcError,-32602)
    const enqueued=(await tool('control_task_enqueue',{...followupArgs,goal:'followup'})).value
    assert.equal(enqueued.state,'queued')
    assert.equal(enqueued.goal,undefined)
    assert.equal(enqueued.effective_settings.route_policy,'verified_free_only')
    const completed=(await tool('control_task_queue_status',followupArgs)).value
    assert.equal(completed.state,'admitted')
    assert.equal(completed.execution_state,'completed')
    assert.equal(completed.chat_text,undefined)
    const lostFollowup={...followupArgs,operation_id:lostProposal}
    assert.equal((await tool('control_task_enqueue',{...lostFollowup,goal:'lost followup'})).value.next,'control_task_queue_status')
    assert.equal((await tool('control_task_queue_status',lostFollowup)).value.execution_state,'completed')
    const proofDenied={...followupArgs,operation_id:followupProofDenied}
    const proofResult=(await tool('control_task_enqueue',{...proofDenied,goal:'verified proof fixture'})).value
    assert.equal(proofResult.error,'verified_free_refresh_not_authorized')
    assert.equal(proofResult.outcome,'request_rejected')
    assert.equal(proofResult.operation_state,'unconfirmed')
    const noReceipt=(await tool('control_task_queue_status',proofDenied)).value
    assert.equal(noReceipt.error,'task_request_not_available')
    assert.equal(noReceipt.outcome,'not_available')
    const stale={...followupArgs,operation_id:followupStale}
    const staleResult=(await tool('control_task_enqueue',{...stale,goal:'stale proof fixture'})).value
    assert.equal(staleResult.error,'verified_free_task_authority_stale')
    assert.equal(staleResult.outcome,'request_rejected')
    const storage={...followupArgs,operation_id:followupStorageUnknown}
    const storageResult=(await tool('control_task_enqueue',{...storage,goal:'commit ambiguity fixture'})).value
    assert.equal(storageResult.error,'storage_failed')
    assert.equal(storageResult.outcome,'unconfirmed')
    assert.equal((await tool('control_task_queue_status',storage)).value.execution_state,'completed')
    const privateDiagnostic={...followupArgs,operation_id:followupPrivateDiagnostic}
    const privateResult=(await tool('control_task_enqueue',{...privateDiagnostic,goal:'private diagnostic fixture'})).value
    assert.equal(privateResult.outcome,'unconfirmed')
    assert.equal(privateResult.error,'local_bridge_rejected_or_result_unavailable')
    assert(!JSON.stringify(privateResult).includes('PRIVATE_PROVIDER_DIAGNOSTIC'))
    const followupCalls=(await readFile(join(root,'calls.jsonl'),'utf8')).split('\n').filter(Boolean).map(line=>JSON.parse(line)).filter(argv=>argv[1]==='task-enqueue'||argv[1]==='task-queue-status')
    assert.deepEqual(followupCalls.filter(argv=>argv[3]===lostProposal),[
      ['bridge','task-enqueue',id,lostProposal,'--project',ordinaryId,'--chat',viewChatId],
      ['bridge','task-queue-status',id,lostProposal,'--project',ordinaryId,'--chat',viewChatId]
    ])
    assert(!(await rpc('tools/list')).result.tools.some(row=>row.name==='control_task_enqueue_selected'))
    await writeFile(join(root,'owner-selected-seed'),'explicit selected opt-in')
    const selectedInventoryFollowup=(await tool('project_inventory')).value
    assert.equal(selectedInventoryFollowup.ordinary_selected_followup_scope_allowed,true)
    const selectedFollowup={project_id:ordinaryId,chat_id:viewChatId,operation_id:'87654321-4321-4321-8321-876543218765',expected_model:'fixture/other-model'}
    assert.equal((await tool('control_task_enqueue_selected',{...selectedFollowup,expected_model:'fixture/model@fastest',goal:'continue'})).rpcError,-32602)
    assert.equal((await tool('control_task_enqueue_selected',{...selectedFollowup,goal:'continue'})).value.effective_settings.model,'fixture/other-model')
    assert.equal((await tool('control_task_queue_status_selected',selectedFollowup)).value.execution_state,'completed')
    assert.equal((await tool('control_task_queue_status_selected',{...selectedFollowup,expected_model:'qwen/qwen4-35b'})).isError,true)
    assert.equal((await tool('control_task_queue_status',{project_id:ordinaryId,chat_id:viewChatId,operation_id:selectedFollowup.operation_id})).isError,true)
    await rm(join(root,'owner-selected-seed'))
    await writeFile(join(root,'followup-route-down'),'route no longer available')
    const down=(await tool('project_inventory')).value
    assert.equal(down.ordinary_followup_scope_allowed,false)
    assert.equal(down.ordinary_followup_status_scope_allowed,true)
    const downTools=(await rpc('tools/list')).result.tools
    assert(!downTools.some(row=>row.name==='control_task_enqueue'))
    assert(downTools.some(row=>row.name==='control_task_queue_status'))
    assert.equal((await tool('control_task_enqueue',{...followupArgs,goal:'followup'})).rpcError,-32602)
    assert.equal((await tool('control_task_queue_status',lostFollowup)).value.execution_state,'completed')
    await rm(join(root,'owner-followup'))
    assert.equal((await tool('project_inventory')).value.ordinary_followup_scope_allowed,false)
    assert(!(await rpc('tools/list')).result.tools.some(row=>row.name==='control_task_enqueue'||row.name==='control_task_queue_status'))
    const schedules=await tool('schedule_inventory',{project_id:'other-project'})
    assert.equal(schedules.value.schedules[0].path,undefined)
    assert.equal(schedules.value.schedules[0].expected_revision,revision)
    assert.equal((await tool('schedule_set_enabled',{project_id:'other-project',operation_id:proposal,schedule_id:'schedule-1',expected_revision:'bad',enabled:false})).rpcError,-32602)
    const disabled=await tool('schedule_set_enabled',{project_id:'other-project',operation_id:proposal,schedule_id:'schedule-1',expected_revision:revision,enabled:false})
    assert.equal(disabled.value.schedule.enabled,false)
    assert.equal(disabled.value.affects_future_firings_only,true)
  })
})

test('active grant ID survives a new adapter process and capabilities are renegotiated', {timeout:30_000},async()=>{
  await withBridgeFixture(async({root,rpc,tool,notifyInitialized,restart})=>{
    await writeFile(join(root,'owner-grant-active'),'owner-approved fixture')
    await writeFile(join(root,'owner-proposals'),'owner-approved fixture')
    await rpc('initialize',{protocolVersion:'2025-03-26'})
    notifyInitialized()
    const pairing=(await tool('request_pairing')).value
    assert.equal(pairing.state,'active')
    assert.equal(pairing.connection_id,id)
    const requestsBeforeRestart=(await readFile(join(root,'calls.jsonl'),'utf8')).split('\n').filter(line=>line.includes('"request"')).length
    assert.equal(requestsBeforeRestart,1)

    assert.equal(await restart(),0)
    await rpc('initialize',{protocolVersion:'2025-03-26'})
    notifyInitialized()
    const status=await tool('project_status')
    assert.equal(status.isError,false)
    assert.deepEqual(status.value.capabilities,caps)
    await writeFile(join(root,'owner-inventory'),'owner-approved fixture')
    const inventory=await tool('hive_inventory')
    assert.equal(inventory.isError,false)
    assert.equal(inventory.value.projects[0].project_id,'safe-project')
    const calls=(await readFile(join(root,'calls.jsonl'),'utf8')).split('\n').filter(Boolean).map(JSON.parse)
    assert.equal(calls.filter(argv=>argv[0]==='bridge'&&argv[1]==='request').length,1)
    assert.deepEqual(calls.filter(argv=>argv[1]==='status'||argv[1]==='inventory').map(argv=>argv[2]),[id,id])
  })
})

test('persisting a pending pairing ID never grants access or creates another request', {timeout:30_000},async()=>{
  await withBridgeFixture(async({root,rpc,tool,notifyInitialized,restart})=>{
    await rpc('initialize',{protocolVersion:'2025-03-26'})
    notifyInitialized()
    assert.equal((await tool('request_pairing')).value.state,'pairing')
    assert.equal(await restart(),0)
    await rpc('initialize',{protocolVersion:'2025-03-26'})
    notifyInitialized()
    await writeFile(join(root,'grant-failure'),'grant_not_active')
    assert.deepEqual(await tool('project_status'),{isError:true,value:{error:'grant_not_active',outcome:'request_rejected'}})
    assert.equal((await readFile(join(root,'calls.jsonl'),'utf8')).split('\n').filter(line=>line.includes('"request"')).length,1)
  })
})

test('invalid stored IDs and a different profile key fail closed without automatic pairing', {timeout:30_000},async()=>{
  await withBridgeFixture(async({root,rpc,tool,notifyInitialized,restart})=>{
    await writeFile(join(root,'owner-grant-active'),'owner-approved fixture')
    await rpc('initialize',{protocolVersion:'2025-03-26'})
    notifyInitialized()
    assert.equal((await tool('request_pairing')).value.state,'active')
    const grantIdPath=join(root,'eva.grant-id')
    await writeFile(grantIdPath,'not-a-grant-id')
    assert.equal(await restart(),0)
    await rpc('initialize',{protocolVersion:'2025-03-26'})
    notifyInitialized()
    assert.equal((await tool('project_status')).value.error,'request_pairing_first')
    assert.equal((await readFile(join(root,'calls.jsonl'),'utf8')).split('\n').filter(line=>line.includes('"request"')).length,1)

    await writeFile(grantIdPath,id)
    assert.equal(await restart('87654321-4321-4321-8321-cba987654321'),0)
    await rpc('initialize',{protocolVersion:'2025-03-26'})
    notifyInitialized()
    const otherKey=await tool('project_status')
    assert.equal(otherKey.isError,true)
    assert.equal(otherKey.value.error,'local_bridge_rejected_or_unavailable')
    assert.equal((await readFile(join(root,'calls.jsonl'),'utf8')).split('\n').filter(line=>line.includes('"request"')).length,1)
  })
})

test('expired or revoked grants return exact bounded status and grant-store failures stay explicit', {timeout:30_000},async()=>{
  await withBridgeFixture(async({root,rpc,tool,notifyInitialized,restart})=>{
    await writeFile(join(root,'owner-grant-active'),'owner-approved fixture')
    await writeFile(join(root,'owner-inventory'),'owner-approved fixture')
    await rpc('initialize',{protocolVersion:'2025-03-26'})
    notifyInitialized()
    assert.equal((await tool('request_pairing')).value.state,'active')
    assert.equal(await restart(),0)
    await rpc('initialize',{protocolVersion:'2025-03-26'})
    notifyInitialized()
    await writeFile(join(root,'grant-failure'),'grant_not_active')
    assert.deepEqual(await tool('hive_inventory'),{isError:true,value:{error:'grant_not_active',outcome:'request_rejected'}})
    await writeFile(join(root,'grant-failure'),'connection_not_available')
    assert.deepEqual(await tool('project_status'),{isError:true,value:{error:'connection_not_available',outcome:'request_rejected'}})
    await writeFile(join(root,'grant-failure'),'PRIVATE_DIAGNOSTIC')
    const privateMarker=await tool('hive_inventory')
    assert.equal(privateMarker.value.error,'local_bridge_rejected_or_unavailable')
    assert.equal(JSON.stringify(privateMarker).includes('PRIVATE_DIAGNOSTIC'),false)
  })

  await withBridgeFixture(async({root,rpc,tool,notifyInitialized})=>{
    await writeFile(join(root,'owner-grant-active'),'owner-approved fixture')
    await writeFile(join(root,'eva.store-failure'),'write')
    await rpc('initialize',{protocolVersion:'2025-03-26'})
    notifyInitialized()
    assert.deepEqual(await tool('request_pairing'),{isError:true,value:{error:'grant_store_unavailable',outcome:'unconfirmed'}})
    assert.equal((await readFile(join(root,'calls.jsonl'),'utf8')).includes('"request"'),true)
    assert.equal((await readFile(join(root,'eva.grant-id'),'utf8').catch(()=>'')),'')
  })

  await withBridgeFixture(async({root,rpc,tool,notifyInitialized,restart,stop})=>{
    await writeFile(join(root,'owner-grant-active'),'owner-approved fixture')
    await rpc('initialize',{protocolVersion:'2025-03-26'})
    notifyInitialized()
    assert.equal((await tool('request_pairing')).value.state,'active')
    assert.equal(await restart(),0)
    assert.equal((await rpc('initialize',{protocolVersion:'2025-03-26'})).result.protocolVersion,'2025-03-26')
    notifyInitialized()
    await writeFile(join(root,'eva.store-failure'),'read')
    assert.equal(await stop(),0)
    assert.equal(await restart(),0)
    assert.equal(await stop(),2)
    return 2
  })
})

test('ordinary chat readback is gated by negotiated Core capability and owner scope and accepts exact requests', {timeout:60_000},async()=>{
  await withBridgeFixture(async({root,rpc,tool,notifyInitialized})=>{
    await rpc('initialize',{protocolVersion:'2025-03-26'});notifyInitialized()
    await tool('request_pairing')
    await writeFile(join(root,'owner-full'),'yes')
    await writeFile(join(root,'owner-readback-unsupported'),'yes')
    const unsupported=(await tool('project_inventory')).value
    assert.equal(unsupported.ordinary_chat_readback_supported,false)
    assert.equal((await rpc('tools/list')).result.tools.some(item=>item.name==='ordinary_chat_inventory'),false)
    await unlink(join(root,'owner-readback-unsupported'))
    const noOwnerScope=(await tool('project_inventory')).value
    assert.equal(noOwnerScope.ordinary_chat_readback_supported,true)
    assert.equal(noOwnerScope.ordinary_chat_readback_scope_allowed,false)
    assert.equal((await rpc('tools/list')).result.tools.some(item=>item.name==='ordinary_chat_snapshot'),false)
    await writeFile(join(root,'owner-readback'),'yes')
    const granted=(await tool('project_inventory')).value
    assert.equal(granted.ordinary_chat_readback_scope_allowed,true)
    assert.deepEqual((await rpc('tools/list')).result.tools.map(item=>item.name).filter(name=>name.startsWith('ordinary_chat_')),
      ['ordinary_chat_inventory','ordinary_chat_snapshot'])
    const inventory=(await tool('ordinary_chat_inventory',{project_id:ordinaryId})).value
    assert.deepEqual(inventory.chats,[{chat_id:readbackChat,created_at_ms:1,updated_at_ms:2}])
    assert.equal(JSON.stringify(inventory).includes('PRIVATE_CHAT_FIXTURE'),false)
    const snapshot=(await tool('ordinary_chat_snapshot',{project_id:ordinaryId,chat_id:readbackChat,task_id:readbackTask})).value
    assert.equal(snapshot.task_state,'unknown')
    await writeFile(join(root,'readback-state.txt'),'partial')
    assert.equal((await tool('ordinary_chat_snapshot',{project_id:ordinaryId,chat_id:readbackChat,task_id:readbackTask})).value.task_state,'partial')
    await writeFile(join(root,'readback-state.txt'),'budget_exhausted')
    assert.equal((await tool('ordinary_chat_snapshot',{project_id:ordinaryId,chat_id:readbackChat,task_id:readbackTask})).value.task_state,'budget_exhausted')
    assert.equal((await tool('ordinary_chat_snapshot',{project_id:`shell-project-${'c'.repeat(64)}`,chat_id:readbackChat,task_id:readbackTask})).isError,true)
    assert.equal((await tool('ordinary_chat_snapshot',{project_id:ordinaryId,chat_id:'cccccccc-cccc-4ccc-8ccc-cccccccccccc',task_id:readbackTask})).isError,true)
    await writeFile(join(root,'owner-readback-malformed'),'yes')
    assert.equal((await tool('ordinary_chat_inventory',{project_id:ordinaryId})).isError,true)
  })
})

test('Hive specialist MCP scope and exact signed receipts', {timeout:60_000},async()=>{
  // Use a separate fixture so the shared signed-call admission delay stays
  // enabled without consuming the unrelated legacy contract test's budget.
  await withBridgeFixture(async({root,rpc,tool,notifyInitialized})=>{
    await rpc('initialize',{protocolVersion:'2025-03-26'})
    notifyInitialized()
    const pairing=await tool('request_pairing')
    assert.equal(pairing.isError,false)
    assert.equal(pairing.value.connection_id,id)
    await writeFile(join(root,'owner-full'),'explicit full scope')
    assert.deepEqual((await tool('project_status',{project_id:'other-project'})).value.capabilities,caps)
    assert.equal((await tool('project_specialists',{project_id:'other-project',operation_id:proposal,action:'list',request:{project_id:'other-project',operation:'list',limit:32}})).rpcError,-32602)
    assert.equal((await tool('project_specialists',{project_id:'other-project',operation_id:proposal,action:'delete',request:{project_id:'other-project',operation:'list'}})).rpcError,-32602)
    assert.equal((await rpc('tools/list')).result.tools.some(row=>row.name==='project_specialists'),false)
    await writeFile(join(root,'owner-specialists'),'separate explicit specialist grant')
    const specialistStatus=(await tool('project_status',{project_id:'other-project'})).value
    assert(specialistStatus.capabilities.includes('project_specialists'))
    assert((await rpc('tools/list')).result.tools.some(row=>row.name==='project_specialists'))
    const specialists=await tool('project_specialists',{project_id:'other-project',operation_id:proposal,action:'list',request:{project_id:'other-project',operation:'list',limit:32,include_route_catalog:true}})
    assert.equal(specialists.isError,false)
    assert.equal(specialists.value.accepted,true)
    assert.equal(specialists.value.project_id,'other-project')
    assert.equal(JSON.stringify(specialists.value).includes('PRIVATE_SECRET_FIXTURE'),false)
    assert.deepEqual(specialists.value.result.page.configured_routes,[{backend:'model_gateway',route_ref:'hive',
      provider:'openai_compatible',provider_profile:'rout',model:'qwen/qwen4-35b',reasoning_effort:null,selectable:true,reason_code:null}])
    assert.equal(specialists.value.result.page.inherited_runtime_unavailable_reason,null)
    const specialistTool=(await rpc('tools/list')).result.tools.find(row=>row.name==='project_specialists')
    assert.equal(specialistTool.inputSchema.properties.request.oneOf.length,4)
    for(const shape of specialistTool.inputSchema.properties.request.oneOf)assert.equal(shape.additionalProperties,false)
    const mutation={project_id:'other-project',operation_id:proposal,expected_binding_digest:'a'.repeat(64),requested_at_ms:100}
    const draft={display_name:'Reviewer',role_slug:'reviewer',priority:1,state:'active',instruction:'Inspect the project.',model_policy:{kind:'inherit'}}
    const create={...mutation,operation:'save',draft}
    const callSpecialist=(action,request)=>tool('project_specialists',{project_id:'other-project',operation_id:request.operation_id??proposal,action,request})
    assert.equal((await callSpecialist('create',{...create,unexpected:true})).rpcError,-32602)
    assert.equal((await callSpecialist('create',{...create,draft:{...draft,model_policy:{kind:'inherit',unknown:true}}})).rpcError,-32602)
    assert.equal((await callSpecialist('create',{...create,draft:{...draft,state:'paused'}})).rpcError,-32602)
    assert.equal((await tool('project_specialists',{project_id:'other-project',operation_id:proposal,action:'create',request:{...create,operation_id:lostProposal}})).rpcError,-32602)
    assert.equal((await callSpecialist('list',{project_id:'other-project',operation:'list',limit:33})).rpcError,-32602)
    const created=await callSpecialist('create',create)
    assert.equal(created.isError,false)
    const receipt=created.value.result.receipt
    assert.equal(receipt.specialist_id,'specialist-'+proposal)
    assert.equal(receipt.profile_id,'specialist-profile-'+proposal)
    await writeFile(join(root,'owner-specialists'),'wrong-receipt-id')
    assert.equal((await callSpecialist('create',create)).isError,true)
    await writeFile(join(root,'owner-specialists'),'separate explicit specialist grant')
    const expected={binding_revision:receipt.binding_revision,agent:receipt.agent,profile:receipt.profile}
    const revise={...mutation,operation_id:'aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee',operation:'save',specialist_id:receipt.specialist_id,expected,draft:{...draft,priority:2}}
    const revised=await callSpecialist('revise',revise)
    assert.equal(revised.isError,false)
    const revisedReceipt=revised.value.result.receipt
    const stateRequest={...mutation,operation_id:'aaaaaaaa-bbbb-4ccc-8ddd-ffffffffffff',operation:'set_state',specialist_id:receipt.specialist_id,
      expected:{binding_revision:revisedReceipt.binding_revision,agent:revisedReceipt.agent,profile:revisedReceipt.profile},state:'paused'}
    assert.equal((await callSpecialist('retire',stateRequest)).rpcError,-32602)
    const pausedSpecialist=await callSpecialist('pause',stateRequest)
    assert.equal(pausedSpecialist.value.result.receipt.state,'paused')
    const pausedReceipt=pausedSpecialist.value.result.receipt
    assert.equal((await callSpecialist('retire',{...stateRequest,operation_id:'aaaaaaaa-bbbb-4ccc-8ddd-111111111111',
      expected:{binding_revision:pausedReceipt.binding_revision,agent:pausedReceipt.agent,profile:pausedReceipt.profile},state:'archived'})).value.result.receipt.state,'archived')
    await writeFile(join(root,'owner-specialists'),'forged-scope')
    assert.equal((await tool('project_status',{project_id:'other-project'})).isError,true)
    assert.equal((await rpc('tools/list')).result.tools.some(row=>row.name==='project_specialists'),false)
    await writeFile(join(root,'owner-specialists'),'separate explicit specialist grant')
    assert.equal((await tool('project_status',{project_id:'other-project'})).isError,false)

    const defaultPage=await tool('project_specialists',{project_id:'other-project',operation_id:proposal,action:'list',request:{project_id:'other-project',operation:'list',limit:32}})
    assert.equal(defaultPage.isError,false)
    assert.equal(Object.hasOwn(defaultPage.value.result.page,'configured_routes'),false)
    await writeFile(join(root,'owner-specialists'),'legacy-owner-page')
    const legacy=await tool('project_specialists',{project_id:'other-project',operation_id:proposal,action:'list',request:{project_id:'other-project',operation:'list',limit:32}})
    assert.equal(legacy.isError,false)
    assert.equal(Object.hasOwn(legacy.value.result.page,'configured_routes'),false)

    for(const mode of ['bad-route-catalog','bad-reason-selectable','private-route-catalog','wrong-kind','wrong-project']) {
      await writeFile(join(root,'owner-specialists'),mode)
      const rejected=await tool('project_specialists',{project_id:'other-project',operation_id:proposal,action:'list',request:{project_id:'other-project',operation:'list',limit:32,include_route_catalog:true}})
      assert.equal(rejected.isError,true)
      assert.equal(JSON.stringify(rejected.value).includes('PRIVATE_SECRET_FIXTURE'),false)
    }

    await writeFile(join(root,'owner-specialists'),'specialist-route-rejected')
    const routeRejected=await callSpecialist('create',create)
    assert.equal(routeRejected.isError,true)
    assert.deepEqual(routeRejected.value,{request_id:'fixture',accepted:false,project_id:'other-project',operation_id:proposal,
      error_code:'specialist_model_or_effort_not_configured',outcome:'rejected'})
    await writeFile(join(root,'owner-specialists'),'specialist-storage-unknown')
    const storageUnknown=await callSpecialist('create',create)
    assert.equal(storageUnknown.isError,true)
    assert.equal(storageUnknown.value.outcome,'unknown')
    assert.equal(storageUnknown.value.error_code,'specialist_storage_unavailable')
    assert.equal(storageUnknown.value.project_id,'other-project')
    assert.equal(storageUnknown.value.operation_id,proposal)
    await writeFile(join(root,'owner-specialists'),'specialist-unknown-reason')
    assert.equal((await callSpecialist('create',create)).isError,true)
    await writeFile(join(root,'owner-specialists'),'specialist-rejection-wrong-operation')
    assert.equal((await callSpecialist('create',create)).isError,true)
    await writeFile(join(root,'owner-specialists'),'separate explicit specialist grant')
    assert.equal((await tool('project_specialists',{project_id:'safe-project',operation_id:proposal,action:'list',request:{project_id:'other-project',operation:'list',limit:32}})).rpcError,-32602)
  })
})

test('snapshot PNG projection accepts one bounded exact RGB image, rejecting disguised chunks and trailing compressed bytes',()=>{
  const chunk=(type,data)=>{
    const code=Buffer.from(type,'latin1'), length=Buffer.alloc(4), checksum=Buffer.alloc(4)
    length.writeUInt32BE(data.length)
    let crc=0xffffffff
    for(const byte of Buffer.concat([code,data])){
      crc^=byte
      for(let bit=0;bit<8;bit++)crc=(crc>>>1)^((crc&1)?0xedb88320:0)
    }
    checksum.writeUInt32BE((crc^0xffffffff)>>>0)
    return Buffer.concat([length,code,data,checksum])
  }
  const header=Buffer.alloc(13)
  header.writeUInt32BE(1,0);header.writeUInt32BE(1,4);header[8]=8;header[9]=2
  const pixels=deflateSync(Buffer.from([0,24,42,60]))
  const png=(type='IDAT',compressed=pixels)=>Buffer.concat([
    Buffer.from([137,80,78,71,13,10,26,10]),chunk('IHDR',header),chunk(type,compressed),chunk('IEND',Buffer.alloc(0))
  ])
  const bytes=png()
  assert.equal(validSnapshotPng(bytes,1,1),true)
  assert.equal(validSnapshotPng(bytes,2,1),false)
  assert.equal(validSnapshotPng(png('\u00c9DAT'),1,1),false)
  assert.equal(validSnapshotPng(png('IDAT',Buffer.concat([pixels,Buffer.from([1,2,3])])),1,1),false)
  const withPhysAndMeta=(extraType,extraData)=>Buffer.concat([
    Buffer.from([137,80,78,71,13,10,26,10]),chunk('IHDR',header),chunk(extraType,extraData),chunk('IDAT',pixels),chunk('IEND',Buffer.alloc(0))
  ])
  assert.equal(validSnapshotPng(withPhysAndMeta('pHYs',Buffer.from([0,0,0x0b,0x13,0,0,0x0b,0x13,1])),1,1,{maxBytes:512*1024,maxWidth:1280,maxHeight:800}),true)
  assert.equal(validSnapshotPng(withPhysAndMeta('tEXt',Buffer.from('Comment\0secret')),1,1,{maxBytes:512*1024,maxWidth:1280,maxHeight:800}),false)
  assert.equal(validSnapshotPng(withPhysAndMeta('eXIf',Buffer.from([0,0,0,0])),1,1,{maxBytes:512*1024,maxWidth:1280,maxHeight:800}),false)
  assert.equal(validSnapshotPng(withPhysAndMeta('iCCP',Buffer.from('p\0\0x')),1,1,{maxBytes:512*1024,maxWidth:1280,maxHeight:800}),false)
  const receipt={schema_version:1,operation_id:snapshotOp,navigation_operation_id:snapshotNav,
    view_generation:viewGeneration,region:'appearance_theme_cards',state:'captured',mime_type:'image/png',
    width:1,height:1,image_base64:bytes.toString('base64')}
  const projected=projectSnapshotImage(receipt,snapshotOp,snapshotNav,viewGeneration)
  assert.equal(projected.isError,false)
  assert.equal(projected.content[1].type,'image')
  assert.equal(projected.content[1].data,receipt.image_base64)
  assert.equal(projectSnapshotImage({...receipt,secret:'PRIVATE'},snapshotOp,snapshotNav,viewGeneration),null)
  const windowReceipt={schema_version:1,operation_id:windowSnapshotOp,navigation_operation_id:null,
    view_generation:null,region:'app_window',state:'captured',mime_type:'image/png',
    width:1,height:1,image_base64:makeValidRgbPngBase64}
  const projectedWindow=projectSnapshotImage(windowReceipt,windowSnapshotOp,null,null,'app_window')
  assert.equal(projectedWindow.isError,false)
  assert.equal(projectedWindow.content[1].type,'image')
  assert.equal(projectedWindow.content[1].data,makeValidRgbPngBase64)
  assert.equal(projectSnapshotImage({...windowReceipt,region:'appearance_theme_cards'},windowSnapshotOp,null,null,'app_window'),null)
})
