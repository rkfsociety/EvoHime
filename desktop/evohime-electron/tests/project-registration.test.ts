import { describe, expect, it } from 'vitest'
import { parseProjectRegistration } from '../src/main/project-registration'
import type { RegisterProjectRequest } from '../src/main/workspace-service'

const request: RegisterProjectRequest = {
  projectId: 'shell-project-' + 'a'.repeat(64), title: 'Project',
  workspacePath: 'C:\\work\\repo', expectedVersion: 4
}
const projection = {project_id:request.projectId,version:5,identity_digest:'b'.repeat(64)}

describe('project registration receipt', () => {
  it('requires exact correlation, target and bounded version', () => {
    const raw = {request_id:'request',ok:true,projection}
    expect(parseProjectRegistration(raw,'request',request)).toEqual({
      projectId:request.projectId,title:request.title,version:5,identityDigest:'b'.repeat(64)
    })
    expect(parseProjectRegistration(raw,'another',request)).toBeUndefined()
    expect(parseProjectRegistration({...raw,ok:false},'request',request)).toBeUndefined()
    for (const bad of [{...projection,project_id:'other'},{...projection,version:3},{...projection,version:6},{...projection,identity_digest:'not-a-digest'}]) {
      expect(parseProjectRegistration({...raw,projection:bad},'request',request)).toBeUndefined()
    }
    expect(parseProjectRegistration({...raw,projection:{...projection,version:4}},'request',request)?.version).toBe(4)
  })
})
