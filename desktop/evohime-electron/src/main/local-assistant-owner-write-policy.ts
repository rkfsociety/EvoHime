import { randomUUID } from 'node:crypto'
import { basename } from 'node:path'
import { dialog } from 'electron'
import type { CorePipeClient } from './ipc/pipe-client'
import type { SourceWritePolicySnapshot } from './workspace-store'

export interface OwnerWritePolicyReceipt {
  readonly project_id:string;readonly project_version:number;readonly identity_digest:string
  readonly owner_policy_epoch:number;readonly owner_policy_lineage:string;readonly owner_policy_digest:string
  readonly permission_mode:'full';readonly policy_revision:number;readonly write_revision:number
}
export interface OwnerWriteTarget {
  readonly connectionId:string;readonly grantRevision:number;readonly projectId:string
  readonly projectVersion:number;readonly identityDigest:string
}
type Reply={request_id:string;accepted:boolean;result?:unknown}
interface Challenge {readonly challenge:string;readonly fingerprint:string;readonly expected_write_revision:number;
  readonly expected_policy_revision:number;readonly challenge_expires_at_ms:number}
const UUID=/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{12}$/
const DIGEST=/^[0-9a-f]{64}$/
const fingerprints=new Map<string,string>()
function object(value:unknown):Record<string,unknown>|null {
  return typeof value==='object'&&value!==null&&!Array.isArray(value)?value as Record<string,unknown>:null
}
function positive(value:unknown):value is number{return typeof value==='number'&&Number.isSafeInteger(value)&&value>0}
function request(client:CorePipeClient,operation:string,id:string,revision:number,payload:unknown,generation:string,timeoutMs=5000):Promise<Reply|null> {
  if(!generation||client.ownerSessionGeneration!==generation||!client.state.capabilities.includes('ordinary_chat_owner_write_policy_v1'))return Promise.resolve(null)
  const requestId=randomUUID()
  return new Promise(resolve=>{
    let done=false
    const finish=(value:Reply|null)=>{if(done)return;done=true;clearTimeout(timer);client.removeListener('owner-effect-result',receive);resolve(value)}
    const receive=(event:string)=>{
      if(client.ownerSessionGeneration!==generation||event.length>16_384)return
      try{const reply=object(JSON.parse(event));if(reply?.request_id===requestId&&typeof reply.accepted==='boolean')finish(reply as unknown as Reply)}catch{}
    }
    const timer=setTimeout(()=>finish(null),timeoutMs)
    client.on('owner-effect-result',receive)
    if(client.ownerSessionGeneration!==generation||!client.sendConnectedOnly({requestId,remoteConversationChannels:{
      schemaVersion:1,operation,connectionId:id,expectedVersion:revision,idempotencyKey:requestId,
      payload:Buffer.from(JSON.stringify(payload),'utf8')
    }}))finish(null)
  })
}

/** Materializes a Core-owned, CAS-bound Full receipt while the caller holds
 * the existing registered membership/source policy lock. No tool effect is
 * authorized here; Core still checks every effect lease and terminal receipt. */
