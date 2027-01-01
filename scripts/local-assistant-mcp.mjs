// Локальный MCP-адаптер для подтверждённого владельцем канала Eva.
// Только stdio: никакого сетевого listener, shell, сырых инструментов или ключей в аргументах.
import { projectSnapshotImage } from './local-assistant-snapshot-image.mjs'
import { createLocalAssistantCredentialStore, loadLocalAssistantIdentity } from './local-assistant-credential.mjs'
import { createHash } from 'node:crypto'
import { spawn } from 'node:child_process'
import { isAbsolute, basename, dirname, resolve } from 'node:path'
import { pathToFileURL } from 'node:url'
import { lstatSync } from 'node:fs'
import { once } from 'node:events'
import { setTimeout as sleep } from 'node:timers/promises'

const MAX_LINE = 64 * 1024
const MAX_REPLY = 1024 * 1024
const MAX_GOAL_BYTES = 2000
const TIMEOUT_MS = 35_000
// The Core shares a one-second admission gate across signed local calls.
const SIGNED_CALL_GAP_MS = 1100
const utf8 = new TextDecoder('utf-8', { fatal: true })
const profileIdPattern = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/

export async function runMcpAdapter({ executable, profileId, credentialStore, input = process.stdin,
  output = process.stdout, diagnostics = process.stderr, spawnProcess = spawn, env = process.env } = {}) {
  if (typeof executable !== 'string' || !isAbsolute(executable) || !/^eva(?:\.exe)?$/i.test(basename(executable)) ||
      typeof profileId !== 'string' || !profileIdPattern.test(profileId)) throw new Error('adapter_configuration_invalid')
  try { if (!lstatSync(executable).isFile()) throw new Error('not regular file') }
  catch { throw new Error('eva_cli_unavailable') }
  const effectiveCredentialStore = credentialStore ?? createLocalAssistantCredentialStore(profileId)
  const identity = await loadLocalAssistantIdentity(profileId, effectiveCredentialStore)
  const { privateKey, publicHex, fingerprint } = identity
  const proposalIdPattern = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/
  const grantIdPattern = /^local-assistant-[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/
  const objectValue = value => value !== null && typeof value === 'object' && !Array.isArray(value)
  const storedGrantId = typeof effectiveCredentialStore.readGrantId === 'function' ? await effectiveCredentialStore.readGrantId() : null
  let grantId = typeof storedGrantId === 'string' && grantIdPattern.test(storedGrantId) ? storedGrantId : null
  let followupEnqueueAvailable = false
  let followupStatusAvailable = false
  let selectedFollowupEnqueueAvailable = false
  let selectedFollowupStatusAvailable = false
  let selectedSeedAvailable = false
  let ordinaryProjectCreateAvailable = false
  let ordinaryCreateStatusAvailable = false
  let ordinaryChatReadbackAvailable = false
  let projectSpecialistsAvailable = false
  const appliedSnapshotViews=new Map()
  const snapshotOperations=new Map()
  const rememberBounded=(map,key,value)=>{ if(map.size>=64&&!map.has(key))map.delete(map.keys().next().value);map.set(key,value) }

  // Не пересылаем в дочерний процесс переменные поставщиков или dev-подмену
  // EVOHIME_LAUNCH_CONTEXT. CLI использует обычный контекст Windows-владельца.
  const inheritedNames=new Set(['PATH','SYSTEMROOT','WINDIR','LOCALAPPDATA','APPDATA','USERPROFILE','TEMP','TMP'])
  const childEnv=Object.fromEntries(Object.entries(env).filter(([name])=>inheritedNames.has(name.toUpperCase())))

const followupCoreErrors=new Set(["permission_denied","invalid_request","revision_conflict","proof_rejected","connection_not_available","grant_not_active","invalid_grant_record","status_rate_limited","status_capacity","status_unavailable","project_not_available","operation_conflict","followup_authority_changed","owner_worker_unavailable","verified_free_route_unavailable","verified_free_refresh_not_authorized","verified_free_catalog_refresh_unverified","verified_free_task_authority_stale","verified_free_route_pin_rejected","task_runtime_unavailable","task_receipt_limit","task_queue_unavailable","task_request_not_available","chat_lifecycle_fenced","idempotency_conflict","storage_failed","conversation_accept_failed"])
const ambiguousFollowupErrors=new Set(['storage_failed','conversation_accept_failed'])
const followupMarkerPrefix='core_followup_rejected_'
function coreFollowupCode(marker) {
  if(typeof marker!=='string'||!marker.startsWith(followupMarkerPrefix))return null
  const code=marker.slice(followupMarkerPrefix.length)
  return followupCoreErrors.has(code)?code:null
}
function boundedFollowupMarker(bytes) {
  let line
  try {line=utf8.decode(bytes)}catch{return null}
  // A single exact line only. Any additional text, including diagnostics, is dropped.
  if(line.endsWith('\r\n'))line=line.slice(0,-2)
  else if(line.endsWith('\n'))line=line.slice(0,-1)
  return coreFollowupCode(line)!==null?line:null
}
const ordinaryProjectCreateIdempotencyMarker='core_ordinary_project_create_rejected_idempotency_conflict'
function boundedOrdinaryProjectCreateMarker(bytes) {
  let line
  try {line=utf8.decode(bytes)}catch{return null}
  if(line.endsWith('\r\n'))line=line.slice(0,-2)
  else if(line.endsWith('\n'))line=line.slice(0,-1)
  return line===ordinaryProjectCreateIdempotencyMarker?line:null
}

const autonomyCoreErrors=new Set(['invalid_request','invalid_settings','permission_denied','revision_conflict','proof_rejected',
  'connection_not_available','grant_not_active','invalid_grant_record','status_rate_limited','status_capacity',
  'status_unavailable','storage_failed','hive_state_unavailable','operation_id_conflict','operation_capacity',
  'hive_autonomy_drain_requires_enabled','hive_autonomy_idle_unverified'])
function coreAutonomyCode(marker) {
  if(typeof marker!=='string'||!marker.startsWith('core_autonomy_rejected_'))return null
  const code=marker.slice('core_autonomy_rejected_'.length)
  return autonomyCoreErrors.has(code)?code:null
}
function boundedAutonomyMarker(bytes) {
  let line
  try {line=utf8.decode(bytes)}catch{return null}
  if(line.endsWith('\r\n'))line=line.slice(0,-2)
  else if(line.endsWith('\n'))line=line.slice(0,-1)
  const code=line.startsWith('core_autonomy_rejected_')?coreAutonomyCode(line):autonomyCoreErrors.has(line)?line:null
  return code?`core_autonomy_rejected_${code}`:null
}

const stableGrantErrors = new Set(['connection_not_available','grant_not_active','invalid_grant_record','fresh_key_required','permission_denied'])
function boundedBridgeMarker(bytes) {
  let line
  try { line=utf8.decode(bytes) } catch { return null }
  if(line.endsWith('\r\n'))line=line.slice(0,-2)
  else if(line.endsWith('\n'))line=line.slice(0,-1)
  return stableGrantErrors.has(line) ? line : null
}

function runCli(args, secretInput) {
  return new Promise((resolve,reject) => {
    const child = spawnProcess(executable,args,{ cwd:dirname(executable), env:childEnv, shell:false, windowsHide:true, stdio:['pipe','pipe','pipe'] })
    let stdout = Buffer.alloc(0)
    const captureFollowup=args[0]==='bridge'&&['task-enqueue','task-queue-status'].includes(args[1])
    const captureAutonomy=args[0]==='bridge'&&args[1]==='hive-autonomy'
    const captureOrdinaryProjectCreate=args[0]==='bridge'&&args[1]==='ordinary-project-create'
    const captureBridgeError=args[0]==='bridge'&&['request','status','inventory','project-inventory','ordinary-create-status',
      'task-status','task-queue-status','update-receipt','ui-snapshot-receipt','ui-view-receipt','chat-lifecycle-receipt','schedule-inventory','ordinary-chat-readback'].includes(args[1])
    let boundedStderr=Buffer.alloc(0), stderrExceeded=false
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
    // Drain every stream, but inspect only tiny exact allowlisted Core markers.
    child.stderr.on('data',chunk=>{
      if((!captureFollowup&&!captureAutonomy&&!captureOrdinaryProjectCreate&&!captureBridgeError)||stderrExceeded)return
      if(boundedStderr.length+chunk.length>128){stderrExceeded=true;boundedStderr=Buffer.alloc(0);return}
      boundedStderr=Buffer.concat([boundedStderr,chunk])
    })
    child.on('close',code => {
      if (code !== 0) {
        const marker=Number.isInteger(code)&&!stderrExceeded&&stdout.length===0 ? (
          (captureFollowup&&boundedFollowupMarker(boundedStderr)) ||
          (captureAutonomy&&boundedAutonomyMarker(boundedStderr)) ||
          (captureOrdinaryProjectCreate&&boundedOrdinaryProjectCreateMarker(boundedStderr)) ||
          (captureBridgeError&&boundedBridgeMarker(boundedStderr)) || null
        ) : null
        finish(marker??'local_bridge_rejected_or_unavailable'); return
      }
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
const projectIdSchema = {type:'string',minLength:1,maxLength:128,description:'Exact registered Hive project ID. Required for a full-control grant; omit for a fixed-project grant.'}
const projectArgsSchema = {type:'object',properties:{project_id:projectIdSchema},additionalProperties:false}
const proposalArgsSchema = {type:'object',properties:{proposal_id:proposalIdSchema,project_id:projectIdSchema},required:['proposal_id'],additionalProperties:false}
const submitArgsSchema = {type:'object',properties:{proposal_id:proposalIdSchema,project_id:projectIdSchema,
  goal:{type:'string',minLength:1,maxLength:MAX_GOAL_BYTES,description:'Plain proposal text, at most 2000 UTF-8 bytes. The local owner reviews it; no execution is triggered.'}},required:['proposal_id','goal'],additionalProperties:false}
const lifecycleArgsSchema = {type:'object',properties:{project_id:projectIdSchema,operation_id:proposalIdSchema,
  action:{type:'string',enum:['pause','resume'],description:'Pause or resume the existing Hive project only.'}},required:['project_id','operation_id','action'],additionalProperties:false}
const specialistIdSchema={type:'string',pattern:'^[A-Za-z0-9][A-Za-z0-9_.:-]{0,127}$'}
const specialistRoleSchema={type:'string',pattern:'^[a-z0-9](?:[a-z0-9-]{0,62}[a-z0-9])?$'}
const specialistDigestSchema={type:'string',pattern:'^[0-9a-f]{64}$'}
const specialistRevisionSchema={type:'integer',minimum:1,maximum:Number.MAX_SAFE_INTEGER}
const specialistStateSchema={type:'string',enum:['active','paused','archived']}
const specialistClosed=(properties,required=Object.keys(properties))=>({type:'object',properties,required,additionalProperties:false})
const specialistPinSchema=specialistClosed({revision:specialistRevisionSchema,hash:specialistDigestSchema})
const specialistExpectedSchema=specialistClosed({binding_revision:specialistRevisionSchema,agent:specialistPinSchema,profile:specialistPinSchema})
const specialistInheritSchema=specialistClosed({kind:{type:'string',enum:['inherit']}})
const specialistModelSchema={oneOf:[specialistInheritSchema,specialistClosed({kind:{type:'string',enum:['pinned']},model:{type:'string',minLength:1,maxLength:256}})]}
const specialistEffortSchema={oneOf:[specialistInheritSchema,specialistClosed({kind:{type:'string',enum:['pinned']},effort:{type:'string',minLength:1,maxLength:64}})]}
const specialistRouteSchema=specialistClosed({backend:{type:'string',enum:['model_gateway']},route_ref:{type:'string',enum:['hive']},
  provider:{type:'string',enum:['literouter','openai_compatible','openai_responses']},provider_profile:{oneOf:[
    {type:'string',enum:['custom','openai','openrouter','groq','gemini','mistral','nvidia_nim','cerebras',
      'hugging_face','deepseek','xai','together_ai','fireworks_ai','moonshot','zai','sambanova','nebius','rout','anymodel','unorouter']},
    {type:'null'}]}})
const specialistPolicySchema={oneOf:[specialistInheritSchema,specialistClosed({kind:{type:'string',enum:['pinned']},
  route:specialistRouteSchema,model:specialistModelSchema,reasoning_effort:specialistEffortSchema})],
  description:'Use inherit for the current authorized Hive route. A pinned policy must exactly match the primary route, model and effort in the safe configured_routes returned by list with include_route_catalog:true.'}
const specialistDraftSchema=specialistClosed({display_name:{type:'string',minLength:1,maxLength:128},role_slug:specialistRoleSchema,
  priority:{type:'integer',minimum:1,maximum:100},state:specialistStateSchema,
  instruction:{type:'string',minLength:1,maxLength:8192},model_policy:specialistPolicySchema})
const specialistMutationFields={project_id:projectIdSchema,expected_binding_digest:specialistDigestSchema,
  operation_id:proposalIdSchema,requested_at_ms:{type:'integer',minimum:0,maximum:Number.MAX_SAFE_INTEGER}}
const specialistListSchema=specialistClosed({project_id:projectIdSchema,operation:{type:'string',enum:['list']},
  limit:{type:'integer',minimum:1,maximum:32},after:{oneOf:[specialistIdSchema,{type:'null'}]},
  include_route_catalog:{type:'boolean',description:'Explicitly request the primary Hive route metadata; omit for the legacy response.'}},['project_id','operation','limit'])
const specialistSaveFields={...specialistMutationFields,operation:{type:'string',enum:['save']},draft:specialistDraftSchema}
const specialistCreateSchema=specialistClosed({...specialistSaveFields,specialist_id:{type:'null'},expected:{type:'null'}},Object.keys(specialistSaveFields))
const specialistReviseSchema=specialistClosed({...specialistSaveFields,specialist_id:specialistIdSchema,expected:specialistExpectedSchema})
const specialistSetStateSchema=specialistClosed({...specialistMutationFields,operation:{type:'string',enum:['set_state']},
  specialist_id:specialistIdSchema,expected:specialistExpectedSchema,state:{type:'string',enum:['paused','archived']}})
const specialistRequestSchema={oneOf:[specialistListSchema,specialistCreateSchema,specialistReviseSchema,specialistSetStateSchema]}
const specialistSchema=specialistClosed({project_id:projectIdSchema,operation_id:proposalIdSchema,
  action:{type:'string',enum:['list','create','revise','pause','retire']},request:specialistRequestSchema})
function specialistIntentValid(args) {
  const request=args.request
  if(!safeProjectId(args.project_id)||!objectValue(request)||request.project_id!==args.project_id||
    Buffer.byteLength(JSON.stringify(request),'utf8')>32*1024)return false
  const id=v=>typeof v==='string'&&/^[A-Za-z0-9][A-Za-z0-9_.:-]{0,127}$/.test(v)
  const role=v=>typeof v==='string'&&/^[a-z0-9](?:[a-z0-9-]{0,62}[a-z0-9])?$/.test(v)
  const revision=v=>safeCount(v)&&v>0
  const pin=v=>exactKeys(v,['revision','hash'])&&revision(v.revision)&&validDigest(v.hash)
  const expected=v=>exactKeys(v,['binding_revision','agent','profile'])&&revision(v.binding_revision)&&pin(v.agent)&&pin(v.profile)
  const inherit=v=>exactKeys(v,['kind'])&&v.kind==='inherit'
  const model=v=>typeof v==='string'&&v.length>0&&v.length<=256&&v.normalize('NFC')===v&&
    /^[A-Za-z0-9][A-Za-z0-9_.:/@+\-]*$/.test(v)&&!v.includes(':/')&&
    v.split('/').every(part=>part&&part!=='.'&&part!=='..')
  const effort=v=>['auto','off','low','medium','high','xhigh','max'].includes(v)
  const choice=(v,key,valid)=>inherit(v)||(exactKeys(v,['kind',key])&&v.kind==='pinned'&&valid(v[key]))
  const route=v=>exactKeys(v,['backend','route_ref','provider','provider_profile'])&&v.backend==='model_gateway'&&v.route_ref==='hive'&&
    ['literouter','openai_compatible','openai_responses'].includes(v.provider)&&
    (v.provider_profile===null||safeSpecialistProfile(v.provider_profile))&&v.provider_profile!=='cloudflare_workers_ai'
  const policy=v=>inherit(v)||(exactKeys(v,['kind','route','model','reasoning_effort'])&&v.kind==='pinned'&&route(v.route)&&
    choice(v.model,'model',model)&&choice(v.reasoning_effort,'effort',effort))
  const boundedText=(v,limit,multiline)=>typeof v==='string'&&v.trim().length>0&&Buffer.byteLength(v,'utf8')<=limit&&
    !/[\p{Cc}\p{Cs}]/u.test(multiline?v.replace(/[\n\r\t]/g,''):v)
  const draft=v=>exactKeys(v,['display_name','role_slug','priority','state','instruction','model_policy'])&&
    boundedText(v.display_name,128,false)&&role(v.role_slug)&&Number.isInteger(v.priority)&&v.priority>=1&&v.priority<=100&&
    ['active','paused','archived'].includes(v.state)&&boundedText(v.instruction,8192,true)&&policy(v.model_policy)
  if(args.action==='list') {
    const keys=['project_id','operation','limit',...(Object.hasOwn(request,'after')?['after']:[]),
      ...(Object.hasOwn(request,'include_route_catalog')?['include_route_catalog']:[])]
    return exactKeys(request,keys)&&request.operation==='list'&&Number.isInteger(request.limit)&&request.limit>=1&&request.limit<=32&&
      (!Object.hasOwn(request,'after')||request.after===null||id(request.after))&&
      (!Object.hasOwn(request,'include_route_catalog')||typeof request.include_route_catalog==='boolean')
  }
  const common=['project_id','operation','expected_binding_digest','operation_id','requested_at_ms']
  if(request.operation_id!==args.operation_id||!validDigest(request.expected_binding_digest)||!safeCount(request.requested_at_ms))return false
  if(args.action==='create') {
    const keys=[...common,'draft',...['specialist_id','expected'].filter(key=>Object.hasOwn(request,key))]
    return exactKeys(request,keys)&&request.operation==='save'&&(!Object.hasOwn(request,'specialist_id')||request.specialist_id===null)&&
      (!Object.hasOwn(request,'expected')||request.expected===null)&&draft(request.draft)&&request.draft.state==='active'
  }
  if(args.action==='revise')return exactKeys(request,[...common,'draft','specialist_id','expected'])&&request.operation==='save'&&
    id(request.specialist_id)&&expected(request.expected)&&draft(request.draft)
  return ['pause','retire'].includes(args.action)&&exactKeys(request,[...common,'specialist_id','expected','state'])&&request.operation==='set_state'&&
    id(request.specialist_id)&&expected(request.expected)&&request.state===(args.action==='pause'?'paused':'archived')
}
const globalAutonomySchema={type:'object',properties:{operation_id:proposalIdSchema,
  action:{type:'string',enum:['status','run','drain','stop'],description:'Read or change global Hive autonomy. stop is refused until durable idle evidence is available.'},
  expected_settings_revision:{type:'integer',minimum:0,maximum:Number.MAX_SAFE_INTEGER,
    description:'Exact current global Hive settings revision. For the initial status read only, use 0 to request a signed read-current snapshot; then reuse the returned revision.'}},
  required:['operation_id','action','expected_settings_revision'],additionalProperties:false}
const ordinaryProjectSchema={type:'string',pattern:'^shell-project-[0-9a-f]{64}$',description:'Exact opaque ordinary-project ID returned by project_inventory.'}
const ordinaryStatusSchema={type:'object',properties:{project_id:ordinaryProjectSchema,operation_id:proposalIdSchema},required:['project_id','operation_id'],additionalProperties:false}
const ordinaryChatInventorySchema={type:'object',properties:{project_id:ordinaryProjectSchema},required:['project_id'],additionalProperties:false}
const ordinaryChatSnapshotSchema={type:'object',properties:{project_id:ordinaryProjectSchema,chat_id:proposalIdSchema,task_id:proposalIdSchema},required:['project_id','chat_id','task_id'],additionalProperties:false}
const ordinaryFixedSettings=Object.freeze({
  permission_mode:'read_only',isolation_mode:'shared_workspace',
  provider_selection:'core_default',model_selection:'core_default',reasoning_selection:'core_default'
})
const ordinarySettingsSchema={type:'object',properties:Object.fromEntries(Object.entries(ordinaryFixedSettings).map(([key,value])=>[key,{type:'string',enum:[value]}])),
  required:Object.keys(ordinaryFixedSettings),additionalProperties:false}
const ordinarySubmitSchema={type:'object',properties:{project_id:ordinaryProjectSchema,operation_id:proposalIdSchema,
  goal:{type:'string',minLength:1,maxLength:MAX_GOAL_BYTES,description:'Plain read-only project task, at most 2000 UTF-8 bytes. No permission override.'},
  settings:ordinarySettingsSchema},
  required:['project_id','operation_id','goal'],additionalProperties:false}
// Exact configured Rout models only; Core binds the selected row and verifies zero price.
const selectedFixedSettings=Object.freeze({
  provider:'openai_compatible',profile_id:'rout',reasoning_selection:'core_default'
})
const selectedModelPattern=/^[A-Za-z0-9._-]+\/[A-Za-z0-9._-]+(?:@[A-Za-z0-9._-]+)?$/
const validSelectedModel=model=>typeof model==='string'&&model.length<=256&&selectedModelPattern.test(model)&&
  !/[\r\n]/.test(model)&&!['cheapest','stable','fastest'].includes((model.split('@')[1]??'').toLowerCase())
const selectedKeys=['provider','profile_id','model','reasoning_selection']
const selectedSettingsSchema={type:'object',properties:{route_id:proposalIdSchema,revision:proposalIdSchema,
  permission_mode:{type:'string',enum:['read_only'],description:'Optional explicit read-only constraint. Omission has the same signed meaning.'},
  ...Object.fromEntries(Object.entries(selectedFixedSettings).map(([key,value])=>[key,{type:'string',enum:[value]}])),
  model:{type:'string',maxLength:256,pattern:selectedModelPattern.source,description:'Exact configured model from the signed catalog, not an arbitrary override.'}},
  required:['route_id','revision',...selectedKeys],additionalProperties:false}
const selectedSubmitSchema={type:'object',properties:{...ordinarySubmitSchema.properties,settings:selectedSettingsSchema},
  required:['project_id','operation_id','goal','settings'],additionalProperties:false}
const selectedSeedTool={name:'control_task_submit_selected',description:'Queue a read-only ordinary task request on the exact owner-approved configured Rout route from project_inventory. Supports only the signed route ID and revision, verified-free dispatch without fallback, and core-default reasoning. Configuration is not proof of dispatch. Keep the operation_id and query control_task_status after an uncertain result; never automatically retry.',inputSchema:selectedSubmitSchema}
const ordinaryProjectCreateSchema={type:'object',properties:{operation_id:proposalIdSchema,project_path_intent:{type:'string',minLength:1,maxLength:1024},project_name:{type:'string',minLength:1,maxLength:120}},required:['operation_id','project_path_intent','project_name'],additionalProperties:false}
const ordinaryProjectCreateTool={name:'ordinary_project_create',description:'Create one regular owner-authorized project from a path intent. The Shell canonicalizes and checks owner policy. After any uncertain result, reuse the exact operation_id with ordinary_create_status; never submit a changed intent under that ID or retry the create automatically.',inputSchema:ordinaryProjectCreateSchema}
const ordinaryCreateStatusTool={name:'ordinary_create_status',description:'Read one exact ordinary project creation receipt. Available under the signed status scope even while the owner Shell is offline. Does not retry or mutate.',inputSchema:{type:'object',properties:{operation_id:proposalIdSchema},required:['operation_id'],additionalProperties:false}}
const scheduleInventorySchema={type:'object',properties:{project_id:projectIdSchema},required:['project_id'],additionalProperties:false}
const scheduleSetSchema={type:'object',properties:{project_id:projectIdSchema,operation_id:proposalIdSchema,schedule_id:{type:'string',pattern:'^[A-Za-z0-9_.:-]{1,128}$'},expected_revision:{type:'string',pattern:'^[0-9a-f]{64}$'},enabled:{type:'boolean'}},required:['project_id','operation_id','schedule_id','expected_revision','enabled'],additionalProperties:false}
const updateRequestSchema={type:'object',properties:{operation_id:proposalIdSchema,action:{type:'string',enum:['status','check'],description:'Read the current updater status or request a normal update check. This never requests apply/restart.'}},required:['operation_id','action'],additionalProperties:false}
const updateReceiptSchema={type:'object',properties:{operation_id:proposalIdSchema},required:['operation_id'],additionalProperties:false}
const globalViews=['scheduled','operations','listening','hive','settings']
const chatViews=['chat','chat_context','chat_summary']
const viewChatIdPattern=/^local-assistant-chat-[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/
const validViewChatId=value=>typeof value==='string'&&value.length===57&&viewChatIdPattern.test(value)
const lifecycleChatIdPattern=/^(?:local-assistant-chat-)?[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/
const validLifecycleChatId=value=>typeof value==='string'&&lifecycleChatIdPattern.test(value)
const uiViewRequestSchema={type:'object',properties:{operation_id:proposalIdSchema,
  view:{type:'string',enum:[...globalViews,...chatViews]},chat_id:{type:'string',pattern:viewChatIdPattern.source,
    description:'Exact previously admitted ordinary chat ID belonging to this grant and currently selected project. Required for chat views only.'}},
  required:['operation_id','view'],additionalProperties:false,
  oneOf:[{properties:{view:{enum:globalViews}},not:{required:['chat_id']}},{properties:{view:{enum:chatViews}},required:['chat_id']}]}
const uiViewReceiptSchema={type:'object',properties:{operation_id:proposalIdSchema},required:['operation_id'],additionalProperties:false}
const snapshotRequestSchema={type:'object',properties:{operation_id:proposalIdSchema,region:{type:'string',enum:['app_window','appearance_theme_cards']},navigation_operation_id:proposalIdSchema,view_generation:proposalIdSchema},
  required:['operation_id'],additionalProperties:false,
  oneOf:[
    {required:['region'],not:{anyOf:[{required:['navigation_operation_id']},{required:['view_generation']}]},properties:{region:{const:'app_window'}}},
    {required:['navigation_operation_id','view_generation'],properties:{region:{const:'appearance_theme_cards'}}}
  ]}
const chatLifecycleActions=['inspect','archive','unarchive','delete']
const chatLifecycleProperties={operation_id:proposalIdSchema,project_id:ordinaryProjectSchema,chat_id:{type:'string',pattern:lifecycleChatIdPattern.source}}
const chatLifecycleRequestSchema={type:'object',properties:{...chatLifecycleProperties,action:{type:'string',enum:chatLifecycleActions}},required:['operation_id','project_id','chat_id','action'],additionalProperties:false}
const chatLifecycleReceiptSchema={type:'object',properties:chatLifecycleProperties,required:['operation_id','project_id','chat_id'],additionalProperties:false}
const followupStatusSchema={type:'object',properties:{operation_id:proposalIdSchema,project_id:ordinaryProjectSchema,chat_id:{type:'string',pattern:viewChatIdPattern.source}},required:['operation_id','project_id','chat_id'],additionalProperties:false}
const followupEnqueueSchema={type:'object',properties:{...followupStatusSchema.properties,goal:{type:'string',minLength:1,maxLength:MAX_GOAL_BYTES}},required:['operation_id','project_id','chat_id','goal'],additionalProperties:false}
const selectedFollowupSchema=base=>({...base,properties:{...base.properties,
  expected_model:{type:'string',minLength:1,maxLength:256,pattern:selectedModelPattern.source,description:'Exact original selected model from the admitted chat receipt. Not an override.'}},
  required:[...base.required,'expected_model']})
const followupTools=[
  {name:'control_task_enqueue',description:'Enqueue a read-only follow-up on an exact own existing API chat. Uses only verified-free Rout Qwen route; no override or fallback. Queued/paused is not dispatch. Keep the same operation_id and query control_task_queue_status after uncertainty.',inputSchema:followupEnqueueSchema},
  {name:'control_task_queue_status',description:'Read the exact own legacy follow-up receipt by project/chat/operation ID. No prompt, history, private route identity or automatic retry.',inputSchema:followupStatusSchema},
  {name:'control_task_enqueue_selected',description:'Continue an exact own previously admitted selected read-only Rout chat on its original verified-free model. Model must match the initial receipt. No model switching or fallback; keep operation_id and query control_task_queue_status_selected on uncertainty.',inputSchema:selectedFollowupSchema(followupEnqueueSchema)},
  {name:'control_task_queue_status_selected',description:'Read an exact selected follow-up receipt with the same original model, project, chat and operation ID. No new inference.',inputSchema:selectedFollowupSchema(followupStatusSchema)}
]
const toolList = [
  {name:'request_pairing',description:'Request local access. Compare the returned public fingerprint in Eva and let the owner explicitly choose one project, inventory, or the explicitly selected full-control scope. No automatic consent.',inputSchema:noArgsSchema},
  {name:'hive_inventory',description:'Read the bounded list and safe statuses of Hive projects only with explicit owner inventory access. Does not read files, open chats, submit proposals or start tasks.',inputSchema:noArgsSchema},
  {name:'project_status',description:'Read an approved Hive project status and the grant capabilities. Specify project_id for a full-control grant; omit for fixed-project access. Does not start tasks or change settings.',inputSchema:projectArgsSchema},
  {name:'submit_proposal',description:'Submit owner-reviewable text only if the owner explicitly enabled proposals for this grant. No task execution or permission changes. Specify project_id for full control; omit for fixed-project access. Keep the same ID and exact text if an uncertain result is retried.',inputSchema:submitArgsSchema},
  {name:'get_proposal_status',description:'Read the bounded status of one own proposal, only with the owner-approved proposal scope. Never returns the proposal text or logs. For full control provide the exact project_id.',inputSchema:proposalArgsSchema},
  {name:'hive_lifecycle',description:'Pause or resume the explicitly selected registered Hive project under the owner-approved full control scope. No new task creation, raw commands or settings outside that project. Reuse an operation_id only for the exact same project and action after an uncertain result.',inputSchema:lifecycleArgsSchema},
  {name:'global_hive_autonomy',description:'Operate global Hive autonomy only with a separately owner-approved full-control grant capability. status reports live worker counts and explicit delivery evidence state; zero workers is not idle proof. run admits global autonomy; drain blocks new autonomous admissions while existing work completes. stop is refused until Core can provide revision-fenced durable idle evidence. Reuse operation_id only for the exact same action and settings revision.',inputSchema:globalAutonomySchema},
  {name:'control_task_submit',description:'Queue a bounded read-only ordinary task request on an exact registered Shell project, only with the explicit owner full-control grant. Pending is NOT execution; the local owner Shell must reserve and admit the request. Reuse the same operation_id and exact goal after uncertainty; query control_task_status first. Use project_inventory to check the fixed settings and grant scope; optional settings must exactly match that preflight. Custom provider/model/reasoning and writable mode are not supported. No command, raw history or approval override.',inputSchema:ordinarySubmitSchema},
  {name:'control_task_status',description:'Read only the safe receipt and execution status for this grant, exact ordinary project and operation UUID. No prompt, output, private history or paths. Admitted is queue admission; unknown is not success and must not trigger a new operation automatically.',inputSchema:ordinaryStatusSchema},
  {name:'project_inventory',description:'List Core-registered ordinary project metadata and fixed ordinary-task settings under full control. The task scope flag is not an admission promise; Shell membership and permission are rechecked on submission.',inputSchema:noArgsSchema},
  {name:'schedule_inventory',description:'Read the exact registered Hive project’s existing schedules and bounded run metadata under full control.',inputSchema:scheduleInventorySchema},
  {name:'schedule_set_enabled',description:'Enable or disable future firings of one existing bound schedule under full control using its exact expected_revision. Does not launch/cancel any running task.',inputSchema:scheduleSetSchema},
  {name:'update_request',description:'Request a trusted local Eva updater status snapshot or normal check with explicit app-update access. May stage according to the existing owner preferences; no remote apply/restart. The receipt can be queued; poll update_receipt for the same operation_id.',inputSchema:updateRequestSchema},
  {name:'update_receipt',description:'Read an own updater operation receipt by exact ID. Completed means the status/check was observed, not necessarily installed or green. No automatic retry.',inputSchema:updateReceiptSchema},
  {name:'ui_view_request',description:'Request navigation to one allowlisted Eva view under the explicit owner full-control grant. Chat views require the exact previously admitted ordinary chat ID of this grant and the already selected project. Does not switch projects, modify permissions, start tasks, click controls or return screen/chat content. Pending is not applied; query ui_view_receipt with the same operation_id.',inputSchema:uiViewRequestSchema},
  {name:'ui_view_receipt',description:'Inspect the safe receipt for an own UI navigation operation by exact ID. Applied means the owner renderer confirmed the selected view and generation; other states are not proof of navigation. Does not start or retry work.',inputSchema:uiViewReceiptSchema},
  {name:'ui_snapshot_request',description:'Request a separately authorized application-only image of an audited, stable Eva interface; sensitive/user-controlled regions may be masked or capture blocked. For app_window explicitly choose region app_window without navigation fields. For appearance_theme_cards pass the exact applied settings navigation operation and generation. Never desktop or other apps. Poll ui_snapshot_receipt for the same operation_id; never retry automatically.',inputSchema:snapshotRequestSchema},
  {name:'ui_snapshot_receipt',description:'Read the exact own snapshot receipt; captured returns one validated PNG image of the Eva window (or legacy appearance theme cards). Unknown is not success; no automatic retry.',inputSchema:uiViewReceiptSchema},
  {name:'chat_lifecycle_request',description:'Inspect, archive or unarchive one exact ordinary chat in the explicitly granted registered project with owner chat-management opt-in. Existing chats are eligible only when Core confirms their recorded tasks are durably terminal; the owner Shell rechecks exact project/chat identity and active task state before the archive effect. Delete remains limited to this grant’s disposable chat and requires the separate owner deletion grant. No history access, task launch or project change. Query the same chat_lifecycle_receipt after uncertainty; never retry automatically.',inputSchema:chatLifecycleRequestSchema},
  {name:'chat_lifecycle_receipt',description:'Read the exact own chat lifecycle receipt only. No chat content or automatic retry.',inputSchema:chatLifecycleReceiptSchema},
  {name:'cancel_proposal',description:'Cancel one own pending proposal, only with the owner-approved proposal scope. Does not stop running jobs or cancel other grants. For full control provide the exact project_id.',inputSchema:proposalArgsSchema},
]
const write = value => output.write(JSON.stringify(value)+'\n')
// Back-pressure avoids queuing unbounded output if the MCP host stops reading.
const flushOutput = async () => { if (output.writableNeedDrain) await once(output,'drain') }
const reply = (id,result) => write({jsonrpc:'2.0',id,result})
const projectSpecialistsTool={name:'project_specialists',description:'List or manage manual specialists in one exact registered Hive project. This tool appears only after Core verifies the separately owner-approved project-specialist grant. Supports metadata list, create, revise, pause and retire with exact project binding and expected revisions; no model is started. Reuse an operation_id only with the identical exact mutation after uncertainty. Instructions are sent only in the signed request and never returned by list.',inputSchema:specialistSchema}
const ordinaryChatReadbackTools=[
  {name:'ordinary_chat_inventory',description:'List exact Core-observed ordinary chat IDs and timestamps in one registered project. This tool appears only after authenticated project_inventory confirms the compatible Core/CLI capability and the separate owner readback grant. Returns no chat messages, event payloads, files or secrets.',inputSchema:ordinaryChatInventorySchema},
  {name:'ordinary_chat_snapshot',description:'Read the state of one exact project/chat/task and bounded Goals, criteria and progress. Readback is explicitly truncated at per-field limits and reports truncation flags. Task states include partial and budget_exhausted; unknown is not success and unbound means Core has no binding. Returns no chat messages, event payloads or files.',inputSchema:ordinaryChatSnapshotSchema},
]
const exposedTools=()=>[...toolList,...(ordinaryChatReadbackAvailable?ordinaryChatReadbackTools:[]),...(projectSpecialistsAvailable?[projectSpecialistsTool]:[]),...(ordinaryProjectCreateAvailable?[ordinaryProjectCreateTool]:[]),...(ordinaryCreateStatusAvailable?[ordinaryCreateStatusTool]:[]),...(selectedSeedAvailable?[selectedSeedTool]:[]),...followupTools.filter(tool=>({control_task_enqueue:followupEnqueueAvailable,control_task_queue_status:followupStatusAvailable,
  control_task_enqueue_selected:selectedFollowupEnqueueAvailable,control_task_queue_status_selected:selectedFollowupStatusAvailable})[tool.name])]
function setProjectSpecialistsAvailable(available) {
  if(projectSpecialistsAvailable===available)return
  projectSpecialistsAvailable=available
  write({jsonrpc:'2.0',method:'notifications/tools/list_changed'})
}
function setOrdinaryChatReadbackAvailable(available) {
  if(ordinaryChatReadbackAvailable===available)return
  ordinaryChatReadbackAvailable=available
  write({jsonrpc:'2.0',method:'notifications/tools/list_changed'})
}
function setOrdinaryCreateCapabilities(inventory) {
  const status=inventory.ordinary_project_create_status_scope_allowed===true
  const project=inventory.ordinary_project_create_scope_allowed===true&&status
  if(project===ordinaryProjectCreateAvailable&&status===ordinaryCreateStatusAvailable)return
  ordinaryProjectCreateAvailable=project
  ordinaryCreateStatusAvailable=status
  write({jsonrpc:'2.0',method:'notifications/tools/list_changed'})
}
function setSelectedSeedAvailable(available) {
  if(selectedSeedAvailable===available)return
  selectedSeedAvailable=available
  write({jsonrpc:'2.0',method:'notifications/tools/list_changed'})
}
function setFollowupAvailable(enqueue,status,selectedEnqueue=false,selectedStatus=false) {
  if(followupEnqueueAvailable===enqueue&&followupStatusAvailable===status
    &&selectedFollowupEnqueueAvailable===selectedEnqueue&&selectedFollowupStatusAvailable===selectedStatus)return
  followupEnqueueAvailable=enqueue
  followupStatusAvailable=status
  selectedFollowupEnqueueAvailable=selectedEnqueue
  selectedFollowupStatusAvailable=selectedStatus
  write({jsonrpc:'2.0',method:'notifications/tools/list_changed'})
}
const error = (id,code,message) => write({jsonrpc:'2.0',id,error:{code,message}})
const resultText = (value,isError=false) => ({isError,content:[{type:'text',text:JSON.stringify(value)}]})
const safeCode = value => value === null || (typeof value === 'string' && /^[a-z0-9_]{1,80}$/.test(value))
const safeCount = value => Number.isSafeInteger(value) && value>=0
function updateModules(value) {
  if(!Array.isArray(value)||value.length>64)throw new Error('local_bridge_invalid_response')
  const seen=new Set()
  return value.map(row=>{
    if(!objectValue(row)||typeof row.module!=='string'||!/^[a-z0-9-]{1,48}$/.test(row.module)||seen.has(row.module)
      ||typeof row.version!=='string'||row.version.length>32||!/^\d+\.\d+\.\d+$/.test(row.version))throw new Error('local_bridge_invalid_response')
    // JS $ also accepts a trailing newline; enforce exact token boundaries.
    if(/[\r\n]/.test(row.module)||/[\r\n]/.test(row.version))throw new Error('local_bridge_invalid_response')
    seen.add(row.module)
    return {module:row.module,version:row.version}
  })
}
function updateProjection(value,args) {
  if(value.schema_version!==1||value.operation_id!==args.operation_id
    ||!['status','check'].includes(value.action)||(Object.hasOwn(args,'action')&&args.action!==value.action)
    ||!['queued','running','completed','failed','unknown'].includes(value.state)
    ||!safeCount(value.created_at_ms)||!safeCount(value.updated_at_ms)||value.updated_at_ms<value.created_at_ms
    ||!Object.hasOwn(value,'result'))throw new Error('local_bridge_invalid_response')
  let result=null
  if(value.result!==null) {
    const row=value.result
    if(!objectValue(row)||!['completed','failed'].includes(value.state)
      ||!['disabled','idle','checking','up-to-date','available','preparing','ready','applying','failed'].includes(row.phase)
      ||typeof row.restart_required!=='boolean'||!safeCount(row.observed_at_ms)
      ||row.observed_at_ms<value.created_at_ms||row.observed_at_ms>value.updated_at_ms+5000
      ||(value.action==='status'?row.check_outcome!=='not_requested':!['observed','busy','unavailable'].includes(row.check_outcome))
      ||(value.state==='failed')!==(row.phase==='failed'||row.check_outcome==='unavailable'))
      throw new Error('local_bridge_invalid_response')
    result={phase:row.phase,installed_modules:updateModules(row.installed_modules),available_modules:updateModules(row.available_modules),
      restart_required:row.restart_required,observed_at_ms:row.observed_at_ms,check_outcome:row.check_outcome}
  } else if(value.state==='completed')throw new Error('local_bridge_invalid_response')
  return {schema_version:1,operation_id:value.operation_id,action:value.action,state:value.state,created_at_ms:value.created_at_ms,updated_at_ms:value.updated_at_ms,result}
}
function autonomyProjection(value,args) {
  const validMode=['run','drain','stop']
  if(!objectValue(value)||value.schema_version!==1||value.operation_id!==args.operation_id||value.action!==args.action)
    throw new Error('local_bridge_invalid_response')
  if(args.action==='status') {
    const d=value.drain_observation
    if(!objectValue(d)||!validMode.includes(value.mode)||!safeCount(value.settings_revision)||
       (args.expected_settings_revision!==0&&value.settings_revision!==args.expected_settings_revision)||typeof value.autonomous_admission_enabled!=='boolean'||
       typeof value.proactive_evolution_enabled!=='boolean'||typeof value.autonomous_admission_paused!=='boolean'||
       !['not_draining','draining','unknown'].includes(d.state)||typeof d.idle_confirmed!=='boolean'||
       !['settled','pending','unknown'].includes(d.delivery_status)||!safeCount(d.active_root_tasks)||
       !safeCount(d.active_child_workers)||!safeCount(d.attention_observations)||d.evidence!=='coordinator_activity_only'||
       d.delivery_status!==(d.state==='draining'?'pending':'unknown')||
       (value.mode==='drain'&&d.active_root_tasks===0&&d.active_child_workers===0&&
         (d.state!=='unknown'||d.delivery_status!=='unknown'))||d.idle_confirmed||
       value.autonomous_admission_enabled!==(value.proactive_evolution_enabled&&!value.autonomous_admission_paused)||
       value.mode!==(!value.proactive_evolution_enabled?'stop':value.autonomous_admission_paused?'drain':'run')||
       (value.mode==='drain'&&d.state==='not_draining')||(value.mode!=='drain'&&d.state!=='not_draining'))
      throw new Error('local_bridge_invalid_response')
    return {schema_version:1,operation_id:args.operation_id,action:'status',mode:value.mode,settings_revision:value.settings_revision,
      autonomous_admission_enabled:value.autonomous_admission_enabled,proactive_evolution_enabled:value.proactive_evolution_enabled,
      autonomous_admission_paused:value.autonomous_admission_paused,drain_observation:{state:d.state,idle_confirmed:d.idle_confirmed,
        active_root_tasks:d.active_root_tasks,active_child_workers:d.active_child_workers,attention_observations:d.attention_observations,
        delivery_status:d.delivery_status,evidence:d.evidence}}
  }
  if(value.state!=='applied'||value.expected_settings_revision!==args.expected_settings_revision||
     value.settings_revision!==args.expected_settings_revision+1||typeof value.replayed!=='boolean'||!objectValue(value.read_back)||
     !safeCount(value.observed_at_ms)||!safeCount(value.settings_revision)||!safeCount(value.read_back.settings_revision)||
     value.read_back.settings_revision<value.settings_revision||!validMode.includes(value.read_back.mode)||
     typeof value.read_back.autonomous_admission_enabled!=='boolean'||typeof value.read_back.proactive_evolution_enabled!=='boolean'||
     typeof value.read_back.autonomous_admission_paused!=='boolean'||
     value.read_back.autonomous_admission_enabled!==(value.read_back.proactive_evolution_enabled&&!value.read_back.autonomous_admission_paused)||
     value.read_back.mode!==(!value.read_back.proactive_evolution_enabled?'stop':value.read_back.autonomous_admission_paused?'drain':'run'))
    throw new Error('local_bridge_invalid_response')
  return {schema_version:1,operation_id:args.operation_id,action:args.action,state:'applied',
    expected_settings_revision:value.expected_settings_revision,settings_revision:value.settings_revision,
    observed_at_ms:value.observed_at_ms,replayed:value.replayed,read_back:{mode:value.read_back.mode,settings_revision:value.read_back.settings_revision,
      autonomous_admission_enabled:value.read_back.autonomous_admission_enabled,proactive_evolution_enabled:value.read_back.proactive_evolution_enabled,
      autonomous_admission_paused:value.read_back.autonomous_admission_paused}}
}
function snapshotProjection(value,operation,binding) {
  const region=binding.region??'appearance_theme_cards'
  const isWindow=region==='app_window'
  const expectedNav=isWindow?null:binding.navigation
  const expectedGen=isWindow?null:binding.generation
  if(value.schema_version!==1||value.operation_id!==operation||value.navigation_operation_id!==expectedNav||
    value.view_generation!==expectedGen||value.region!==region||
    !['pending','leased','authorized','captured','blocked','stale','expired','unknown','consumed'].includes(value.state))
    throw new Error('local_bridge_invalid_response')
  if(value.state==='captured'){
    const projected=projectSnapshotImage(value,operation,expectedNav,expectedGen,region)
    if(!projected)throw new Error('local_bridge_invalid_response')
    return projected
  }
  const diagnosticReasons=['window_precondition_rejected','renderer_attestation_rejected','presentation_changed','capture_failed','image_too_large']
  const hasDiagnostic=Object.hasOwn(value,'diagnostic_reason')
  if((hasDiagnostic&&(!['blocked','stale'].includes(value.state)||!diagnosticReasons.includes(value.diagnostic_reason)))
    ||!exactKeys(value,['schema_version','operation_id','navigation_operation_id','view_generation','state','region',...(hasDiagnostic?['diagnostic_reason']:[])]))
    throw new Error('local_bridge_invalid_response')
  return resultText({schema_version:1,operation_id:operation,navigation_operation_id:expectedNav,view_generation:expectedGen,
    state:value.state,region,...(hasDiagnostic?{diagnostic_reason:value.diagnostic_reason}:{})})
}
function uiViewProjection(value,args) {
  const view=value.view, chatId=value.chat_id, generation=value.view_generation
  if(value.schema_version!==1||value.operation_id!==args.operation_id
    ||!(globalViews.includes(view)?chatId===null:chatViews.includes(view)&&validViewChatId(chatId))
    ||(Object.hasOwn(args,'view')&&(view!==args.view||chatId!==(args.chat_id??null)))
    ||!['pending','leased','authorized','applied','blocked','stale','expired','unknown'].includes(value.state)
    ||!safeCount(value.created_at_ms)||!safeCount(value.updated_at_ms)||value.updated_at_ms<value.created_at_ms
    ||!(generation===null||(typeof generation==='string'&&generation.length===36&&proposalIdPattern.test(generation)))
    ||(value.state==='pending'&&generation!==null)
    ||(['leased','authorized','applied'].includes(value.state)&&generation===null))
    throw new Error('local_bridge_invalid_response')
  return {schema_version:1,operation_id:value.operation_id,view,chat_id:chatId,state:value.state,
    created_at_ms:value.created_at_ms,updated_at_ms:value.updated_at_ms,view_generation:generation}
}
function chatLifecycleProjection(value,args) {
  if(!objectValue(value)||value.schema_version!==1||value.operation_id!==args.operation_id
    ||value.project_id!==args.project_id||value.chat_id!==args.chat_id
    ||!validShellProject(value.project_id)||!validLifecycleChatId(value.chat_id)
    ||!chatLifecycleActions.includes(value.action)||(Object.hasOwn(args,'action')&&value.action!==args.action)
    ||(value.action==='delete'&&!value.chat_id.startsWith('local-assistant-chat-'))
    ||!['pending','leased','authorized','applied','blocked','stale','expired','unknown'].includes(value.state)
    ||!safeCount(value.created_at_ms)||!safeCount(value.updated_at_ms)||value.updated_at_ms<value.created_at_ms
    ||(value.state==='applied'?(value.action==='delete'?value.archived!==null||value.deleted!==true:typeof value.archived!=='boolean'||value.deleted!==false):value.archived!==null||value.deleted!==null)
    ||(value.action==='archive'&&value.archived===false)||(value.action==='unarchive'&&value.archived===true))
    throw new Error('local_bridge_invalid_response')
  return {schema_version:1,operation_id:value.operation_id,project_id:value.project_id,chat_id:value.chat_id,
    action:value.action,state:value.state,archived:value.archived,deleted:value.deleted,created_at_ms:value.created_at_ms,updated_at_ms:value.updated_at_ms}
}
const safeProjectId = value => typeof value === 'string' && value.length>0 && Buffer.byteLength(value,'utf8') <=128 && !/[\p{Cc}\p{Cs}]/u.test(value)
const exactKeys = (value,keys) => objectValue(value) && Object.keys(value).length === keys.length && keys.every(k=>Object.hasOwn(value,k))
const validGoal = goal => typeof goal === 'string' && goal.trim().length>0 && Buffer.byteLength(goal,'utf8')<=MAX_GOAL_BYTES && !/[\p{Cc}\p{Cs}]/u.test(goal.replace(/[\n\r\t]/g,''))
const proposalCapabilities = ['submit_proposal','get_proposal_status','cancel_proposal']
function specialistProjection(value,args) {
  const invalid=()=>{throw new Error('local_bridge_invalid_response')}
  const safeId=v=>typeof v==='string'&&/^[A-Za-z0-9][A-Za-z0-9_.:-]{0,127}$/.test(v)
  const pin=v=>exactKeys(v,['revision','hash'])&&safeCount(v.revision)&&v.revision>0&&validDigest(v.hash)
  const state=v=>['active','paused','archived'].includes(v)
  const label=v=>typeof v==='string'&&v.trim().length>0&&Buffer.byteLength(v,'utf8')<=1024&&!/[\p{Cc}\p{Cs}]/u.test(v.replace(/[\n\r\t]/g,''))
  const identityValid=exactKeys(value,['request_id','accepted','project_id','operation_id','result'])&&
    typeof value.request_id==='string'&&value.request_id.length>=1&&value.request_id.length<=128&&
    value.project_id===args.project_id&&value.operation_id===args.operation_id
  if(!identityValid&&exactKeys(value,['request_id','accepted','project_id','operation_id','error_code'])&&
    typeof value.request_id==='string'&&value.request_id.length>=1&&value.request_id.length<=128&&
    value.accepted===false&&value.project_id===args.project_id&&value.operation_id===args.operation_id&&
    safeSpecialistError(value.error_code)) {
    const outcome=args.action==='list'||definiteSpecialistRejections.has(value.error_code)?'rejected':'unknown'
    return {request_id:value.request_id,accepted:false,project_id:value.project_id,operation_id:value.operation_id,
      error_code:value.error_code,outcome}
  }
  if(!identityValid||value.accepted!==true)invalid()
  const result=value.result
  if(args.action==='list') {
    if(!exactKeys(result,['kind','page'])||result.kind!=='list')invalid()
    const page=result.page
    const legacyPage=exactKeys(page,['project_binding_digest','rows','next_after'])
    const catalogPage=exactKeys(page,['project_binding_digest','rows','next_after','configured_routes','inherited_runtime_unavailable_reason'])
    if(!(legacyPage||(catalogPage&&args.request.include_route_catalog===true))||!validDigest(page.project_binding_digest)||
      !Number.isInteger(args.request.limit)||args.request.limit<1||args.request.limit>32||
      !Array.isArray(page.rows)||page.rows.length>args.request.limit)invalid()
    let configuredRoutes
    let inheritedReason
    if(catalogPage) {
      if(!Array.isArray(page.configured_routes)||page.configured_routes.length>1||
        !page.configured_routes.every(choice=>exactKeys(choice,['settings','selectable','unsupported_reason'])&&
          exactKeys(choice.settings,['route','model','reasoning_effort'])&&
          exactKeys(choice.settings.route,['backend','route_ref','provider','provider_profile'])&&
          choice.settings.route.backend==='model_gateway'&&choice.settings.route.route_ref==='hive'&&
          ['literouter','openai_compatible','openai_responses'].includes(choice.settings.route.provider)&&
          (choice.settings.route.provider_profile===null||safeSpecialistProfile(choice.settings.route.provider_profile))&&
          safeSpecialistModel(choice.settings.model)&&safeSpecialistEffort(choice.settings.reasoning_effort)&&
          typeof choice.selectable==='boolean'&&safeSpecialistReason(choice.unsupported_reason)&&
          choice.selectable===(choice.unsupported_reason===null)))invalid()
      if(!safeSpecialistReason(page.inherited_runtime_unavailable_reason))invalid()
      configuredRoutes=page.configured_routes.map(choice=>({
        backend:choice.settings.route.backend,route_ref:choice.settings.route.route_ref,
        provider:choice.settings.route.provider,provider_profile:choice.settings.route.provider_profile,
        model:choice.settings.model,reasoning_effort:choice.settings.reasoning_effort,
        selectable:choice.selectable,reason_code:choice.unsupported_reason
      }))
      inheritedReason=page.inherited_runtime_unavailable_reason
    }
    let last=args.request.after??''
    for(const row of page.rows) {
      if(!exactKeys(row,['specialist_id','binding_revision','agent','profile_id','profile','display_name','role_slug','priority','state','assignment_state'])||
        !safeId(row.specialist_id)||row.specialist_id<=last||!safeId(row.profile_id)||!safeId(row.role_slug)||
        !safeCount(row.binding_revision)||row.binding_revision===0||!pin(row.agent)||!pin(row.profile)||!label(row.display_name)||
        !Number.isInteger(row.priority)||row.priority<1||row.priority>100||!state(row.state)||
        !(row.assignment_state===null||['reserved','running','unknown','completed','failed','cancelled'].includes(row.assignment_state)))invalid()
      last=row.specialist_id
    }
    if(page.next_after!==null&&(page.rows.length!==args.request.limit||page.next_after!==last))invalid()
    const projectedPage={project_binding_digest:page.project_binding_digest,rows:page.rows,next_after:page.next_after}
    if(catalogPage)Object.assign(projectedPage,{configured_routes:configuredRoutes,inherited_runtime_unavailable_reason:inheritedReason})
    return {request_id:value.request_id,accepted:true,project_id:value.project_id,operation_id:value.operation_id,
      result:{kind:'list',page:projectedPage}}
  } else {
    if(!exactKeys(result,['kind','receipt'])||result.kind!=='save')invalid()
    const row=result.receipt
    const expectedState=args.action==='create'?'active':args.action==='pause'?'paused':args.action==='retire'?'archived':args.request.draft?.state
    if(!exactKeys(row,['operation_id','project_id','project_binding_digest','specialist_id','binding_revision','agent','profile_id','profile','state','committed_at_ms'])||
        row.operation_id!==args.operation_id||row.project_id!==args.project_id||
        !validDigest(row.project_binding_digest)||row.project_binding_digest!==args.request.expected_binding_digest||
        !safeId(row.specialist_id)||!safeId(row.profile_id)||!pin(row.agent)||!pin(row.profile)||
        !safeCount(row.binding_revision)||row.binding_revision===0||!safeCount(row.committed_at_ms)||!state(row.state)||
        row.state!==expectedState||
        (args.action==='create'?(row.specialist_id!==`specialist-${args.operation_id}`||
          row.profile_id!==`specialist-profile-${args.operation_id}`||row.binding_revision!==1||
          row.agent.revision!==1||row.profile.revision!==1):row.specialist_id!==args.request.specialist_id||
          !safeCount(args.request.expected?.binding_revision)||row.binding_revision!==args.request.expected.binding_revision+1||
          row.agent.revision!==args.request.expected.agent.revision+1||
          !(row.profile.revision===args.request.expected.profile.revision&&row.profile.hash===args.request.expected.profile.hash||
            row.profile.revision===args.request.expected.profile.revision+1)))invalid()
  }
  // The Core produced an explicit fixed metadata DTO. Reject extra fields
  // rather than forwarding a raw owner response or attempting to sanitize it.
  return value
}
const specialistProfileIds=new Set(['custom','openai','openrouter','groq','gemini','mistral','cloudflare_workers_ai','nvidia_nim','cerebras',
  'hugging_face','deepseek','xai','together_ai','fireworks_ai','moonshot','zai','sambanova','nebius','rout','anymodel','unorouter'])
const safeSpecialistProfile=value=>typeof value==='string'&&specialistProfileIds.has(value)
const safeSpecialistModel=value=>typeof value==='string'&&value.length>0&&value.length<=256&&value.normalize('NFC')===value&&
  /^[A-Za-z0-9][A-Za-z0-9_.:/@+\-]*$/.test(value)&&!value.includes(':/')&&
  value.split('/').every(part=>part&&part!=='.'&&part!=='..')
const safeSpecialistEffort=value=>value===null||['auto','off','low','medium','high','xhigh','max'].includes(value)
const safeSpecialistReason=value=>value===null||['specialist_backend_or_route_unavailable','specialist_reasoning_unavailable',
  'specialist_route_not_configured'].includes(value)
const specialistCoreErrors=new Set(['invalid_specialist_request','invalid_specialist_page','invalid_specialist_model_policy',
  'invalid_project_settings','permission_denied','project_not_registered','project_binding_changed',
  'specialist_backend_or_route_unavailable','specialist_model_or_effort_not_configured','specialist_reasoning_unavailable',
  'specialist_route_not_configured','specialist_storage_unavailable','specialist_revision_conflict',
  'specialist_operation_conflict','specialist_integrity_mismatch','specialist_assignment_conflict',
  'specialist_assignment_busy_or_unknown','specialist_project_read_denied','specialist_not_found',
  'project_unavailable','project_identity_unavailable','unauthorized'])
const definiteSpecialistRejections=new Set(['invalid_specialist_request','invalid_specialist_page','invalid_specialist_model_policy',
  'invalid_project_settings','permission_denied','project_not_registered','project_binding_changed',
  'specialist_backend_or_route_unavailable','specialist_model_or_effort_not_configured','specialist_reasoning_unavailable',
  'specialist_route_not_configured','specialist_revision_conflict','specialist_project_read_denied',
  'specialist_not_found','project_unavailable','project_identity_unavailable','unauthorized'])
function safeSpecialistError(value) { return typeof value==='string'&&specialistCoreErrors.has(value) }
function projectProjection(result,requestedProject) {
  const caps = result.capabilities
  const allCaps = ['project_status', ...proposalCapabilities]
  if (!Array.isArray(caps) || !caps.includes('project_status') ||
      !(caps.length===1 || (caps.length===4 && allCaps.every(name=>caps.includes(name))) ||
        (caps.length===5 && allCaps.every(name=>caps.includes(name)) && caps.includes('project_specialists'))) ||
      result.schema_version !== 1 || !safeProjectId(result.project_id) || (requestedProject!==undefined && requestedProject!==result.project_id) ||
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
    capabilities:caps}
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
function proposalProjection(result,proposalId,requestedProject) {
  if (result.proposal_id!==proposalId || !safeProjectId(result.project_id) || (requestedProject!==undefined && requestedProject!==result.project_id) ||
      !['pending','cancelled','reviewed','dismissed'].includes(result.state) ||
      !safeCount(result.created_at_ms) || !safeCount(result.updated_at_ms) || result.updated_at_ms<result.created_at_ms) {
    throw new Error('local_bridge_invalid_response')
  }
  return {proposal_id:proposalId,project_id:result.project_id,state:result.state,
    created_at_ms:result.created_at_ms,updated_at_ms:result.updated_at_ms}
}
function lifecycleProjection(result,args) {
  if (result.schema_version!==1 || result.operation_id!==args.operation_id || result.project_id!==args.project_id ||
      result.action!==args.action || result.paused!==(args.action==='pause') ||
      !safeCount(result.settings_revision) || !safeCount(result.observed_at_ms)) {
    throw new Error('local_bridge_invalid_response')
  }
  return {schema_version:1,operation_id:result.operation_id,project_id:result.project_id,action:result.action,
    paused:result.paused,settings_revision:result.settings_revision,observed_at_ms:result.observed_at_ms}
}
const validShellProject=value=>typeof value==='string' && /^shell-project-[0-9a-f]{64}$/.test(value) && value.length===78
function ordinarySettingsValid(value) {
  return exactKeys(value,Object.keys(ordinaryFixedSettings))
    && Object.entries(ordinaryFixedSettings).every(([key,expected])=>value[key]===expected)
}
const validFollowupModel=model=>model==='qwen/qwen4-35b'
function followupProjection(result,args) {
  if(!objectValue(result)||result.schema_version!==1||result.project_id!==args.project_id||result.chat_id!==args.chat_id||result.operation_id!==args.operation_id
    ||!validShellProject(result.project_id)||!validViewChatId(result.chat_id)
    ||!['queued','paused','leased','dispatch_unknown','admitted','rejected','expired'].includes(result.state))
    throw new Error('local_bridge_invalid_response')
  const settings=result.effective_settings
  const expected={permission_mode:'read_only',isolation_mode:'shared_workspace',provider:'openai_compatible',profile_id:'rout',
    model:settings?.model,reasoning_selection:'core_default',route_policy:'verified_free_only'}
  const modelMatches=Object.hasOwn(args,'expected_model') ? validSelectedModel(args.expected_model)&&expected.model===args.expected_model : validFollowupModel(expected.model)
  if(!exactKeys(settings,Object.keys(expected))||!modelMatches||Object.entries(expected).some(([k,v])=>settings[k]!==v))
    throw new Error('local_bridge_invalid_response')
  const projected={schema_version:1,project_id:result.project_id,chat_id:result.chat_id,operation_id:result.operation_id,state:result.state,effective_settings:expected}
  if(['dispatch_unknown','admitted'].includes(result.state)) {
    const seed=result.chat_id.slice('local-assistant-chat-'.length), prefix='local-assistant-task-followup-'+seed+'-'
    const turn=typeof result.task_id==='string'&&result.task_id.startsWith(prefix)?result.task_id.slice(prefix.length):null
    if(turn===null||turn===seed||turn.length!==36||!proposalIdPattern.test(turn))throw new Error('local_bridge_invalid_response')
    projected.task_id=result.task_id
  }else if(Object.hasOwn(result,'task_id'))throw new Error('local_bridge_invalid_response')
  if(result.state==='admitted') {
    if(!['queued','started','completed','partial','failed','stopped','waiting_for_ci','budget_exhausted','unknown'].includes(result.execution_state))
      throw new Error('local_bridge_invalid_response')
    projected.execution_state=result.execution_state
  }else if(Object.hasOwn(result,'execution_state'))throw new Error('local_bridge_invalid_response')
  if(Object.hasOwn(result,'error_code')) {
    if(!['paused','dispatch_unknown','rejected','expired'].includes(result.state)||!['verified_free_route_unavailable','followup_authority_changed','queue_dispatch_unavailable','core_restarted','owner_policy_changed','owner_lease_expired','project_changed'].includes(result.error_code))
      throw new Error('local_bridge_invalid_response')
    projected.error_code=result.error_code
  }
  return projected
}
const validUuid=value=>typeof value==='string'&&value.length===36&&proposalIdPattern.test(value)
function selectedSettingsValid(settings) {
  const keys=['route_id','revision',...selectedKeys]
  if(objectValue(settings)&&Object.hasOwn(settings,'permission_mode')) {
    if(settings.permission_mode!=='read_only')return false
    keys.push('permission_mode')
  }
  return exactKeys(settings,keys)&&
    validUuid(settings.route_id)&&validUuid(settings.revision)&&settings.route_id!==settings.revision&&validSelectedModel(settings.model)&&
    Object.entries(selectedFixedSettings).every(([key,value])=>settings[key]===value)
}
// CLI and Core omit ReadOnly from canonical signed settings. Validate before
// canonicalizing and require the effective read_only mode on the receipt.
function canonicalSelectedSettings(settings) {
  return {route_id:settings.route_id,revision:settings.revision,provider:settings.provider,profile_id:settings.profile_id,
    model:settings.model,reasoning_selection:settings.reasoning_selection}
}
function selectedSettingsDigest(settings) {
  return createHash('sha256').update(JSON.stringify(canonicalSelectedSettings(settings)),'utf8').digest('hex')
}
function selectedReceiptProjection(result,args) {
  const effective=result.effective_settings
  if(!exactKeys(effective,['permission_mode','isolation_mode','route_policy','route_id','revision',...selectedKeys])||
     effective.permission_mode!=='read_only'||effective.isolation_mode!=='shared_workspace'||effective.route_policy!=='verified_free_only')
    throw new Error('local_bridge_invalid_response')
  const settings={route_id:effective.route_id,revision:effective.revision,
    provider:effective.provider,profile_id:effective.profile_id,model:effective.model,reasoning_selection:effective.reasoning_selection}
  if(!selectedSettingsValid(settings)||result.settings_digest!==selectedSettingsDigest(settings)||
     Object.hasOwn(args,'settings')&&(!selectedSettingsValid(args.settings)||selectedSettingsDigest(args.settings)!==result.settings_digest))
    throw new Error('local_bridge_invalid_response')
  return {effective_settings:{permission_mode:'read_only',isolation_mode:'shared_workspace',route_policy:'verified_free_only',
    ...canonicalSelectedSettings(settings)},settings_digest:result.settings_digest}
}
function ordinaryTaskProjection(result,args) {
  const state=result.state
  if(result.schema_version!==1||result.project_id!==args.project_id||result.operation_id!==args.operation_id||
     !validShellProject(result.project_id)||!['pending','admitted','rejected','expired','dispatch_unknown'].includes(state))
    throw new Error('local_bridge_invalid_response')
  const projected={schema_version:1,project_id:result.project_id,operation_id:result.operation_id,state}
  if(Object.hasOwn(result,'settings_digest')) {
    if(Object.hasOwn(args,'goal')&&!selectedSettingsValid(args.settings))throw new Error('local_bridge_invalid_response')
    Object.assign(projected,selectedReceiptProjection(result,args))
  } else if(Object.hasOwn(result,'effective_settings')) {
    if(!ordinarySettingsValid(result.effective_settings)||selectedSettingsValid(args.settings))throw new Error('local_bridge_invalid_response')
    projected.effective_settings={...ordinaryFixedSettings}
  } else if(Object.hasOwn(args,'settings'))throw new Error('local_bridge_invalid_response')
  if(state==='admitted'||state==='dispatch_unknown') {
    const taskPrefix=Object.hasOwn(result,'settings_digest')?'local-assistant-task-selected-':'local-assistant-task-'
    const task=typeof result.task_id==='string'&&result.task_id.startsWith(taskPrefix)?result.task_id.slice(taskPrefix.length):null
    const chat=typeof result.chat_id==='string'&&result.chat_id.startsWith('local-assistant-chat-')?result.chat_id.slice('local-assistant-chat-'.length):null
    if(task===null||task!==chat||task.length!==36||!proposalIdPattern.test(task))throw new Error('local_bridge_invalid_response')
    projected.task_id=result.task_id; projected.chat_id=result.chat_id
  } else if(Object.hasOwn(result,'task_id')||Object.hasOwn(result,'chat_id'))throw new Error('local_bridge_invalid_response')
  if(state==='admitted') {
    if(!['queued','started','completed','partial','failed','stopped','waiting_for_ci','budget_exhausted','unknown'].includes(result.execution_state))
      throw new Error('local_bridge_invalid_response')
    projected.execution_state=result.execution_state
  } else if(Object.hasOwn(result,'execution_state'))throw new Error('local_bridge_invalid_response')
  if(Object.hasOwn(result,'error_code')) {
    const valid=state==='expired'?result.error_code==='owner_shell_unavailable':state==='rejected'&&
      ['project_or_grant_changed','project_not_available','chat_capacity','reservation_failed','task_runtime_unavailable','task_queue_unavailable','verified_free_route_unavailable','verified_free_task_authority_stale'].includes(result.error_code)
    if(!valid||['verified_free_route_unavailable','verified_free_task_authority_stale'].includes(result.error_code)&&!Object.hasOwn(result,'settings_digest'))throw new Error('local_bridge_invalid_response')
    projected.error_code=result.error_code
  }
  return projected
}
function ordinaryCreateProjection(result,args) {
  const states=['pending','leased','completed','rejected','expired','unknown']
  const allowed=['schema_version','operation_id','state','error_code','created_at_ms','updated_at_ms','project_id','project_version','identity_digest']
  if(objectValue(result)&&Object.keys(result).some(key=>!allowed.includes(key)))throw new Error('local_bridge_invalid_response')
  if(!objectValue(result)||result.schema_version!==1||result.operation_id!==args.operation_id||!states.includes(result.state))throw new Error('local_bridge_invalid_response')
  const out={schema_version:1,operation_id:result.operation_id,state:result.state}
  if(!safeCount(result.created_at_ms)||!safeCount(result.updated_at_ms)||result.updated_at_ms<result.created_at_ms)throw new Error('local_bridge_invalid_response')
  out.created_at_ms=result.created_at_ms;out.updated_at_ms=result.updated_at_ms
  let identityFields=0
  if(Object.hasOwn(result,'project_id')){if(!validShellProject(result.project_id))throw new Error('local_bridge_invalid_response');out.project_id=result.project_id}
  if(Object.hasOwn(result,'project_id'))identityFields++
  if(Object.hasOwn(result,'project_version')){if(!safeCount(result.project_version)||result.project_version===0)throw new Error('local_bridge_invalid_response');out.project_version=result.project_version;identityFields++}
  if(Object.hasOwn(result,'identity_digest')){if(!validDigest(result.identity_digest))throw new Error('local_bridge_invalid_response');out.identity_digest=result.identity_digest;identityFields++}
  if(result.state==='completed'?identityFields!==3:identityFields!==0)throw new Error('local_bridge_invalid_response')
  if(!Object.hasOwn(result,'error_code'))throw new Error('local_bridge_invalid_response')
  if(result.error_code!==null&&!['permission_denied','project_not_available','path_not_authorized','operation_conflict','idempotency_conflict','storage_failed','owner_shell_unavailable','owner_outcome_unknown','grant_not_active','owner_cancelled','owner_path_unavailable','project_conflict'].includes(result.error_code))throw new Error('local_bridge_invalid_response')
  const stateErrorValid=result.state==='completed'||result.state==='pending'||result.state==='leased'?result.error_code===null:
    result.state==='rejected'?['grant_not_active','owner_cancelled','owner_path_unavailable','project_conflict'].includes(result.error_code):
    result.state==='expired'?result.error_code==='owner_shell_unavailable':result.state==='unknown'&&result.error_code==='owner_outcome_unknown'
  if(!stateErrorValid)throw new Error('local_bridge_invalid_response')
  if(result.error_code!==null)out.error_code=result.error_code
  return out
}
const validDigest=value=>typeof value==='string'&&value.length===64&&/^[0-9a-f]{64}$/.test(value)
const validScheduleId=value=>typeof value==='string'&&value.length<=128&&/^[A-Za-z0-9_.:-]+$/.test(value)&&!/[\p{Cc}\p{Cs}]/u.test(value)
function ordinaryInventoryProjection(result) {
  if(result.schema_version!==1||!Array.isArray(result.projects)||result.projects.length>64||typeof result.truncated!=='boolean')throw new Error('local_bridge_invalid_response')
  const ids=new Set()
  const projects=result.projects.map(row=>{
    if(!objectValue(row)||!validShellProject(row.project_id)||ids.has(row.project_id)||!validDigest(row.identity_digest)||
       typeof row.label!=='string'||[...row.label].length>80||/[\p{Cc}\p{Cs}]/u.test(row.label))throw new Error('local_bridge_invalid_response')
    if(Object.hasOwn(row,'project_version')&&!safeCount(row.project_version)||row.project_version===0)throw new Error('local_bridge_invalid_response')
    ids.add(row.project_id);return {project_id:row.project_id,label:row.label,identity_digest:row.identity_digest,...(Object.hasOwn(row,'project_version')?{project_version:row.project_version}:{})}
  })
  const projected={schema_version:1,projects,truncated:result.truncated}
  for(const field of ['ordinary_project_create_scope_allowed','ordinary_project_create_status_scope_allowed',
    'ordinary_chat_readback_supported','ordinary_chat_readback_scope_allowed']) {
    if(Object.hasOwn(result,field)) { if(typeof result[field]!=='boolean')throw new Error('local_bridge_invalid_response'); projected[field]=result[field] }
  }
  if(Object.hasOwn(result,'ordinary_task_settings')||Object.hasOwn(result,'ordinary_task_scope_allowed')) {
    if(!ordinarySettingsValid(result.ordinary_task_settings)||typeof result.ordinary_task_scope_allowed!=='boolean')throw new Error('local_bridge_invalid_response')
    projected.ordinary_task_settings={...ordinaryFixedSettings}
    projected.ordinary_task_scope_allowed=result.ordinary_task_scope_allowed
  }
  if(Object.hasOwn(result,'ordinary_task_selected_scope_allowed')) {
    if(typeof result.ordinary_task_selected_scope_allowed!=='boolean'||result.ordinary_task_selected_scope_allowed&&projected.ordinary_task_scope_allowed!==true)
      throw new Error('local_bridge_invalid_response')
    projected.ordinary_task_selected_scope_allowed=result.ordinary_task_selected_scope_allowed
  }
  for(const [field,legacy] of [['ordinary_route_catalog',true],['ordinary_route_catalog_v2',false]]) {
    if(!Object.hasOwn(result,field))continue
    const catalog=result[field]
    const expectedScope=legacy?'configured_followup_compatible_default_only':'configured_verified_free_candidates'
    if(projected.ordinary_task_scope_allowed!==true||!objectValue(catalog)||catalog.scope!==expectedScope||
      typeof catalog.selection_available!=='boolean'||catalog.selection_available&&(projected.ordinary_task_selected_scope_allowed!==true||catalog.state!=='configured')||catalog.truncated!==false||!Array.isArray(catalog.routes)||
      !(catalog.state==='unavailable'&&catalog.routes.length===0||catalog.state==='configured'&&catalog.routes.length>=1&&catalog.routes.length<=(legacy?1:32)))throw new Error('local_bridge_invalid_response')
    const unique=new Set()
    const routes=catalog.routes.map(row=>{
      if(!objectValue(row)||![row.route_id,row.revision].every(id=>typeof id==='string'&&id.length===36&&proposalIdPattern.test(id))||
        row.route_id===row.revision||unique.has(row.route_id)||row.provider!=='openai_compatible'||row.profile_id!=='rout'||!validSelectedModel(row.model)||
        legacy&&row.model!=='qwen/qwen4-35b'||row.availability!=='configured'||row.reasoning_effort_configurable!==false)throw new Error('local_bridge_invalid_response')
      unique.add(row.route_id)
      return {route_id:row.route_id,revision:row.revision,provider:'openai_compatible',profile_id:'rout',
        model:row.model,availability:'configured',reasoning_effort_configurable:false}
    })
    projected[field]={scope:catalog.scope,selection_available:catalog.selection_available,
      state:catalog.state,truncated:false,routes}

  }
  for(const scope of ['chat_management_scope_allowed','chat_deletion_scope_allowed','ordinary_followup_scope_allowed','ordinary_followup_status_scope_allowed',
    'ordinary_selected_followup_scope_allowed','ordinary_selected_followup_status_scope_allowed']) {
    if(Object.hasOwn(result,scope)&&typeof result[scope]!=='boolean')throw new Error('local_bridge_invalid_response')
    projected[scope]=result[scope]===true
  }
  projected.ordinary_chat_readback_supported=result.ordinary_chat_readback_supported===true
  projected.ordinary_chat_readback_scope_allowed=result.ordinary_chat_readback_scope_allowed===true
  if(projected.ordinary_chat_readback_scope_allowed&&!projected.ordinary_chat_readback_supported)throw new Error('local_bridge_invalid_response')
  if(projected.ordinary_selected_followup_scope_allowed&&!projected.ordinary_selected_followup_status_scope_allowed||
    projected.ordinary_selected_followup_status_scope_allowed&&(projected.ordinary_task_scope_allowed!==true||projected.ordinary_task_selected_scope_allowed!==true))throw new Error('local_bridge_invalid_response')
  if(projected.chat_deletion_scope_allowed&&!projected.chat_management_scope_allowed||projected.ordinary_followup_scope_allowed&&!projected.ordinary_followup_status_scope_allowed||projected.ordinary_followup_status_scope_allowed&&projected.ordinary_task_scope_allowed!==true)throw new Error('local_bridge_invalid_response')
  return projected
}
const readbackTaskStates=new Set(['unbound','unknown','running','completed','partial','budget_exhausted','failed','stopped'])
const readbackGoalStates=new Set(['active','paused','blocked','budget_limited','completed','failed','cancelled'])
const readbackCriterionStates=new Set(['pending','verified','failed','blocked'])
const readbackUuid=value=>typeof value==='string'&&value.length===36&&proposalIdPattern.test(value)
const readbackText=(value,max=128)=>typeof value==='string'&&[...value].length<=max&&![...value].some(character=>/[\p{Cc}\p{Cs}]/u.test(character)&&!['\n','\r','\t'].includes(character))
const readbackToken=value=>typeof value==='string'&&value.length>0&&value.length<=128&&!/[\p{Cc}\p{Cs}]/u.test(value)
function ordinaryChatInventoryProjection(result,projectId) {
  if(!exactKeys(result,['schema_version','project_id','chats','truncated'])||result.schema_version!==1||
     result.project_id!==projectId||!Array.isArray(result.chats)||result.chats.length>64||typeof result.truncated!=='boolean')
    throw new Error('local_bridge_invalid_response')
  const ids=new Set()
  const chats=result.chats.map(row=>{
    if(!exactKeys(row,['chat_id','created_at_ms','updated_at_ms'])||!readbackUuid(row.chat_id)||ids.has(row.chat_id)||
       !safeCount(row.created_at_ms)||!safeCount(row.updated_at_ms)||row.updated_at_ms<row.created_at_ms)
      throw new Error('local_bridge_invalid_response')
    ids.add(row.chat_id)
    return {chat_id:row.chat_id,created_at_ms:row.created_at_ms,updated_at_ms:row.updated_at_ms}
  })
  return {schema_version:1,project_id:projectId,chats,truncated:result.truncated}
}
function ordinaryChatSnapshotProjection(result,projectId,chatId,taskId) {
  if(!exactKeys(result,['schema_version','project_id','chat','task_id','task_state','goals','goals_truncated'])||
     result.schema_version!==1||result.project_id!==projectId||!exactKeys(result.chat,['chat_id','created_at_ms','updated_at_ms'])||
     result.chat.chat_id!==chatId||!safeCount(result.chat.created_at_ms)||!safeCount(result.chat.updated_at_ms)||
     result.chat.updated_at_ms<result.chat.created_at_ms||result.task_id!==taskId||!readbackTaskStates.has(result.task_state)||
     !Array.isArray(result.goals)||result.goals.length>32||typeof result.goals_truncated!=='boolean')
    throw new Error('local_bridge_invalid_response')
  const goalIds=new Set()
  const goals=result.goals.map(goal=>{
    if(!exactKeys(goal,['goal_id','objective','status','criteria','progress_summary','completed_criteria','remaining_criteria','blockers','next_action','updated_at_ms','text_truncated','criteria_truncated','completed_criteria_truncated','remaining_criteria_truncated','blockers_truncated'])||
       !readbackToken(goal.goal_id)||goalIds.has(goal.goal_id)||!readbackText(goal.objective)||!readbackGoalStates.has(goal.status)||
       !readbackText(goal.progress_summary)||!Array.isArray(goal.criteria)||goal.criteria.length>6||
       !Array.isArray(goal.completed_criteria)||goal.completed_criteria.length>6||!goal.completed_criteria.every(readbackToken)||
       !Array.isArray(goal.remaining_criteria)||goal.remaining_criteria.length>6||!goal.remaining_criteria.every(readbackToken)||
       !Array.isArray(goal.blockers)||goal.blockers.length>6||!goal.blockers.every(value=>readbackText(value))||
       ![goal.text_truncated,goal.criteria_truncated,goal.completed_criteria_truncated,goal.remaining_criteria_truncated,goal.blockers_truncated].every(value=>typeof value==='boolean')||
       !(goal.next_action===null||readbackText(goal.next_action))||!safeCount(goal.updated_at_ms))
      throw new Error('local_bridge_invalid_response')
    goalIds.add(goal.goal_id)
    const criterionIds=new Set()
    const criteria=goal.criteria.map(criterion=>{
      if(!exactKeys(criterion,['criterion_id','statement','status'])||!readbackToken(criterion.criterion_id)||
         criterionIds.has(criterion.criterion_id)||!readbackText(criterion.statement)||!readbackCriterionStates.has(criterion.status))
        throw new Error('local_bridge_invalid_response')
      criterionIds.add(criterion.criterion_id)
      return {criterion_id:criterion.criterion_id,statement:criterion.statement,status:criterion.status}
    })
      return {goal_id:goal.goal_id,objective:goal.objective,status:goal.status,criteria,progress_summary:goal.progress_summary,
      completed_criteria:goal.completed_criteria,remaining_criteria:goal.remaining_criteria,blockers:goal.blockers,
      next_action:goal.next_action,updated_at_ms:goal.updated_at_ms,text_truncated:goal.text_truncated,
      criteria_truncated:goal.criteria_truncated,completed_criteria_truncated:goal.completed_criteria_truncated,
      remaining_criteria_truncated:goal.remaining_criteria_truncated,blockers_truncated:goal.blockers_truncated}
  })
  return {schema_version:1,project_id:projectId,chat:{chat_id:chatId,created_at_ms:result.chat.created_at_ms,
    updated_at_ms:result.chat.updated_at_ms},task_id:taskId,task_state:result.task_state,goals,goals_truncated:result.goals_truncated}
}
function scheduleRow(row) {
  if(!objectValue(row)||!validScheduleId(row.schedule_id)||!validScheduleId(row.definition_id)||!validDigest(row.expected_revision)||
      !safeCount(row.definition_revision)||typeof row.enabled!=='boolean'||!['daily','background'].includes(row.kind)||
      !safeCount(row.hour)||row.hour>23||!safeCount(row.minute)||row.minute>59||!Number.isSafeInteger(row.timezone_minutes)||row.timezone_minutes< -1440||row.timezone_minutes>1440||
      typeof row.last_slot_present!=='boolean')throw new Error('local_bridge_invalid_response')
  return {schedule_id:row.schedule_id,definition_id:row.definition_id,definition_revision:row.definition_revision,expected_revision:row.expected_revision,
    enabled:row.enabled,kind:row.kind,hour:row.hour,minute:row.minute,timezone_minutes:row.timezone_minutes,last_slot_present:row.last_slot_present}
}
function scheduleInventoryProjection(result,project_id) {
  if(result.schema_version!==1||result.project_id!==project_id||!Array.isArray(result.schedules)||result.schedules.length>128||!Array.isArray(result.runs)||result.runs.length>128||
     ['truncated','runs_truncated','scope_filtered'].some(field=>typeof result[field]!=='boolean'))throw new Error('local_bridge_invalid_response')
  const schedules=result.schedules.map(scheduleRow)
  if(new Set(schedules.map(row=>row.schedule_id)).size!==schedules.length)throw new Error('local_bridge_invalid_response')
  const seen=new Set()
  const runs=result.runs.map(row=>{
    if(!objectValue(row)||!validScheduleId(row.run_id)||seen.has(row.run_id)||!validScheduleId(row.definition_id)||!safeCount(row.definition_revision)||!safeCount(row.generation)||
       !['admitted','queued','running','waiting_approval','paused','completed','failed','cancelled','retry_wait','dead_letter','unknown'].includes(row.state)||
       !schedules.some(schedule=>schedule.definition_id===row.definition_id&&schedule.definition_revision===row.definition_revision))throw new Error('local_bridge_invalid_response')
    seen.add(row.run_id)
    return {run_id:row.run_id,definition_id:row.definition_id,definition_revision:row.definition_revision,generation:row.generation,state:row.state}
  })
  return {schema_version:1,project_id,schedules,runs,truncated:result.truncated,runs_truncated:result.runs_truncated,scope_filtered:result.scope_filtered}
}
function scheduleSetProjection(result,args) {
  const schedule=scheduleRow(result.schedule)
  if(result.schema_version!==1||result.project_id!==args.project_id||result.operation_id!==args.operation_id||schedule.schedule_id!==args.schedule_id||schedule.enabled!==args.enabled||
      typeof result.changed!=='boolean'||typeof result.replayed!=='boolean'||result.affects_future_firings_only!==true)throw new Error('local_bridge_invalid_response')
  return {schema_version:1,project_id:result.project_id,operation_id:result.operation_id,schedule,changed:result.changed,replayed:result.replayed,affects_future_firings_only:true}
}
let nextSignedCallAt = 0
async function usingKey(args,goal,settings,extra) {
  // The stdio dispatcher is serial. Pace actual calls, including errors,
  // before requesting a fresh challenge; never retry a mutation automatically.
  const wait = nextSignedCallAt - performance.now()
  if (wait > 0) await sleep(Math.ceil(wait))
  // Export only to the exact local CLI stdin. Never write to disk or pass argv.
  const bytes=privateKey.export({type:'pkcs8',format:'der'})
  try {
    const key=bytes.toString('hex')
    return await runCli(args,goal===undefined&&settings===undefined&&extra===undefined?key:JSON.stringify({private_key_pkcs8_hex:key,...(goal===undefined?{}:{goal}),...(settings===undefined?{}:{settings}),...(extra===undefined?{}:extra)}))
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
    reply(id,{protocolVersion:version,capabilities:{tools:{listChanged:true}},serverInfo:{name:'eva-local-assistant',version:'0.4.0'},
      instructions:'Request pairing, compare the public fingerprint in Eva, approve one project and optional proposal scope, Hive inventory, or full control. For full-control project calls provide the exact registered project_id; omit it for the old fixed-project grant. The granted scope is authoritative. Project specialist list/create/revise/pause/retire is a separate explicit permission and always targets one exact registered project. Specialist list is metadata-only; configuration never starts a model. Proposal tools submit owner-reviewable text only, not tasks. Full control also permits typed direct pause/resume of a selected Hive project, existing schedule future-firing changes, and Core-registered ordinary project metadata only. The local owner Shell may separately reserve and admit a read-only ordinary task request under full control; pending is not started. It does not expose live chat membership, writable ordinary tasks or private history. Typed UI view navigation requires full control and is acknowledged by the owner renderer; exact chat target only in the already selected project. No raw commands or approval bypass.'})
    return
  }
  if (method === 'ping') { reply(id,{}); return }
  if (!initialized) { error(id,-32002,'Initialize first'); return }
  if (method === 'tools/list') { reply(id,{tools:exposedTools()}); return }
  if (method !== 'tools/call') { error(id,-32601,'Method not found'); return }
  if (!objectValue(params) || typeof params.name !== 'string') { error(id,-32602,'Invalid tool call'); return }
  const args = params.arguments ?? {}
  const name = params.name
  if (!exposedTools().some(tool=>tool.name===name)) { error(id,-32602,'Unknown tool'); return }
  const isProposal=proposalCapabilities.includes(name)
  const selectedFollowupControl=name==='control_task_enqueue_selected'||name==='control_task_queue_status_selected'
  const followupEnqueue=name==='control_task_enqueue'||name==='control_task_enqueue_selected'
  const followupControl=selectedFollowupControl||followupEnqueue||name==='control_task_queue_status'
  const selectedSubmit=name==='control_task_submit_selected'
  const ordinaryProjectCreate=name==='ordinary_project_create'
  const ordinaryCreateStatus=name==='ordinary_create_status'
  const ordinaryChatInventory=name==='ordinary_chat_inventory'
  const ordinaryChatSnapshot=name==='ordinary_chat_snapshot'
  const ordinarySubmit=name==='control_task_submit'||selectedSubmit
  const ordinaryTask=ordinarySubmit||name==='control_task_status'
  const lifecycle=name==='hive_lifecycle'
  const projectSpecialists=name==='project_specialists'
  const globalAutonomy=name==='global_hive_autonomy'
  const updateRequest=name==='update_request'
  const updateControl=updateRequest||name==='update_receipt'
  const snapshotRequest=name==='ui_snapshot_request'
  const snapshotControl=snapshotRequest||name==='ui_snapshot_receipt'
  const uiViewRequest=name==='ui_view_request'
  const uiViewControl=uiViewRequest||name==='ui_view_receipt'
  const chatLifecycleRequest=name==='chat_lifecycle_request'
  const chatLifecycleControl=chatLifecycleRequest||name==='chat_lifecycle_receipt'
  const scheduleSet=name==='schedule_set_enabled'
  const scheduleControl=scheduleSet||name==='schedule_inventory'
  const snapshotHasNav=snapshotRequest&&objectValue(args)&&(Object.hasOwn(args,'navigation_operation_id')||Object.hasOwn(args,'view_generation'))
  const snapshotHasRegion=snapshotRequest&&objectValue(args)&&Object.hasOwn(args,'region')
  const expected=ordinaryChatInventory?['project_id']:ordinaryChatSnapshot?['project_id','chat_id','task_id']:ordinaryProjectCreate?['operation_id','project_path_intent','project_name']:ordinaryCreateStatus?['operation_id']:followupControl?['operation_id','project_id','chat_id',...(followupEnqueue?['goal']:[]),...(selectedFollowupControl?['expected_model']:[])]:chatLifecycleControl?(chatLifecycleRequest?['operation_id','project_id','chat_id','action']:['operation_id','project_id','chat_id']):name==='submit_proposal'?['proposal_id','goal']:isProposal?['proposal_id']:lifecycle?['operation_id','action']:projectSpecialists?['project_id','operation_id','action','request']:globalAutonomy?['operation_id','action','expected_settings_revision']:
    scheduleSet?['operation_id','schedule_id','expected_revision','enabled']:ordinaryTask?(ordinarySubmit?['operation_id','goal']:['operation_id']):updateRequest?['operation_id','action']:updateControl?['operation_id']:snapshotRequest?['operation_id',...(snapshotHasNav?['navigation_operation_id','view_generation']:[]),...(snapshotHasRegion?['region']:[])]:snapshotControl?['operation_id']:uiViewRequest?['operation_id','view']:uiViewControl?['operation_id']:[]
  const targeted=(isProposal || lifecycle || scheduleControl || ordinaryTask || ordinaryChatInventory || ordinaryChatSnapshot || name==='project_status') && objectValue(args) && Object.hasOwn(args,'project_id')
  if (targeted && !expected.includes('project_id')) expected.push('project_id')
  const explicitTaskSettings=ordinarySubmit&&objectValue(args)&&Object.hasOwn(args,'settings')
  if(explicitTaskSettings)expected.push('settings')
  if(uiViewRequest&&objectValue(args)&&Object.hasOwn(args,'chat_id'))expected.push('chat_id')
  if (!exactKeys(args,expected) || (targeted && !safeProjectId(args.project_id)) ||
      ((scheduleControl||lifecycle||ordinaryTask) && !targeted) ||
      ((scheduleSet||lifecycle||projectSpecialists||ordinaryTask||ordinaryProjectCreate||ordinaryCreateStatus||globalAutonomy||updateControl||snapshotControl||uiViewControl||chatLifecycleControl||followupControl) && (typeof args.operation_id!=='string'||args.operation_id.length!==36||!proposalIdPattern.test(args.operation_id))) ||
      (lifecycle&&!['pause','resume'].includes(args.action)) ||
      (projectSpecialists&&!specialistIntentValid(args)) ||
      (globalAutonomy&&(!['status','run','drain','stop'].includes(args.action)||!safeCount(args.expected_settings_revision))) ||
      (ordinaryTask&&!validShellProject(args.project_id)) ||
      ((ordinaryChatInventory||ordinaryChatSnapshot)&&!validShellProject(args.project_id)) ||
      (ordinaryChatSnapshot&&(!readbackUuid(args.chat_id)||!readbackUuid(args.task_id))) ||
      (ordinarySubmit&&!validGoal(args.goal)) ||
      (ordinaryProjectCreate&&(typeof args.project_name!=='string'||args.project_name.trim().length===0||[...args.project_name].length>120||/[\p{Cc}\p{Cs}]/u.test(args.project_name)||typeof args.project_path_intent!=='string'||args.project_path_intent.length===0||args.project_path_intent.length>1024||/[\p{Cc}\p{Cs}]/u.test(args.project_path_intent))) ||
      (selectedSubmit&&(!explicitTaskSettings||!selectedSettingsValid(args.settings))) ||
      (explicitTaskSettings&&!selectedSubmit&&!ordinarySettingsValid(args.settings)) ||
      (updateRequest&&!['status','check'].includes(args.action)) ||
      (snapshotRequest&&(snapshotHasNav?(
        (snapshotHasRegion&&args.region!=='appearance_theme_cards')||
        ![args.navigation_operation_id,args.view_generation].every(v=>typeof v==='string'&&v.length===36&&proposalIdPattern.test(v))||
        args.operation_id===args.navigation_operation_id
      ):(!snapshotHasRegion||args.region!=='app_window'))) ||
      (uiViewRequest&&!(globalViews.includes(args.view)?!Object.hasOwn(args,'chat_id'):chatViews.includes(args.view)&&validViewChatId(args.chat_id))) ||
      (followupControl&&(!validShellProject(args.project_id)||!validViewChatId(args.chat_id))) ||
      (followupEnqueue&&!validGoal(args.goal)) ||
      (selectedFollowupControl&&!validSelectedModel(args.expected_model)) ||
      (chatLifecycleControl&&(!validShellProject(args.project_id)||!validLifecycleChatId(args.chat_id))) ||
      (chatLifecycleRequest&&args.action==='delete'&&!args.chat_id.startsWith('local-assistant-chat-')) ||
      (chatLifecycleRequest&&!chatLifecycleActions.includes(args.action)) ||
      (scheduleSet&&(!validScheduleId(args.schedule_id)||!validDigest(args.expected_revision)||typeof args.enabled!=='boolean')) ||
      (isProposal && (typeof args.proposal_id!=='string' || args.proposal_id.length!==36 || !proposalIdPattern.test(args.proposal_id))) ||
      (name==='submit_proposal' && !validGoal(args.goal))) {
    error(id,-32602,'Invalid tool arguments'); return
  }
  let ordinaryProjectMutationDispatched=false
  try {
    if (name==='request_pairing') {
      const result = await runCli(['bridge','request'],publicHex)
      if (typeof result.connection_id !== 'string' || result.connection_id.length!==52 || !grantIdPattern.test(result.connection_id)
          || result.fingerprint!==fingerprint
          || !['pairing','active'].includes(result.state) || !safeCount(result.expires_at_ms)
          || result.expires_at_ms===0 || !safeCount(result.version) || result.version===0) {
        throw new Error('local_bridge_invalid_response')
      }
      if(grantId!==result.connection_id){appliedSnapshotViews.clear();snapshotOperations.clear()}
      grantId=result.connection_id
      setFollowupAvailable(false,false)
      setSelectedSeedAvailable(false);setOrdinaryCreateCapabilities({})
      setOrdinaryChatReadbackAvailable(false)
      setProjectSpecialistsAvailable(false)
      if(typeof effectiveCredentialStore.saveGrantId==='function') await effectiveCredentialStore.saveGrantId(result.connection_id)
      reply(id,resultText({connection_id:grantId,fingerprint:result.fingerprint,state:result.state,version:result.version,expires_at_ms:result.expires_at_ms}))
      return
    }
    if (!grantId) { reply(id,resultText({error:'request_pairing_first'},true)); return }
    if(globalAutonomy) {
      const result=await usingKey(['bridge','hive-autonomy',grantId,args.operation_id,args.action,String(args.expected_settings_revision)])
      reply(id,resultText(autonomyProjection(result,args)))
      return
    }
    if(projectSpecialists) {
      const payload=JSON.stringify(args.request)
      const result=await usingKey(['bridge','hive-specialists',grantId,args.operation_id,args.action,'--project',args.project_id],undefined,undefined,{payload})
      const projection=specialistProjection(result,args)
      reply(id,resultText(projection,projection.accepted!==true))
      return
    }
    if (name==='hive_inventory') {
      reply(id,resultText(inventoryProjection(await usingKey(['bridge','inventory',grantId]))))
      return
    }
    if(name==='project_inventory') {
      const inventory=ordinaryInventoryProjection(await usingKey(['bridge','project-inventory',grantId]))
      setFollowupAvailable(inventory.ordinary_followup_scope_allowed===true,inventory.ordinary_followup_status_scope_allowed===true,
        inventory.ordinary_selected_followup_scope_allowed===true,inventory.ordinary_selected_followup_status_scope_allowed===true)
      setSelectedSeedAvailable(inventory.ordinary_task_selected_scope_allowed===true&&(inventory.ordinary_route_catalog_v2??inventory.ordinary_route_catalog)?.selection_available===true)
      setOrdinaryCreateCapabilities(inventory)
      setOrdinaryChatReadbackAvailable(inventory.ordinary_chat_readback_supported===true&&inventory.ordinary_chat_readback_scope_allowed===true)
      reply(id,resultText(inventory))
      return
    }
    if(ordinaryChatInventory||ordinaryChatSnapshot) {
      const command=['bridge','ordinary-chat-readback',grantId,'--project',args.project_id,
        ordinaryChatInventory?'inventory':'snapshot',...(ordinaryChatSnapshot?['--chat',args.chat_id,'--task',args.task_id]:[])]
      const result=await usingKey(command)
      const projection=ordinaryChatInventory
        ?ordinaryChatInventoryProjection(result,args.project_id)
        :ordinaryChatSnapshotProjection(result,args.project_id,args.chat_id,args.task_id)
      reply(id,resultText(projection))
      return
    }
    if(ordinaryProjectCreate||ordinaryCreateStatus) {
      if(ordinaryProjectCreate) {
        let inventory
        try { inventory=ordinaryInventoryProjection(await usingKey(['bridge','project-inventory',grantId])) }
        catch { setOrdinaryCreateCapabilities({});reply(id,resultText({error:'ordinary_create_preflight_unavailable'},true));return }
        setOrdinaryCreateCapabilities(inventory)
        if(ordinaryProjectCreate&&!ordinaryProjectCreateAvailable){reply(id,resultText({error:'ordinary_project_create_unavailable'},true));return}
      } else if(!ordinaryCreateStatusAvailable) {
        reply(id,resultText({error:'ordinary_project_create_status_unavailable'},true));return
      }
      const command=ordinaryProjectCreate?['bridge','ordinary-project-create',grantId,args.operation_id]:['bridge','ordinary-create-status',grantId,args.operation_id]
      const payload=ordinaryProjectCreate?{schema_version:1,project_path_intent:args.project_path_intent,project_name:args.project_name}:undefined
      ordinaryProjectMutationDispatched=ordinaryProjectCreate
      const result=await usingKey(command,undefined,undefined,payload)
      const projection=ordinaryCreateProjection(result,args)
      if(ordinaryProjectCreate&&projection.state==='unknown')
        reply(id,resultText({...projection,outcome:'unconfirmed',next:'ordinary_create_status'},true))
      else reply(id,resultText(projection))
      return
    }
    if(followupControl) {
      const command=(followupEnqueue?'task-enqueue':'task-queue-status')+(selectedFollowupControl?'-selected':'')
      const result=await usingKey(['bridge',command,grantId,args.operation_id,'--project',args.project_id,'--chat',args.chat_id,
        ...(selectedFollowupControl?['--model',args.expected_model]:[])],followupEnqueue?args.goal:undefined)
      reply(id,resultText(followupProjection(result,args)))
      return
    }
    if(ordinaryTask) {
      // Legacy omitted/explicit fixed settings stay semantically identical.
      // Selected seeds require an exact current signed inventory row and an
      // additional grant scope. Core still validates and pins the selection.
      if(explicitTaskSettings) {
        let inventory
        try { inventory=ordinaryInventoryProjection(await usingKey(['bridge','project-inventory',grantId])) }
        catch { setSelectedSeedAvailable(false); reply(id,resultText({error:'task_preflight_unavailable'},true)); return }
        setSelectedSeedAvailable(inventory.ordinary_task_selected_scope_allowed===true&&(inventory.ordinary_route_catalog_v2??inventory.ordinary_route_catalog)?.selection_available===true)
        const selectedEligible=!selectedSubmit||selectedSeedAvailable&&(inventory.ordinary_route_catalog_v2??inventory.ordinary_route_catalog).routes.some(row=>
          row.route_id===args.settings.route_id&&row.revision===args.settings.revision&&
          row.provider===args.settings.provider&&row.profile_id===args.settings.profile_id&&row.model===args.settings.model)
        if(inventory.ordinary_task_scope_allowed!==true||!ordinarySettingsValid(inventory.ordinary_task_settings)||
           !inventory.projects.some(project=>project.project_id===args.project_id)||!selectedEligible) {
          reply(id,resultText({error:'task_settings_not_available'},true)); return
        }
      }
      const command=selectedSubmit?'task-submit-selected':ordinarySubmit?'task-submit':'task-status'
      const result=await usingKey(['bridge',command,grantId,args.operation_id,'--project',args.project_id],
        ordinarySubmit?args.goal:undefined,selectedSubmit?canonicalSelectedSettings(args.settings):undefined)
      reply(id,resultText(ordinaryTaskProjection(result,args)))
      return
    }
    if(updateControl) {
      const cmd=['bridge',updateRequest?'update-request':'update-receipt',grantId,args.operation_id,...(updateRequest?[args.action]:[])]
      reply(id,resultText(updateProjection(await usingKey(cmd),args)))
      return
    }
    if(snapshotControl) {
      let binding=snapshotOperations.get(args.operation_id)
      if(snapshotRequest) {
        if(binding){reply(id,resultText({error:'snapshot_use_existing_receipt',operation_id:args.operation_id,next:'ui_snapshot_receipt'},true));return}
        if(snapshotHasNav) {
          if(appliedSnapshotViews.get(args.navigation_operation_id)!==args.view_generation){
            reply(id,resultText({error:'snapshot_navigation_not_confirmed'},true));return
          }
          binding={region:'appearance_theme_cards',navigation:args.navigation_operation_id,generation:args.view_generation}
        } else {
          binding={region:'app_window',navigation:null,generation:null}
        }
        rememberBounded(snapshotOperations,args.operation_id,binding)
      }
      if(!binding){reply(id,resultText({error:'snapshot_binding_not_available'},true));return}
      const cmd=['bridge',snapshotRequest?'ui-snapshot-request':'ui-snapshot-receipt',grantId,args.operation_id,
        ...(binding.region==='app_window'?['app-window']:snapshotRequest?[binding.navigation,binding.generation]:[])]
      const receipt=await usingKey(cmd)
      reply(id,snapshotProjection(receipt,args.operation_id,binding))
      return
    }
    if(uiViewControl) {
      const cmd=['bridge',uiViewRequest?'ui-view-request':'ui-view-receipt',grantId,args.operation_id,
        ...(uiViewRequest?[args.view,...(Object.hasOwn(args,'chat_id')?['--chat',args.chat_id]:[])]:[])]
      const view=uiViewProjection(await usingKey(cmd),args)
      if(view.state==='applied'&&view.view==='settings') rememberBounded(appliedSnapshotViews,view.operation_id,view.view_generation)
      else appliedSnapshotViews.delete(view.operation_id)
      reply(id,resultText(view))
      return
    }
    if(chatLifecycleControl) {
      const cmd=['bridge',chatLifecycleRequest?'chat-lifecycle-request':'chat-lifecycle-receipt',grantId,args.operation_id,args.project_id,args.chat_id,
        ...(chatLifecycleRequest?[args.action]:[])]
      reply(id,resultText(chatLifecycleProjection(await usingKey(cmd),args)))
      return
    }
    const targetArg=targeted?['--project',args.project_id]:[]
    if(scheduleControl) {
      const cmd=scheduleSet?['bridge','schedule-set-enabled',grantId,args.operation_id,args.schedule_id,args.expected_revision,String(args.enabled),...targetArg]:['bridge','schedule-inventory',grantId,...targetArg]
      const result=await usingKey(cmd)
      reply(id,resultText(scheduleSet?scheduleSetProjection(result,args):scheduleInventoryProjection(result,args.project_id)))
      return
    }
    if (lifecycle) {
      const result=await usingKey(['bridge','hive-lifecycle',grantId,args.operation_id,args.action,...targetArg])
      reply(id,resultText(lifecycleProjection(result,args)))
      return
    }
    if (name==='project_status') {
      const projection=projectProjection(await usingKey(['bridge','status',grantId,...targetArg]),args.project_id)
      setProjectSpecialistsAvailable(projection.capabilities.includes('project_specialists'))
      reply(id,resultText(projection))
      return
    }
    // Owner-bound Core is authoritative for scope. No local optimistic state
    // or inferred project ID; each command obtains and signs a fresh challenge.
    const operation=name==='submit_proposal'?'submit-proposal':name==='get_proposal_status'?'proposal-status':'cancel-proposal'
    const result=await usingKey(['bridge',operation,grantId,args.proposal_id,...targetArg],name==='submit_proposal'?args.goal:undefined)
    reply(id,resultText(proposalProjection(result,args.proposal_id,args.project_id)))
  } catch (failure) {
    // For mutating operations the response can disappear after Core saves it.
    // Return the request identity and never auto-retry or claim rejection/commit.
    if(name==='project_inventory'){setFollowupAvailable(false,false);setSelectedSeedAvailable(false);setOrdinaryCreateCapabilities({});setOrdinaryChatReadbackAvailable(false)}
    if(name==='project_status')setProjectSpecialistsAvailable(false)
    if(name==='request_pairing'&&failure?.message==='grant_store_unavailable') {
      reply(id,resultText({error:'grant_store_unavailable',outcome:'unconfirmed'},true))
    } else if(ordinaryProjectCreate&&ordinaryProjectMutationDispatched) {
      if(failure?.message===ordinaryProjectCreateIdempotencyMarker) {
        reply(id,resultText({error:'idempotency_conflict',outcome:'request_rejected',operation_id:args.operation_id},true))
      } else {
        reply(id,resultText({error:'local_bridge_rejected_or_result_unavailable',outcome:'unconfirmed',operation_id:args.operation_id,next:'ordinary_create_status'},true))
      }
    } else if(ordinaryCreateStatus) {
      reply(id,resultText({error:'local_bridge_status_unavailable',outcome:'unconfirmed',operation_id:args.operation_id,next:'ordinary_create_status'},true))
    } else if(followupControl) {
      const code=coreFollowupCode(failure?.message)??(stableGrantErrors.has(failure?.message)?failure.message:null)
      const identity={project_id:args.project_id,chat_id:args.chat_id,operation_id:args.operation_id,...(selectedFollowupControl?{expected_model:args.expected_model}:{})}
      if(followupEnqueue) {
        // This request may be rejected while an older immutable operation exists.
        // Storage/transport uncertainty never proves that no row was committed.
        const outcome=code&&!ambiguousFollowupErrors.has(code)?'request_rejected':'unconfirmed'
        reply(id,resultText({error:code??'local_bridge_rejected_or_result_unavailable',outcome,...identity,
          operation_state:'unconfirmed',next:selectedFollowupControl?'control_task_queue_status_selected':'control_task_queue_status'},true))
      } else {
        const outcome=code==='task_request_not_available'?'not_available':code&&!ambiguousFollowupErrors.has(code)?'request_rejected':'unconfirmed'
        reply(id,resultText({error:code??'local_bridge_rejected_or_unavailable',outcome,...identity},true))
      }
    } else if(globalAutonomy) {
      const code=coreAutonomyCode(failure?.message)??(stableGrantErrors.has(failure?.message)?failure.message:null)
      const ambiguous=code==='storage_failed'&&args.action!=='status'
      reply(id,resultText({error:code??'local_bridge_rejected_or_unavailable',
        ...(code&&!ambiguous?{outcome:'request_rejected'}:{outcome:'unconfirmed'}),operation_id:args.operation_id,
        action:args.action,...(args.action==='status'?{}:{expected_settings_revision:args.expected_settings_revision,
          next:'global_hive_autonomy'})},true))
    } else if(ordinarySubmit) {
      reply(id,resultText({error:'local_bridge_rejected_or_result_unavailable',outcome:'unconfirmed',operation_id:args.operation_id,project_id:args.project_id,next:'control_task_status'},true))
    } else if(updateRequest) {
      reply(id,resultText({error:'local_bridge_rejected_or_result_unavailable',outcome:'unconfirmed',operation_id:args.operation_id,action:args.action,next:'update_receipt'},true))
    } else if(snapshotRequest) {
      reply(id,resultText({error:'local_bridge_rejected_or_result_unavailable',outcome:'unconfirmed',operation_id:args.operation_id,next:'ui_snapshot_receipt'},true))
    } else if(uiViewRequest) {
      reply(id,resultText({error:'local_bridge_rejected_or_result_unavailable',outcome:'unconfirmed',operation_id:args.operation_id,view:args.view,
        chat_id:args.chat_id??null,next:'ui_view_receipt'},true))
    } else if(chatLifecycleRequest) {
      reply(id,resultText({error:'local_bridge_rejected_or_result_unavailable',outcome:'unconfirmed',operation_id:args.operation_id,
        project_id:args.project_id,chat_id:args.chat_id,action:args.action,next:'chat_lifecycle_receipt'},true))
    } else if(scheduleSet) {
      reply(id,resultText({error:'local_bridge_rejected_or_result_unavailable',outcome:'unconfirmed',operation_id:args.operation_id,project_id:args.project_id,next:'schedule_inventory'},true))
    } else if (lifecycle) {
      reply(id,resultText({error:'local_bridge_rejected_or_result_unavailable',outcome:'unconfirmed',operation_id:args.operation_id,project_id:args.project_id,action:args.action,next:'project_status'},true))
    } else if (projectSpecialists) {
      reply(id,resultText({error:'local_bridge_rejected_or_result_unavailable',outcome:args.action==='list'?'request_rejected':'unconfirmed',
        operation_id:args.operation_id,project_id:args.project_id,action:args.action,next:'project_specialists'},true))
    } else if (name==='submit_proposal' || name==='cancel_proposal') {
      reply(id,resultText({error:'local_bridge_rejected_or_result_unavailable',outcome:'unconfirmed',proposal_id:args.proposal_id,...(targeted?{project_id:args.project_id}:{}),next:'get_proposal_status'},true))
    } else {
      const code=stableGrantErrors.has(failure?.message)?failure.message:null
      reply(id,resultText({error:code??'local_bridge_rejected_or_unavailable',...(code?{outcome:'request_rejected'}:{})},true))
    }
  }
}

let pending=Buffer.alloc(0)
for await (const chunk of input) {
  if (pending.length+chunk.length>MAX_LINE*2) {
    diagnostics.write('MCP request exceeds the bounded transport.\n'); return
  }
  pending=Buffer.concat([pending,chunk])
  let index
  while ((index=pending.indexOf(10))>=0) {
    if (index>MAX_LINE) { diagnostics.write('MCP line too large.\n'); return }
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
  if (pending.length>MAX_LINE) { diagnostics.write('MCP line too large.\n'); return }
}
}

async function main() {
  if (process.argv.length !== 4) {
    process.stderr.write('Usage: node local-assistant-mcp.mjs <absolute path to installed eva.exe> <client profile UUID v4>\n')
    process.exitCode = 2
    return
  }
  try { await runMcpAdapter({ executable: process.argv[2], profileId: process.argv[3] }) }
  catch (failure) {
    if (failure?.message === 'eva_cli_unavailable') process.stderr.write('Eva CLI is unavailable.\n')
    else if (failure?.message === 'adapter_configuration_invalid') process.stderr.write('Invalid MCP client profile. Use a unique lowercase UUID v4.\n')
    else if (failure?.message === 'grant_store_unavailable') process.stderr.write('Saved MCP grant metadata is unavailable. Check Windows Credential Manager, then restart.\n')
    else process.stderr.write('Secure local identity unavailable. Check Windows Credential Manager, then restart and request pairing again.\n')
    process.exitCode = 2
  }
}

if (process.argv[1] && pathToFileURL(resolve(process.argv[1])).href === import.meta.url) await main()
