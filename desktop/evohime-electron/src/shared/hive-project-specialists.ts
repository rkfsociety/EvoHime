/** Private, owner-shell-only Project Specialists DTO. No instruction in list or save receipt. */
export type SpecialistState = 'active' | 'paused' | 'archived'
export type SpecialistRoute = { readonly backend:'model_gateway'|'codex_cli'; readonly route_ref:string; readonly provider:string|null; readonly provider_profile:string|null }
export type SpecialistModelPolicy = {readonly kind:'inherit'} | {readonly kind:'pinned';readonly route:SpecialistRoute;
  readonly model:{readonly kind:'inherit'}|{readonly kind:'pinned';readonly model:string};
  readonly reasoning_effort:{readonly kind:'inherit'}|{readonly kind:'pinned';readonly effort:string}}
export type SpecialistRevision = {readonly revision:number; readonly hash:string}
export type SpecialistExpected = {readonly binding_revision:number; readonly agent:SpecialistRevision; readonly profile:SpecialistRevision}
export type SpecialistDraft = {readonly display_name:string;readonly role_slug:string;readonly priority:number;readonly state:SpecialistState;readonly instruction:string;readonly model_policy:SpecialistModelPolicy}
export type SpecialistMembership = {readonly schema_version:1;readonly project_id:string;readonly project_binding_digest:string;readonly specialist_id:string;
  readonly binding_revision:number;readonly agent_revision:number;readonly agent_hash:string;readonly profile_id:string;readonly profile_revision:number;readonly profile_hash:string;
  readonly role_slug:string;readonly priority:number;readonly state:SpecialistState;readonly model_policy:SpecialistModelPolicy}
export type SpecialistAssignmentState = null|'reserved'|'running'|'unknown'
export type SpecialistAssignmentBlockReason = null|'assignment_reserved'|'assignment_execution_not_confirmed_stopped'|'assignment_unknown_recovery_required'
export type SpecialistMetadata = {readonly membership:SpecialistMembership;readonly display_name:string;readonly requested_tools:readonly string[];
  readonly assignment_state:SpecialistAssignmentState;readonly assignment_block_reason:SpecialistAssignmentBlockReason}
export type SpecialistRouteChoice = {readonly settings:{readonly route:SpecialistRoute;readonly model:string;readonly reasoning_effort:string|null};readonly selectable:boolean;readonly unsupported_reason:string|null}
export type InheritedRuntimeUnavailableReason = null|'specialist_backend_or_route_unavailable'|'specialist_route_not_configured'|'specialist_reasoning_unavailable'
export type SpecialistPage = {readonly inherited_runtime_unavailable_reason:InheritedRuntimeUnavailableReason;readonly project_binding_digest:string;readonly rows:readonly SpecialistMetadata[];readonly next_after:string|null;readonly configured_routes:readonly SpecialistRouteChoice[]}
export type SpecialistEdit = {readonly metadata:SpecialistMetadata;readonly instruction:string}
export type SpecialistReceipt = {readonly operation_id:string;readonly project_id:string;readonly project_binding_digest:string;readonly specialist_id:string;readonly binding_revision:number;
  readonly agent:SpecialistRevision;readonly profile_id:string;readonly profile:SpecialistRevision;readonly state:SpecialistState;readonly committed_at_ms:number}
export type SpecialistRequest =
  | {readonly operation:'list';readonly project_id:string;readonly after:string|null;readonly limit:number}
  | {readonly operation:'get';readonly project_id:string;readonly expected_binding_digest:string;readonly specialist_id:string}
  | {readonly operation:'save';readonly project_id:string;readonly expected_binding_digest:string;readonly operation_id:string;readonly requested_at_ms:number;
    readonly specialist_id:string|null;readonly expected:SpecialistExpected|null;readonly draft:SpecialistDraft}
export type SpecialistSaveRequest = Extract<SpecialistRequest,{operation:'save'}>
export const SPECIALIST_ERRORS = ['unauthorized','invalid_project_binding','project_unavailable','project_identity_unavailable','project_binding_changed','project_not_registered',
  'invalid_project_settings','invalid_specialist_request','invalid_specialist_page','invalid_specialist_agent','invalid_specialist_instruction','invalid_specialist_model_policy',
  'specialist_not_found','specialist_integrity_mismatch','specialist_revision_conflict','specialist_operation_conflict','specialist_storage_unavailable',
  'specialist_project_read_denied','specialist_assignment_busy_or_unknown','specialist_assignment_conflict','specialist_route_not_configured','specialist_model_or_effort_not_configured','specialist_backend_or_route_unavailable','specialist_reasoning_unavailable'] as const