export async function ensureOwnerWritePolicyReceipt(client:CorePipeClient,target:OwnerWriteTarget,
  initialPolicy:SourceWritePolicySnapshot|undefined,path:string,generation:string,
  mintPolicy:()=>SourceWritePolicySnapshot|undefined,admissionDeadline:number):Promise<OwnerWritePolicyReceipt|null> {
  let policy=initialPolicy
  const validPolicy=(p:SourceWritePolicySnapshot):boolean=>p.permissionMode==='full'&&p.projectId===target.projectId&&p.projectVersion===target.projectVersion
    &&p.identityDigest===target.identityDigest&&DIGEST.test(p.ownerPolicyDigest)&&UUID.test(p.ownerPolicyLineage)&&positive(p.ownerPolicyEpoch)
  const live=()=>client.ownerSessionGeneration===generation&&Date.now()<admissionDeadline
  if(!live()||(policy&&!validPolicy(policy)))return null
  const cacheKey=target.connectionId+'\0'+target.projectId
  let fingerprint=fingerprints.get(cacheKey)
  let challenge:Challenge|null=null
  const prepare=async():Promise<Challenge|null>=>{
    const reply=await request(client,'local_bridge.owner_write_prepare',target.connectionId,target.grantRevision,
      {project_id:target.projectId},generation)
    const p=object(reply?.result)
    if(!reply?.accepted||!p||p.schema_version!==1||typeof p.challenge!=='string'||!UUID.test(p.challenge)
      ||typeof p.fingerprint!=='string'||!p.fingerprint||p.fingerprint.length>256||p.connection_id!==target.connectionId
      ||p.parent_revision!==target.grantRevision||p.project_id!==target.projectId||p.project_version!==target.projectVersion
      ||p.identity_digest!==target.identityDigest||p.scope!=='primary-root:write,edit'
      ||!Number.isSafeInteger(p.expected_write_revision)||(p.expected_write_revision as number)<0
      ||!Number.isSafeInteger(p.expected_policy_revision)||(p.expected_policy_revision as number)<0
      ||typeof p.challenge_expires_at_ms!=='number'||p.challenge_expires_at_ms<=Date.now())return null
    return {challenge:p.challenge,fingerprint:p.fingerprint,expected_write_revision:p.expected_write_revision as number,
      expected_policy_revision:p.expected_policy_revision as number,challenge_expires_at_ms:p.challenge_expires_at_ms}
  }
  if(!fingerprint){challenge=await prepare();if(!challenge)return null;fingerprint=challenge.fingerprint;fingerprints.set(cacheKey,fingerprint)}
  const inspect=async()=>request(client,'local_bridge.owner_write_inspect',target.connectionId,0,
    {fingerprint,project_id:target.projectId},generation)
  let reply=await inspect(),value=object(reply?.result)
  if(!reply?.accepted||!value||value.schema_version!==1||value.connection_id!==target.connectionId||value.project_id!==target.projectId)return null
  if(value.state!=='recorded'||!policy) {
    if(!challenge||challenge.challenge_expires_at_ms<=Date.now())challenge=await prepare()
    if(!challenge||challenge.fingerprint!==fingerprint||challenge.challenge_expires_at_ms<=Date.now())return null
    const consent=await dialog.showMessageBox({type:'warning',buttons:['Cancel','Allow this project scope'],defaultId:0,cancelId:0,
      title:'Allow project file changes?',message:`Allow this signed assistant task to write or edit files in “${basename(path)}”?`,
      detail:`Signed owner: ${fingerprint}\nScope: Full primary project root write/edit. Core will still check each exact file operation.`})
    if(consent.response!==1||!live()||challenge.challenge_expires_at_ms<=Date.now())return null
    // Only explicit native consent may mint a fresh WorkspaceStore stamp.
    if(!policy)policy=mintPolicy()
    if(!policy||!validPolicy(policy)||!live())return null
    const committed=await request(client,'local_bridge.owner_write_commit',target.connectionId,target.grantRevision,{
      challenge:challenge.challenge,fingerprint,expected_write_revision:challenge.expected_write_revision,
      expected_policy_revision:challenge.expected_policy_revision,explicit_consent:true,
      policy:{project_id:policy.projectId,project_version:policy.projectVersion,identity_digest:policy.identityDigest,
        owner_policy_epoch:policy.ownerPolicyEpoch,owner_policy_lineage:policy.ownerPolicyLineage,
        owner_policy_digest:policy.ownerPolicyDigest,permission_mode:'full'}
    },generation)
    const committedValue=object(committed?.result)
    if(!committed?.accepted||!committedValue||committedValue.schema_version!==1||committedValue.state!=='recorded'
      ||committedValue.connection_id!==target.connectionId||committedValue.project_id!==target.projectId)return null
    reply=await inspect();value=object(reply?.result)
  }
  if(!policy||!live()||!reply?.accepted||!value||value.schema_version!==1||value.state!=='recorded'||value.connection_id!==target.connectionId
    ||value.project_id!==target.projectId||value.project_version!==target.projectVersion||value.identity_digest!==target.identityDigest
    ||value.owner_policy_epoch!==policy.ownerPolicyEpoch||value.owner_policy_lineage!==policy.ownerPolicyLineage
    ||value.owner_policy_digest!==policy.ownerPolicyDigest||value.permission_mode!=='full'
    ||!positive(value.policy_revision)||!positive(value.write_revision)
    ||client.ownerSessionGeneration!==generation)return null
  return {project_id:target.projectId,project_version:target.projectVersion,identity_digest:target.identityDigest,
    owner_policy_epoch:policy.ownerPolicyEpoch,owner_policy_lineage:policy.ownerPolicyLineage,owner_policy_digest:policy.ownerPolicyDigest,
    permission_mode:'full',policy_revision:value.policy_revision,write_revision:value.write_revision}
}
