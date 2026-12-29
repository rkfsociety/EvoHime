import { randomUUID } from 'node:crypto'
import { parseSpecialistReply, serializeSpecialistRequest, type SpecialistRequest, type SpecialistReply } from '@shared/hive-project-specialists'
import type { ShellState } from '@shared/api'
import type { CorePipeClient } from './ipc/pipe-client'

/** One authenticated Shell request: no queued replay, no generic event or log. */
export function requestHiveProjectSpecialists(client:CorePipeClient, request:SpecialistRequest):Promise<SpecialistReply>{
  const uncertain:SpecialistReply={accepted:false,error_code:'specialist_transport_unknown'}
  const body=serializeSpecialistRequest(request)
  if(Buffer.byteLength(body,'utf8')>32*1024)return Promise.resolve({accepted:false,error_code:'invalid_specialist_request'})
  if(client.state.connection!=='connected')return Promise.resolve(uncertain)
  const requestId=randomUUID()
  return new Promise(resolve=>{
    let done=false
    const finish=(value:SpecialistReply)=>{
      if(done)return
      done=true
      clearTimeout(timer)
      client.off('project-specialists-result',receive)
      client.off('state',onState)
      resolve(value)
    }
    const receive=(payload:string)=>{
      if(client.state.connection!=='connected'||Buffer.byteLength(payload,'utf8')>512*1024)return
      try{
        const result=parseSpecialistReply(JSON.parse(payload),requestId,request)
        if(result)finish(result)
      }catch{ /* malformed/unrelated payload is never logged or a receipt */ }
    }
    const onState=(state:ShellState)=>{if(state.connection!=='connected')finish(uncertain)}
    const timer=setTimeout(()=>finish(uncertain),15_000)
    timer.unref?.()
    client.on('project-specialists-result',receive)
    client.on('state',onState)
    if(!client.sendConnectedOnly({requestId,setHiveSetting:{schemaVersion:1,requestId,key:'project_specialists',value:body}}))finish(uncertain)
  })
}