export type SpecialistError = typeof SPECIALIST_ERRORS[number] | 'specialist_transport_unknown' | 'specialist_protocol_error'
export type SpecialistReply = {readonly accepted:false;readonly error_code:SpecialistError} |
  {readonly accepted:true;readonly result:{readonly kind:'list';readonly page:SpecialistPage}|{readonly kind:'get';readonly specialist:SpecialistEdit}|{readonly kind:'save';readonly receipt:SpecialistReceipt}}
type Obj = Record<string,unknown>
const obj=(x:unknown):Obj|null=>typeof x==='object'&&x!==null&&!Array.isArray(x)?x as Obj:null
const keys=(x:Obj,k:readonly string[]):boolean=>Object.keys(x).length===k.length&&k.every(a=>Object.prototype.hasOwnProperty.call(x,a))
const id=(x:unknown):x is string=>typeof x==='string'&&/^[A-Za-z0-9][A-Za-z0-9_.:-]{0,127}$/.test(x)
const digest=(x:unknown):x is string=>typeof x==='string'&&/^[a-f0-9]{64}$/.test(x)
const uuid=(x:unknown):x is string=>typeof x==='string'&&/^[a-f0-9]{8}-[a-f0-9]{4}-4[a-f0-9]{3}-[89ab][a-f0-9]{3}-[a-f0-9]{12}$/.test(x)
const int=(x:unknown,min:number,max=Number.MAX_SAFE_INTEGER):x is number=>typeof x==='number'&&Number.isSafeInteger(x)&&x>=min&&x<=max
const text=(x:unknown,max:number,multi=false):x is string=>typeof x==='string'&&x.trim().length>0&&new TextEncoder().encode(x).length<=max
  &&!(multi?/[\x00-\x08\x0b\x0c\x0e-\x1f\x7f-\x9f]/:/[\x00-\x1f\x7f-\x9f]/).test(x)
const role=(x:unknown):x is string=>typeof x==='string'&&/^[a-z0-9](?:[a-z0-9-]{0,62}[a-z0-9])?$/.test(x)
const state=(x:unknown):x is SpecialistState=>x==='active'||x==='paused'||x==='archived'
const route=(x:unknown):x is SpecialistRoute=>{const r=obj(x);return !!r&&keys(r,['backend','route_ref','provider','provider_profile'])
  &&(r.backend==='model_gateway'||r.backend==='codex_cli')&&id(r.route_ref)&&(r.provider===null||id(r.provider))&&(r.provider_profile===null||id(r.provider_profile))}
