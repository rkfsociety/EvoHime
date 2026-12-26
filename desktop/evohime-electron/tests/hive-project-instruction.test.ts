import { describe, expect, it } from 'vitest'
import { parseHiveInstructionResult, validateHiveProjectInstructionRequest } from '../src/main/hive-project-instruction'

describe('Hive project instruction boundary',()=>{
  it('validates UTF-8 bytes, exact registered identifier request and revision',()=>{
    const base={operation:'save',projectId:'project-alfa',text:'я'.repeat(4096),expectedRevision:0,expectedBindingDigest:'a'.repeat(64)}
    expect(validateHiveProjectInstructionRequest(base)).not.toBeNull()
    expect(validateHiveProjectInstructionRequest({...base,text:'я'.repeat(4097)})).toBeNull()
    expect(validateHiveProjectInstructionRequest({...base,text:'x\0y'})).toBeNull()
    expect(validateHiveProjectInstructionRequest({...base,expectedRevision:-1})).toBeNull()
    expect(validateHiveProjectInstructionRequest({...base,expectedBindingDigest:'bad'})).toBeNull()
    expect(validateHiveProjectInstructionRequest({...base,projectId:' other '})).toBeNull()
    expect(validateHiveProjectInstructionRequest({...base,text:''})).not.toBeNull()
  })
  it('requires exact request/project, saved text and bounded CAS revision',()=>{
    const request={operation:'save' as const,projectId:'project-alfa',text:'new',expectedRevision:4,expectedBindingDigest:'a'.repeat(64)}
    const raw={request_id:'req',accepted:true,instruction:{project_id:'project-alfa',text:'new',revision:5,binding_digest:'a'.repeat(64)}}
    expect(parseHiveInstructionResult(raw,'req',request)).toEqual({projectId:'project-alfa',text:'new',revision:5,bindingDigest:'a'.repeat(64)})
    expect(parseHiveInstructionResult(raw,'wrong',request)).toBeNull()
    expect(parseHiveInstructionResult({...raw,accepted:false},'req',request)).toBeNull()
    for(const instruction of [{...raw.instruction,project_id:'project-beta'},{...raw.instruction,text:'older'},{...raw.instruction,revision:6},{...raw.instruction,binding_digest:'b'.repeat(64)}]){
      expect(parseHiveInstructionResult({...raw,instruction},'req',request)).toBeNull()
    }
  })
})