const pin=(x:unknown):x is SpecialistRevision=>{const r=obj(x);return !!r&&keys(r,['revision','hash'])&&int(r.revision,1)&&digest(r.hash)}
const expected=(x:unknown):x is SpecialistExpected=>{const r=obj(x);return !!r&&keys(r,['binding_revision','agent','profile'])&&int(r.binding_revision,1)&&pin(r.agent)&&pin(r.profile)}
const modelChoice=(x:unknown,field:'model'|'effort'):boolean=>{const r=obj(x);return !!r&&(r.kind==='inherit'&&keys(r,['kind'])||r.kind==='pinned'&&keys(r,['kind',field])&&text(r[field],field==='model'?256:64))}
export function validSpecialistPolicy(x:unknown):x is SpecialistModelPolicy{const r=obj(x);return !!r&&(r.kind==='inherit'&&keys(r,['kind'])||r.kind==='pinned'&&keys(r,['kind','route','model','reasoning_effort'])&&route(r.route)&&modelChoice(r.model,'model')&&modelChoice(r.reasoning_effort,'effort'))}
export function validSpecialistDraft(x:unknown):x is SpecialistDraft{const r=obj(x);return !!r&&keys(r,['display_name','role_slug','priority','state','instruction','model_policy'])&&text(r.display_name,128)&&role(r.role_slug)&&int(r.priority,1,100)&&state(r.state)&&text(r.instruction,8192,true)&&validSpecialistPolicy(r.model_policy)}
export function validateSpecialistRequest(x:unknown):SpecialistRequest|null{
  const r=obj(x);if(!r||!id(r.project_id))return null
  if(r.operation==='list'&&keys(r,['operation','project_id','after','limit'])&&(r.after===null||id(r.after))&&int(r.limit,1,32))return r as unknown as SpecialistRequest
  if(r.operation==='get'&&keys(r,['operation','project_id','expected_binding_digest','specialist_id'])&&digest(r.expected_binding_digest)&&id(r.specialist_id))return r as unknown as SpecialistRequest
  if(r.operation==='save'&&keys(r,['operation','project_id','expected_binding_digest','operation_id','requested_at_ms','specialist_id','expected','draft'])
    &&digest(r.expected_binding_digest)&&uuid(r.operation_id)&&int(r.requested_at_ms,0)&&((r.specialist_id===null&&r.expected===null)||(id(r.specialist_id)&&expected(r.expected)))
    &&validSpecialistDraft(r.draft))return r as unknown as SpecialistRequest
  return null
}
function assignmentMetadata(x:Obj):boolean {
  return x.assignment_state===null&&x.assignment_block_reason===null
    ||x.assignment_state==='reserved'&&x.assignment_block_reason==='assignment_reserved'
    ||x.assignment_state==='running'&&x.assignment_block_reason==='assignment_execution_not_confirmed_stopped'
    ||x.assignment_state==='unknown'&&x.assignment_block_reason==='assignment_unknown_recovery_required'
}
export function specialistEditable(row:SpecialistMetadata):boolean {
  return row.assignment_state===null&&row.assignment_block_reason===null
}
function metadata(x:unknown,project:string,binding:string):x is SpecialistMetadata {
  const r=obj(x),m=obj(r?.membership)
  // Strict list/get metadata keys prevent even an accidental instruction field.
  return !!r&&!!m&&keys(r,['membership','display_name','requested_tools','assignment_state','assignment_block_reason'])&&assignmentMetadata(r)&&keys(m,['schema_version','project_id','project_binding_digest','specialist_id','binding_revision','agent_revision','agent_hash','profile_id','profile_revision','profile_hash','role_slug','priority','state','model_policy'])
    &&m.schema_version===1&&m.project_id===project&&m.project_binding_digest===binding&&id(m.specialist_id)&&int(m.binding_revision,1)&&int(m.agent_revision,1)
    &&digest(m.agent_hash)&&id(m.profile_id)&&int(m.profile_revision,1)&&digest(m.profile_hash)&&role(m.role_slug)&&int(m.priority,1,100)&&state(m.state)
    &&validSpecialistPolicy(m.model_policy)&&text(r.display_name,128)&&Array.isArray(r.requested_tools)&&r.requested_tools.length<=128&&r.requested_tools.every(id)
}
function choice(x:unknown):x is SpecialistRouteChoice {
  const r=obj(x),s=obj(r?.settings)
  return !!r&&!!s&&keys(r,['settings','selectable','unsupported_reason'])&&keys(s,['route','model','reasoning_effort'])&&route(s.route)
    &&text(s.model,256)&&(s.reasoning_effort===null||text(s.reasoning_effort,64))&&typeof r.selectable==='boolean'
    &&(r.selectable?r.unsupported_reason===null:typeof r.unsupported_reason==='string'&&(SPECIALIST_ERRORS as readonly string[]).includes(r.unsupported_reason))
}
export function parseSpecialistReply(raw:unknown,requestId:string,request:SpecialistRequest):SpecialistReply|null{
  const r=obj(raw);if(!r||r.request_id!==requestId)return null
  const invalid:SpecialistReply={accepted:false,error_code:'specialist_protocol_error'}
  if(r.accepted===false&&keys(r,['request_id','accepted','error_code'])&&typeof r.error_code==='string'&&(SPECIALIST_ERRORS as readonly string[]).includes(r.error_code))return {accepted:false,error_code:r.error_code as SpecialistError}
  const result=obj(r.result);if(r.accepted!==true||!keys(r,['request_id','accepted','result'])||!result||result.kind!==request.operation)return invalid
  if(request.operation==='list'){
    const p=obj(result.page);if(!keys(result,['kind','page'])||!p||!keys(p,['project_binding_digest','rows','next_after','configured_routes','inherited_runtime_unavailable_reason'])||!digest(p.project_binding_digest)
      ||!Array.isArray(p.rows)||p.rows.length>request.limit||!p.rows.every(x=>metadata(x,request.project_id,p.project_binding_digest as string))
      ||!(p.next_after===null||id(p.next_after))||!Array.isArray(p.configured_routes)||p.configured_routes.length>16||!p.configured_routes.every(choice)
      ||!(p.inherited_runtime_unavailable_reason===null||p.inherited_runtime_unavailable_reason==='specialist_backend_or_route_unavailable'||p.inherited_runtime_unavailable_reason==='specialist_route_not_configured'||p.inherited_runtime_unavailable_reason==='specialist_reasoning_unavailable'))return invalid
    const rows=p.rows as SpecialistMetadata[]
    if(new Set(rows.map(x=>x.membership.specialist_id)).size!==rows.length||rows.some(x=>request.after!==null&&x.membership.specialist_id<=request.after)
      ||p.next_after!==null&&p.next_after!==rows.at(-1)?.membership.specialist_id)return invalid
  }else if(request.operation==='get'){
    const e=obj(result.specialist);if(!keys(result,['kind','specialist'])||!e||!keys(e,['metadata','instruction'])||!metadata(e.metadata,request.project_id,request.expected_binding_digest)
      ||e.metadata.membership.specialist_id!==request.specialist_id||!text(e.instruction,8192,true))return invalid
  }else{
    const v=obj(result.receipt);if(!keys(result,['kind','receipt'])||!v||!keys(v,['operation_id','project_id','project_binding_digest','specialist_id','binding_revision','agent','profile_id','profile','state','committed_at_ms'])
      ||v.operation_id!==request.operation_id||v.project_id!==request.project_id||v.project_binding_digest!==request.expected_binding_digest||!id(v.specialist_id)
      ||request.specialist_id!==null&&v.specialist_id!==request.specialist_id||v.binding_revision!==(request.expected?.binding_revision??0)+1
      ||!pin(v.agent)||!id(v.profile_id)||!pin(v.profile)||v.state!==request.draft.state||!int(v.committed_at_ms,0)
      ||!specialistReceiptMatches(request,v as unknown as SpecialistReceipt,null))return invalid
  }
  return {accepted:true,result:result as unknown as Extract<SpecialistReply,{accepted:true}>['result']}
}
/** Exact mutation identity and adjacent revisions; renderer supplies existing profile identity. */
export function specialistReceiptMatches(request:SpecialistSaveRequest,receipt:SpecialistReceipt,existingProfileId:string|null):boolean {
  if(receipt.operation_id!==request.operation_id||receipt.project_id!==request.project_id||receipt.project_binding_digest!==request.expected_binding_digest||receipt.state!==request.draft.state)return false
  if(!request.expected)return receipt.specialist_id===`specialist-${request.operation_id}`&&receipt.profile_id===`specialist-profile-${request.operation_id}`&&receipt.binding_revision===1&&receipt.agent.revision===1&&receipt.profile.revision===1
  const old=request.expected
  return receipt.specialist_id===request.specialist_id&&(existingProfileId===null||receipt.profile_id===existingProfileId)&&receipt.binding_revision===old.binding_revision+1
    &&receipt.agent.revision===old.agent.revision+1&&(receipt.profile.revision===old.profile.revision+1||(receipt.profile.revision===old.profile.revision&&receipt.profile.hash===old.profile.hash))
}
export function expectedSpecialist(m:SpecialistMembership):SpecialistExpected{
  return {binding_revision:m.binding_revision,agent:{revision:m.agent_revision,hash:m.agent_hash},profile:{revision:m.profile_revision,hash:m.profile_hash}}
}
export function draftFromSpecialist(e:SpecialistEdit):SpecialistDraft{
  const m=e.metadata.membership
  return {display_name:e.metadata.display_name,role_slug:m.role_slug,priority:m.priority,state:m.state,instruction:e.instruction,model_policy:m.model_policy}
}

/** Stable wire bytes: exact owner receipt lookup hashes the raw JSON request.
 * Reconstruct only allowed fields in a fixed order; an unchanged retry keeps
 * operation_id, requested_at_ms, expected pins and the entire draft identical.
 */
export function serializeSpecialistRequest(r:SpecialistRequest):string{
  if(r.operation==='list')return JSON.stringify({operation:r.operation,project_id:r.project_id,after:r.after,limit:r.limit})
  if(r.operation==='get')return JSON.stringify({operation:r.operation,project_id:r.project_id,expected_binding_digest:r.expected_binding_digest,specialist_id:r.specialist_id})
  const d=r.draft,p=d.model_policy
  const model_policy=p.kind==='inherit'?{kind:p.kind}:{kind:p.kind,route:{backend:p.route.backend,route_ref:p.route.route_ref,provider:p.route.provider,provider_profile:p.route.provider_profile},
    model:p.model.kind==='inherit'?{kind:p.model.kind}:{kind:p.model.kind,model:p.model.model},
    reasoning_effort:p.reasoning_effort.kind==='inherit'?{kind:p.reasoning_effort.kind}:{kind:p.reasoning_effort.kind,effort:p.reasoning_effort.effort}}
  const e=r.expected
  const expected=e===null?null:{binding_revision:e.binding_revision,agent:{revision:e.agent.revision,hash:e.agent.hash},profile:{revision:e.profile.revision,hash:e.profile.hash}}
  return JSON.stringify({operation:r.operation,project_id:r.project_id,expected_binding_digest:r.expected_binding_digest,operation_id:r.operation_id,
    requested_at_ms:r.requested_at_ms,specialist_id:r.specialist_id,expected,draft:{display_name:d.display_name,role_slug:d.role_slug,
      priority:d.priority,state:d.state,instruction:d.instruction,model_policy}})
}
