import { mkdtempSync, mkdirSync, readFileSync, realpathSync, rmSync, statSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

import { afterEach, describe, expect, it, vi } from 'vitest'

import {
  MAX_RECENT_WORKSPACES,
  normalizeWorkspacePath,
  shellProjectId,
  WorkspaceStore
} from '../src/main/workspace-store'
import { ownerSafeLocalPath, WorkspaceService, type ConfigureProjectRequest, type OwnerProjectCreateCommitRequest, type OwnerProjectCreateLease, type RegisterProjectRequest } from '../src/main/workspace-service'

const directories: string[] = []

afterEach(() => {
  for (const directory of directories.splice(0, directories.length)) {
    rmSync(directory, { recursive: true, force: true })
  }
})

describe('ownerSafeLocalPath', () => {
  it('accepts Windows drive paths and rejects device, UNC, and alternate stream paths', () => {
    expect(ownerSafeLocalPath('C:\\Users\\Owner\\Evo', 'win32')).toBe(true)
    expect(ownerSafeLocalPath('C:\\Users\\Owner\\Evo:stream', 'win32')).toBe(false)
    expect(ownerSafeLocalPath('\\\\server\\share\\Evo', 'win32')).toBe(false)
    expect(ownerSafeLocalPath('\\\\?\\C:\\Users\\Owner\\Evo', 'win32')).toBe(false)
  })
})

function newStore(): { store: WorkspaceStore; file: string } {
  const directory = mkdtempSync(join(tmpdir(), 'evohime-workspaces-'))
  directories.push(directory)
  const file = join(directory, 'shell', 'workspaces.json')
  let tick = 1_000
  return { store: new WorkspaceStore(file, () => (tick += 1)), file }
}

describe('workspace path validation', () => {
  it('accepts an absolute path and normalizes it', () => {
    expect(normalizeWorkspacePath('C:\\work\\repo\\')).toBe('C:\\work\\repo')
    expect(normalizeWorkspacePath('  C:\\work\\repo  ')).toBe('C:\\work\\repo')
  })

  it('refuses relative, empty, unbounded and NUL-bearing paths', () => {
    expect(normalizeWorkspacePath('relative\\path')).toBeNull()
    expect(normalizeWorkspacePath('')).toBeNull()
    expect(normalizeWorkspacePath(`C:\\${'x'.repeat(2_000)}`)).toBeNull()
    expect(normalizeWorkspacePath('C:\\work\0\\repo')).toBeNull()
    expect(normalizeWorkspacePath(42)).toBeNull()
    expect(normalizeWorkspacePath(null)).toBeNull()
  })
})

describe('workspace store', () => {
  it('pins current native project membership through a reservation and refuses forgotten/stale targets', async () => {
    const {store}=newStore()
    const path='C:\\work\\project'
    store.saveProjectEntry(path,'Project',true)
    const binding={projectId:shellProjectId(path),title:'Project',version:1,identityDigest:'a'.repeat(64)}
    store.saveCoreProjectBinding(path,binding)
    const service=new WorkspaceService({store,isDirectory:()=>true})
    expect(await service.withRegisteredMembership(binding.projectId,2,binding.identityDigest,async()=>true)).toBeNull()
    let release!: () => void
    const blocked=new Promise<void>(resolve=>{release=resolve})
    const lease=service.withRegisteredMembership(binding.projectId,1,binding.identityDigest,async selected=>{
      expect(selected).toBe(path)
      await blocked
      return true
    })
    expect(()=>service.forget(path)).toThrow()
    expect(()=>service.setPermissionMode('read_only')).toThrow('project-settings-busy')
    expect(service.select(null)).toBe('unknown-workspace')
    release()
    expect(await lease).toBe(true)
    service.forget(path)
    expect(await service.withRegisteredMembership(binding.projectId,1,binding.identityDigest,async()=>true)).toBeNull()
  })

  function registered(store: WorkspaceStore, path: string, version = 1) {
    store.saveProjectEntry(path,'Project',true)
    const binding = {projectId:shellProjectId(path), title:'Project', version, identityDigest:'a'.repeat(64)}
    store.saveCoreProjectBinding(path,binding)
    return binding
  }

  it('requires explicit project permission for elevated signed leases and caps the result', async () => {
    const {store}=newStore()
    const path='C:\\work\\project'
    const binding=registered(store,path)
    const service=new WorkspaceService({store,isDirectory:()=>true})
    const lease=(mode:'read_only'|'ask'|'full') => service.withRegisteredMembership(
      binding.projectId, binding.version, binding.identityDigest, async (_,effective)=>effective, mode)
    expect(store.getPermissionMode(path)).toBe('ask')
    expect(await lease('ask')).toBeNull()
    expect(await lease('full')).toBeNull()
    expect(await lease('read_only')).toBe('read_only')
    store.setPermissionMode(path,'ask')
    expect(await lease('ask')).toBe('ask')
    expect(await lease('full')).toBeNull()
    store.setPermissionMode(path,'full')
    expect(await lease('full')).toBe('full')
    expect(await lease('ask')).toBe('ask')
    expect(await lease('read_only')).toBe('read_only')
    store.setPermissionMode(path,'read_only')
    expect(await lease('ask')).toBeNull()
    expect(await lease('full')).toBeNull()
  })

  it('does not prepare a source-write snapshot for old, Ask or read-only preferences', () => {
    const {store}=newStore()
    const path='C:\\work\\project'
    store.select(path)
    store.setPermissionMode(path,'full')
    expect(store.prepareSourceWritePolicy(path)).toBeUndefined()
    registered(store,path)
    expect(store.sourceWritePolicy(path)).toBeUndefined()
    store.setPermissionMode(path,'ask')
    expect(store.prepareSourceWritePolicy(path)).toBeUndefined()
    store.setPermissionMode(path,'read_only')
    expect(store.prepareSourceWritePolicy(path)).toBeUndefined()
    store.setPermissionMode(path,'full')
    expect(store.sourceWritePolicy(path)).toBeUndefined()
    expect(store.prepareSourceWritePolicy(path)?.permissionMode).toBe('full')
  })

  it('persists exact snapshots and fences mode ABA, forgotten and re-registered projects', () => {
    const {store,file}=newStore()
    const path='C:\\work\\project'
    registered(store,path)
    store.setPermissionMode(path,'full')
    const first=store.prepareSourceWritePolicy(path)!
    expect(new WorkspaceStore(file).sourceWritePolicy(path)).toEqual(first)
    store.select(null)
    store.select(path)
    expect(store.sourceWritePolicy(path)).toEqual(first)
    store.setPermissionMode(path,'read_only')
    expect(store.sourceWritePolicy(path)).toBeUndefined()
    store.setPermissionMode(path,'full')
    expect(store.sourceWritePolicy(path)).toBeUndefined()
    const second=store.prepareSourceWritePolicy(path)!
    expect(second.ownerPolicyEpoch).toBeGreaterThan(first.ownerPolicyEpoch)
    expect(second.ownerPolicyDigest).not.toBe(first.ownerPolicyDigest)
    store.forget(path)
    expect(store.sourceWritePolicy(path)).toBeUndefined()
    registered(store,path,2)
    store.setPermissionMode(path,'full')
    const third=store.prepareSourceWritePolicy(path)!
    expect(third.ownerPolicyEpoch).toBeGreaterThan(second.ownerPolicyEpoch)
    expect(third.projectVersion).toBe(2)
    expect(third.ownerPolicyDigest).not.toBe(second.ownerPolicyDigest)
  })

  it('leaves other project epochs intact and invalidates a saved project edit', () => {
    const {store}=newStore()
    const a='C:\\work\\a', b='C:\\work\\b'
    registered(store,a)
    store.setPermissionMode(a,'full')
    const first=store.prepareSourceWritePolicy(a)!
    registered(store,b)
    store.setPermissionMode(b,'full')
    const second=store.prepareSourceWritePolicy(b)!
    store.setPermissionMode(b,'ask')
    expect(store.sourceWritePolicy(a)).toEqual(first)
    expect(store.sourceWritePolicy(b)).toBeUndefined()
    store.saveProjectEntry(a,'Project',true)
    expect(store.sourceWritePolicy(a)).toBeUndefined()
    expect(store.prepareSourceWritePolicy(a)).toBeUndefined()
    store.saveCoreProjectBinding(a,{projectId:shellProjectId(a),title:'Project',version:2,identityDigest:'a'.repeat(64)})
    expect(store.prepareSourceWritePolicy(a)!.ownerPolicyEpoch).toBeGreaterThan(second.ownerPolicyEpoch)
  })

  it('rejects malformed or lost policy clock and creates a new lineage only on explicit preparation', () => {
    const {store,file}=newStore()
    const path='C:\\work\\project'
    registered(store,path)
    store.setPermissionMode(path,'full')
    const first=store.prepareSourceWritePolicy(path)!
    const corrupted=JSON.parse(readFileSync(file,'utf8'))
    corrupted.sourceWritePolicyClock.lineage='bad'
    writeFileSync(file,JSON.stringify(corrupted),'utf8')
    expect(store.sourceWritePolicy(path)).toBeUndefined()
    const fresh=store.prepareSourceWritePolicy(path)!
    expect(fresh.ownerPolicyLineage).not.toBe(first.ownerPolicyLineage)
    expect(fresh.ownerPolicyDigest).not.toBe(first.ownerPolicyDigest)
    const badStamp=JSON.parse(readFileSync(file,'utf8'))
    badStamp.recent[0].sourceWritePolicyStamp.digest='0'.repeat(64)
    writeFileSync(file,JSON.stringify(badStamp),'utf8')
    expect(store.sourceWritePolicy(path)).toBeUndefined()
  })

  it('does not trust write-policy stamps in an absent or unsupported store schema', () => {
    const {store,file}=newStore()
    const path='C:\\work\\project'
    registered(store,path)
    store.setPermissionMode(path,'full')
    const first=store.prepareSourceWritePolicy(path)!
    const unsupported=JSON.parse(readFileSync(file,'utf8'))
    unsupported.version=99
    writeFileSync(file,JSON.stringify(unsupported),'utf8')
    // Old UI preferences remain readable; only the capability stamp is refused.
    expect(store.getPermissionMode(path)).toBe('full')
    expect(store.sourceWritePolicy(path)).toBeUndefined()
    const fresh=store.prepareSourceWritePolicy(path)!
    expect(fresh.ownerPolicyLineage).not.toBe(first.ownerPolicyLineage)
    expect(fresh.ownerPolicyDigest).not.toBe(first.ownerPolicyDigest)
    const absent=JSON.parse(readFileSync(file,'utf8'))
    delete absent.version
    writeFileSync(file,JSON.stringify(absent),'utf8')
    expect(store.getPermissionMode(path)).toBe('full')
    expect(store.sourceWritePolicy(path)).toBeUndefined()
  })

  it('attests only exact current policy under the membership and mode lock', async () => {
    const {store}=newStore()
    const path='C:\\work\\project'
    const binding=registered(store,path)
    store.setPermissionMode(path,'full')
    const service=new WorkspaceService({store,isDirectory:()=>true})
    const attest=vi.fn(async () => true)
    expect(await service.withSourceWritePolicy(binding.projectId,1,binding.identityDigest,false,attest)).toBeNull()
    expect(await service.withSourceWritePolicy(binding.projectId,2,binding.identityDigest,true,attest)).toBeNull()
    expect(attest).not.toHaveBeenCalled()
    let release!: () => void
    const blocked=new Promise<void>(resolve => {release=resolve})
    const pending=service.withSourceWritePolicy(binding.projectId,1,binding.identityDigest,true,async policy => {
      expect(policy.permissionMode).toBe('full')
      expect(policy.projectId).toBe(binding.projectId)
      await blocked
      return policy.ownerPolicyDigest
    })
    expect(()=>service.setPermissionMode('read_only')).toThrow('project-settings-busy')
    expect(()=>service.forget(path)).toThrow('project-settings-busy')
    release()
    expect(await pending).toMatch(/^[a-f0-9]{64}$/)
    service.setPermissionMode('read_only')
    expect(await service.withSourceWritePolicy(binding.projectId,1,binding.identityDigest,false,attest)).toBeNull()
  })

  it('starts empty and persists a selection', () => {
    const { store, file } = newStore()
    expect(store.read()).toEqual({ selected: null, recent: [] })

    const state = store.select('C:\\work\\repo')
    expect(state.selected).toBe('C:\\work\\repo')
    expect(state.recent.map((entry) => entry.path)).toEqual(['C:\\work\\repo'])
    expect(JSON.parse(readFileSync(file, 'utf8')).version).toBe(1)

    // A fresh instance sees the same persisted state.
    expect(new WorkspaceStore(file).read().selected).toBe('C:\\work\\repo')
  })

  it('persists deselection without forgetting projects or their permissions', () => {
    const { store, file } = newStore()
    store.select('C:\\work\\repo')
    store.setPermissionMode('C:\\work\\repo', 'full')
    store.select(null)
    const reopened = new WorkspaceStore(file)
    expect(reopened.read().selected).toBeNull()
    expect(reopened.read().recent[0]).toMatchObject({path:'C:\\work\\repo',permissionMode:'full'})
  })

  it('clears stale owner-create identity on an unverified picker selection', () => {
    const {store} = newStore()
    store.selectOwnerConfirmed('C:\\work\\repo', 'windows:1:2:3:4:5')
    store.select('C:\\work\\repo', null)
    expect(store.read().recent[0]?.ownerDirectoryIdentity).toBeUndefined()
  })

  it('keeps the recent list unique, ordered and bounded', () => {
    const { store } = newStore()
    for (let index = 0; index < MAX_RECENT_WORKSPACES + 5; index += 1) {
      store.select(`C:\\work\\repo-${index}`)
    }
    store.select('C:\\WORK\\REPO-3')

    const state = store.read()
    expect(state.recent).toHaveLength(MAX_RECENT_WORKSPACES)
    expect(state.recent[0]?.path).toBe('C:\\WORK\\REPO-3')
    // Case-insensitive on Windows: the same folder must not appear twice.
    const lowered = state.recent.map((entry) => entry.path.toLowerCase())
    expect(new Set(lowered).size).toBe(lowered.length)
  })

  it('rejects an owner-confirmed folder when the bounded list is full without evicting', () => {
    const {store}=newStore()
    const root=process.platform==='win32'?'C:\\work':'/work'
    for (let index=0; index<MAX_RECENT_WORKSPACES; index+=1) store.select(`${root}/repo-${index}`)
    const before=store.read().recent.map(entry=>entry.path)
    expect(store.selectOwnerConfirmed(`${root}/new-repo`,'unix:1:2:3:4')).toBe(false)
    expect(store.read().recent.map(entry=>entry.path)).toEqual(before)
  })

  it('persists a permission mode independently for each workspace', () => {
    const { store } = newStore()
    store.select('C:\\work\\ask')
    store.select('C:\\work\\full')
    store.setPermissionMode('C:\\work\\full', 'full')
    store.setPermissionMode('C:\\work\\ask', 'read_only')

    expect(store.getPermissionMode('C:\\work\\full')).toBe('full')
    expect(store.getPermissionMode('C:\\work\\ask')).toBe('read_only')
    expect(store.getPermissionMode('C:\\work\\unknown')).toBe('ask')
  })

  it('keeps the permission mode when a remembered workspace is selected again', () => {
    const { store } = newStore()
    store.select('C:\\work\\repo')
    store.setPermissionMode('C:\\work\\repo', 'full')

    store.select('C:\\WORK\\REPO')

    expect(store.getPermissionMode('C:\\work\\repo')).toBe('full')
    expect(store.read().recent[0]).toMatchObject({
      path: 'C:\\WORK\\REPO',
      permissionMode: 'full'
    })
  })

  it('forgets a workspace and clears the selection when it was selected', () => {
    const { store } = newStore()
    store.select('C:\\work\\a')
    store.select('C:\\work\\b')

    const afterForget = store.forget('C:\\work\\b')
    expect(afterForget.selected).toBeNull()
    expect(afterForget.recent.map((entry) => entry.path)).toEqual(['C:\\work\\a'])
  })

  it('recovers from a corrupt or hostile preference file', () => {
    const { store, file } = newStore()
    store.select('C:\\work\\repo')

    writeFileSync(file, 'not json at all', 'utf8')
    expect(store.read()).toEqual({ selected: null, recent: [] })

    writeFileSync(
      file,
      JSON.stringify({
        selected: 'relative\\path',
        recent: [{ path: 'relative\\path' }, { path: 'C:\\work\\ok' }, 'garbage', null]
      }),
      'utf8'
    )
    const state = store.read()
    expect(state.recent.map((entry) => entry.path)).toEqual(['C:\\work\\ok'])
    // A selection that is not in the list is dropped instead of trusted.
    expect(state.selected).toBeNull()
  })
})

describe('workspace service', () => {
  function newService(chosen: string | null, existing: readonly string[] = []) {
    const { store } = newStore()
    return new WorkspaceService({
      store,
      chooseDirectory: async () => chosen,
      isDirectory: (path) => existing.some((item) => item.toLowerCase() === path.toLowerCase())
    })
  }

  it('keeps standalone access separate from project access', async () => {
    const service = newService('C:\\work\\repo')
    await service.pick()
    service.setPermissionMode('full')
    expect(service.select(null)).toMatchObject({selected:null,permissionMode:'ask'})
    service.setPermissionMode('read_only')
    expect(service.permissionMode(null)).toBe('read_only')
    expect(service.permissionMode('C:\\work\\repo')).toBe('full')
    expect(service.select('C:\\work\\repo')).toMatchObject({permissionMode:'full'})
  })

  it('restores explicit standalone access after restart without leaking project access', () => {
    const { store, file } = newStore()
    const first = new WorkspaceService({store, isDirectory: () => true})
    expect(first.permissionMode(null)).toBe('ask')
    first.setPermissionMode('full')
    store.select('C:\\work\\repo')
    first.setPermissionMode('read_only')
    store.select(null)
    const restarted = new WorkspaceService({store: new WorkspaceStore(file), isDirectory: () => true})
    expect(restarted.list()).toMatchObject({selected: null, permissionMode: 'full'})
    expect(restarted.permissionMode('C:\\work\\repo')).toBe('read_only')
    restarted.setPermissionMode('ask')
    expect(new WorkspaceService({store: new WorkspaceStore(file)}).permissionMode(null)).toBe('ask')
    writeFileSync(file, JSON.stringify({selected: null, recent: [], standalonePermissionMode: 'invalid'}))
    expect(new WorkspaceService({store: new WorkspaceStore(file)}).permissionMode(null)).toBe('ask')
  })

  it('records the picked folder and reports it as available', async () => {
    const {store} = newStore()
    const service = new WorkspaceService({store, chooseDirectory:async()=> 'C:\\work\\repo', isDirectory:()=>true})
    const result = await service.pick()

    expect(result.cancelled).toBe(false)
    expect(result.selection.selected).toBe('C:\\work\\repo')
    expect(result.selection.options[0]).toMatchObject({ path: 'C:\\work\\repo', available: true })
    expect(store.read().recent[0]?.ownerDirectoryIdentity).toBeUndefined()
  })

  it('leaves the selection untouched when the dialog is cancelled', async () => {
    const service = newService(null)
    const result = await service.pick()

    expect(result.cancelled).toBe(true)
    expect(result.selection.selected).toBeNull()
    expect(result.selection.options).toHaveLength(0)
  })

  it('marks a remembered folder that disappeared as unavailable', async () => {
    const service = newService('C:\\work\\gone', [])
    const result = await service.pick()

    expect(result.selection.options[0]).toMatchObject({ path: 'C:\\work\\gone', available: false })
  })

  it('refuses to select a folder the user never picked', async () => {
    const service = newService('C:\\work\\repo', ['C:\\work\\repo'])
    await service.pick()

    expect(service.select('C:\\somewhere\\else')).toBe('unknown-workspace')
    expect(service.select('relative')).toBe('unknown-workspace')
    expect(service.list().selected).toBe('C:\\work\\repo')
  })
})

describe('project reference folders', () => {
  it('only stages native-picked folders and uses a Core receipt across restarts', async () => {
    const { store, file } = newStore()
    const primary = mkdtempSync(join(tmpdir(), 'eva-primary-'))
    const reference = mkdtempSync(join(tmpdir(), 'eva-reference-'))
    directories.push(primary, reference)
    const choices = [primary, reference]
    const service = new WorkspaceService({store, chooseDirectory: async () => choices.shift() ?? null})
    const draft = await service.projectDraft()
    expect(draft).not.toBeNull()
    if (!draft) throw new Error('missing draft')
    const folders = await service.addReference(draft.token)
    expect(folders).toHaveLength(1)
    expect(store.read().recent).toHaveLength(0)
    expect(service.taskReferenceSelection(primary)).toBeUndefined()
    const configure = vi.fn(async (request: ConfigureProjectRequest) => ({
      setId: request.setId, version: request.expectedVersion + 1,
      contentHash: 'a'.repeat(64), references: request.references
    }))
    await service.saveProject(draft.token, 'Configured', '', draft.revision, configure)
    expect(configure).toHaveBeenCalledWith(expect.objectContaining({expectedVersion:0,expectedHash:null,references:folders}))
    const reopened = new WorkspaceService({store: new WorkspaceStore(file)})
    const selected = reopened.taskReferenceSelection(primary)
    expect(selected).toMatchObject({version:1,contentHash:'a'.repeat(64),referenceRootIds:folders.map(folder => folder.rootId)})
    expect(reopened.taskReferenceSelection(reference)).toBeUndefined()
    expect(() => reopened.forget(primary)).toThrow('remove-reference-folders-first')
    const edit = await reopened.projectDraft(primary)
    expect(edit?.references).toEqual(folders)
    if (!edit || !folders[0]) throw new Error('missing folder')
    reopened.removeReference(edit.token, folders[0].rootId)
    await reopened.saveProject(edit.token, 'Configured', '', edit.revision, configure)
    expect(configure).toHaveBeenLastCalledWith(expect.objectContaining({expectedVersion:1,expectedHash:'a'.repeat(64),references:[]}))
    expect(reopened.taskReferenceSelection(primary)).toBeUndefined()
  })
})


describe('native Core project registration', () => {
  function nativeIdentity(path:string):string {
    const m=statSync(path,{bigint:true})
    if(process.platform==='win32'){
      const created=m.birthtimeNs/100n+116444736000000000n
      return `windows:${m.dev}:${(m.ino>>32n)&0xffffffffn}:${m.ino&0xffffffffn}:${(created>>32n)&0xffffffffn}:${created&0xffffffffn}`
    }
    return `unix:${m.dev}:${m.ino}:${m.birthtimeNs/1_000_000_000n}:${m.birthtimeNs%1_000_000_000n}`
  }
  it('registers an existing direct child of approved root only after exact Core receipt and never selects it',async()=>{
    const {store}=newStore()
    const root=realpathSync(mkdtempSync(join(tmpdir(),'eva-authorized-root-')))
    directories.push(root)
    const child=join(root,'Child');mkdirSync(child)
    const service=new WorkspaceService({store})
    const lease={connectionId:'local-assistant-11111111-1111-4111-8111-111111111111',grantRevision:1,
      operationId:'22222222-2222-4222-8222-222222222222',pathIntent:child,projectName:'Child',generation:'gen',lease:'33333333-3333-4333-8333-333333333333',
      requestDigest:'a'.repeat(64),expiresAt:Date.now()+10000,state:'leased' as const,authorityKind:'approved_root' as const,
      rootAuthorizationId:'44444444-4444-4444-8444-444444444444',rootRevision:1,canonicalRootPath:root,rootDirectoryIdentity:nativeIdentity(root)}
    const commit=vi.fn(async(request:OwnerProjectCreateCommitRequest)=>{
      expect(store.read().recent).toEqual([])
      expect(request).toMatchObject({workspacePath:child,rootAuthorizationId:lease.rootAuthorizationId,rootRevision:1})
      expect(request.canonicalPath).toBeUndefined()
      expect(request.directoryIdentity).toBeUndefined()
      return {workspacePath:child,canonicalPath:child,directoryIdentity:nativeIdentity(child),projectId:shellProjectId(child),title:'Child',version:1,identityDigest:'b'.repeat(64)}
    })
    expect(await service.registerOwnerConfirmedProject({...lease,pathIntent:join(root,'Child','Nested')},commit,()=>true)).toEqual({outcome:'owner_path_unavailable'})
    expect(commit).not.toHaveBeenCalled()
    expect(await service.registerOwnerConfirmedProject(lease,commit,()=>true)).toMatchObject({outcome:'registered',workspacePath:child})
    expect(store.read().selected).toBeNull()
    expect(service.registeredProject(child)).toMatchObject({projectId:shellProjectId(child),title:'Child'})
    expect(await service.registerOwnerConfirmedProject(lease,commit,()=>true)).toEqual({outcome:'project_conflict'})
    expect(commit).toHaveBeenCalledTimes(1)
  })
  it('reconciles an exact committed approved-root receipt without re-committing or selecting',async()=>{
    const {store}=newStore()
    const root=realpathSync(mkdtempSync(join(tmpdir(),'eva-root-recovery-')))
    directories.push(root)
    const child=join(root,'Child');mkdirSync(child)
    const service=new WorkspaceService({store})
    const lease={connectionId:'local-assistant-11111111-1111-4111-8111-111111111111',grantRevision:1,
      operationId:'22222222-2222-4222-8222-222222222222',pathIntent:child,projectName:'Child',generation:'gen',lease:'33333333-3333-4333-8333-333333333333',
      requestDigest:'a'.repeat(64),expiresAt:Date.now()+10000,state:'core_registered' as const,authorityKind:'approved_root' as const,
      rootAuthorizationId:'44444444-4444-4444-8444-444444444444',rootRevision:1,canonicalRootPath:root,rootDirectoryIdentity:nativeIdentity(root),
      workspacePath:child,canonicalPath:child,directoryIdentity:nativeIdentity(child),projectId:shellProjectId(child),projectTitle:'Child',projectVersion:1,identityDigest:'b'.repeat(64)}
    expect(await service.reconcileOwnerProjectReceipt({...lease,directoryIdentity:'unix:1:2:3:4'},()=>true)).toBeNull()
    expect(store.read().recent).toEqual([])
    expect(await service.reconcileOwnerProjectReceipt(lease,()=>true)).toMatchObject({outcome:'registered',workspacePath:child})
    expect(await service.reconcileOwnerProjectReceipt(lease,()=>true)).toMatchObject({outcome:'registered',workspacePath:child})
    expect(store.read().recent).toHaveLength(1)
    expect(store.read().selected).toBeNull()
  })

  it('does not restore forgotten membership from a completed historical receipt', async () => {
    const {store} = newStore()
    const path = realpathSync(mkdtempSync(join(tmpdir(), 'eva-forgotten-completed-project-')))
    directories.push(path)
    const service = new WorkspaceService({store,chooseDirectory:async()=>path})
    await service.pick()
    service.forget(path)
    const historical = {
      connectionId:'local-assistant-11111111-1111-4111-8111-111111111111', grantRevision:1,
      operationId:'22222222-2222-4222-8222-222222222222', requestDigest:'a'.repeat(64),
      pathIntent:path, projectName:'Evo', generation:'generation', lease:'33333333-3333-4333-8333-333333333333',
      expiresAt:Date.now()+10_000, state:'completed', workspacePath:path, canonicalPath:path,
      directoryIdentity:'unix:1:2:3:4', projectId:shellProjectId(path), projectTitle:'Evo',
      projectVersion:1, identityDigest:'b'.repeat(64)
    } as unknown as OwnerProjectCreateLease
    expect(await service.reconcileOwnerProjectReceipt(historical,()=>true)).toBeNull()
    expect(store.read().recent).toEqual([])
  })

  it('creates through the exact remembered native-picker path and preserves owner membership', async () => {
    const {store} = newStore()
    const primary = realpathSync(mkdtempSync(join(tmpdir(), 'eva-owner-project-create-')))
    const outside = realpathSync(mkdtempSync(join(tmpdir(), 'eva-owner-project-outside-')))
    directories.push(primary, outside)
    const service = new WorkspaceService({store,chooseDirectory:async()=>primary})
    await service.pick()
    const lease = (path: string, name: string) => ({ connectionId:'local-assistant-11111111-1111-4111-8111-111111111111',
      grantRevision:1, operationId:'22222222-2222-4222-8222-222222222222', pathIntent:path, projectName:name,
      requestDigest:'a'.repeat(64),
      generation:'generation', lease:'33333333-3333-4333-8333-333333333333', expiresAt:Date.now()+10_000, state:'leased' as const })
    const commit = vi.fn(async (request: OwnerProjectCreateCommitRequest) => ({
      projectId:shellProjectId(request.workspacePath), title:'Created project', version:1, identityDigest:'d'.repeat(64),
      canonicalPath:request.canonicalPath!, directoryIdentity:request.directoryIdentity!
    }))
    expect(await service.registerOwnerConfirmedProject(lease(outside,'Outside'), commit, () => true))
      .toEqual({outcome:'owner_path_unavailable'})
    expect(commit).not.toHaveBeenCalled()
    const result = await service.registerOwnerConfirmedProject(lease(primary,'Created project'), commit, () => true)
    expect(result).toMatchObject({outcome:'registered',canonicalPath:primary,directoryIdentity:expect.any(String),binding:{
      projectId:shellProjectId(primary),title:'Created project',version:1,identityDigest:'d'.repeat(64)
    }})
    expect(commit).toHaveBeenCalledWith(expect.objectContaining({workspacePath:primary,
      connectionId:'local-assistant-11111111-1111-4111-8111-111111111111',grantRevision:1,
      operationId:'22222222-2222-4222-8222-222222222222'}))
    expect(service.registeredProject(primary)).toMatchObject({projectId:shellProjectId(primary),version:1})
  })

  it('does not persist Shell membership when owner lease expires during Core registration', async () => {
    const {store}=newStore()
    const primary=realpathSync(mkdtempSync(join(tmpdir(),'eva-owner-create-expired-')))
    directories.push(primary)
    const service=new WorkspaceService({store,chooseDirectory:async()=>primary})
    await service.pick()
    let current=true
    const lease = {connectionId:'local-assistant-11111111-1111-4111-8111-111111111111',grantRevision:1,
      operationId:'22222222-2222-4222-8222-222222222222',pathIntent:primary,projectName:'Expired',generation:'generation',
      requestDigest:'a'.repeat(64),
      lease:'33333333-3333-4333-8333-333333333333',expiresAt:Date.now()+10_000,state:'leased' as const}
    const commit=vi.fn(async (request:OwnerProjectCreateCommitRequest)=>{
      current=false
      return {projectId:shellProjectId(request.workspacePath),title:'Expired',version:1,identityDigest:'e'.repeat(64),
        canonicalPath:request.canonicalPath!,directoryIdentity:request.directoryIdentity!}
    })
    expect(await service.registerOwnerConfirmedProject(lease,commit,()=>current)).toBeNull()
    expect(service.registeredProject(primary)).toBeUndefined()
  })

  it('reconciles a durable Core receipt after the first lease expires without registering again', async () => {
    const {store}=newStore()
    const primary=realpathSync(mkdtempSync(join(tmpdir(),'eva-owner-create-reconcile-')))
    directories.push(primary)
    const service=new WorkspaceService({store,chooseDirectory:async()=>primary})
    await service.pick()
    let current=true
    const commit=vi.fn(async (request:OwnerProjectCreateCommitRequest)=>{
      current=false
      return {projectId:shellProjectId(request.workspacePath),title:'Evo',version:1,identityDigest:'f'.repeat(64),
        canonicalPath:request.canonicalPath!,directoryIdentity:request.directoryIdentity!}
    })
    const lease={connectionId:'local-assistant-11111111-1111-4111-8111-111111111111',grantRevision:1,
      operationId:'22222222-2222-4222-8222-222222222222',pathIntent:primary,projectName:'Evo',generation:'generation-1',
      requestDigest:'a'.repeat(64),
      lease:'33333333-3333-4333-8333-333333333333',expiresAt:Date.now()+10_000,state:'leased' as const}
    expect(await service.registerOwnerConfirmedProject(lease,commit,()=>current)).toBeNull()
    expect(service.registeredProject(primary)).toBeUndefined()
    const commitRequest=commit.mock.calls[0]?.[0]
    if (!commitRequest?.canonicalPath||!commitRequest.directoryIdentity) throw new Error('missing Core commit request identity')
    current=true
    const reconcile={...lease,generation:'generation-2',lease:'44444444-4444-4444-8444-444444444444',
      state:'core_registered' as const,workspacePath:primary,canonicalPath:commitRequest.canonicalPath,
      directoryIdentity:commitRequest.directoryIdentity,projectId:shellProjectId(primary),projectTitle:'Evo',
      projectVersion:1,identityDigest:'f'.repeat(64)}
    expect(await service.reconcileOwnerProjectReceipt(reconcile,()=>current)).toMatchObject({
      outcome:'registered',binding:{projectId:shellProjectId(primary),title:'Evo',version:1,identityDigest:'f'.repeat(64)}
    })
    expect(commit).toHaveBeenCalledTimes(1)
  })

  it('reconciles explicitly saved legacy projects without reopening settings or changing their permissions', async () => {
    const {store}=newStore()
    const first = realpathSync(mkdtempSync(join(tmpdir(), 'eva-legacy-project-')))
    const second = realpathSync(mkdtempSync(join(tmpdir(), 'eva-legacy-project-')))
    const unnamed = realpathSync(mkdtempSync(join(tmpdir(), 'eva-unnamed-project-')))
    directories.push(first, second, unnamed)
    store.saveProjectEntry(first,'First',true)
    store.saveProjectEntry(second,'Second',false)
    store.select(unnamed)
    store.select(first)
    store.setPermissionMode(first,'full')
    const service = new WorkspaceService({store})
    const register = vi.fn(async (request: RegisterProjectRequest) => ({
      projectId:request.projectId,title:request.title,version:1,identityDigest:'a'.repeat(64)
    }))
    expect(await service.registerRememberedProjects(register, () => false)).toBe(0)
    expect(register).not.toHaveBeenCalled()
    expect(await service.registerRememberedProjects(register, () => true)).toBe(2)
    expect(register).toHaveBeenCalledWith({projectId:shellProjectId(first),expectedVersion:0,title:'First',workspacePath:first})
    expect(register).toHaveBeenCalledWith({projectId:shellProjectId(second),expectedVersion:0,title:'Second',workspacePath:second})
    expect(service.list().selected).toBe(first)
    expect(service.permissionMode(first)).toBe('full')
    expect(service.registeredProject(first)?.version).toBe(1)
    expect(service.registeredProject(second)?.version).toBe(1)
    expect(service.registeredProject(unnamed)).toBeUndefined()
    expect(await service.registerRememberedProjects(register, () => true)).toBe(0)
    expect(register).toHaveBeenCalledTimes(2)
  })

  it('never promotes an uncertain registration or a detached project', async () => {
    const {store}=newStore()
    const primary = realpathSync(mkdtempSync(join(tmpdir(), 'eva-legacy-detached-')))
    directories.push(primary)
    store.saveProjectEntry(primary,'Legacy',true)
    const service = new WorkspaceService({store})
    let release!: () => void
    const blocked = new Promise<void>(resolve => { release = resolve })
    let connected = true
    const register = vi.fn(async (request: RegisterProjectRequest) => {
      await blocked
      return {projectId:request.projectId,title:request.title,version:1,identityDigest:'a'.repeat(64)}
    })
    const pending = service.registerRememberedProjects(register, () => connected)
    expect(() => service.forget(primary)).toThrow('project-settings-busy')
    connected = false
    release()
    expect(await pending).toBe(0)
    expect(service.registeredProject(primary)).toBeUndefined()
    service.forget(primary)
    connected = true
    expect(await service.registerRememberedProjects(register, () => connected)).toBe(0)
    expect(register).toHaveBeenCalledTimes(1)
  })

  it('registers only on explicit draft Save and persists the correlated identity independently of permissions', async () => {
    const { store, file } = newStore()
    const primary = mkdtempSync(join(tmpdir(), 'eva-registration-'))
    directories.push(primary)
    const service = new WorkspaceService({store, chooseDirectory: async () => primary})
    const register = vi.fn(async (request: RegisterProjectRequest) => ({
      projectId: request.projectId, title: request.title,
      version: request.expectedVersion + 1, identityDigest: 'a'.repeat(64)
    }))
    expect(service.list().options).toEqual([])
    const draft = await service.projectDraft()
    expect(register).not.toHaveBeenCalled()
    if (!draft) throw new Error('missing draft')
    await service.saveProject(draft.token, 'Configured', '', draft.revision, undefined, register)
    expect(register).toHaveBeenCalledWith({projectId:shellProjectId(draft.path),expectedVersion:0,title:'Configured',workspacePath:draft.path})
    const reopened = new WorkspaceService({store: new WorkspaceStore(file)})
    expect(reopened.registeredProject(draft.path)).toEqual({projectId:shellProjectId(draft.path),title:'Configured',version:1,identityDigest:'a'.repeat(64)})
    expect(reopened.permissionMode(draft.path)).toBe('ask')
    expect(reopened.registeredProject(primary + '-not-selected')).toBeUndefined()
    expect(reopened.select(null)).not.toBe('unknown-workspace')
    expect(reopened.registeredProject(draft.path)?.version).toBe(1)

    const edit = await reopened.projectDraft(draft.path)
    if (!edit) throw new Error('missing edit')
    const rejected = vi.fn(async () => { throw new Error('registration rejected') })
    await reopened.saveProject(edit.token, 'Renamed', '', edit.revision, undefined, rejected)
    expect(reopened.list().selected).toBeNull()
    expect(reopened.registeredProject(draft.path)).toBeUndefined()
    expect(new WorkspaceStore(file).coreProjectBinding(draft.path)?.version).toBe(1)
    const retry = await reopened.projectDraft(draft.path)
    if (!retry) throw new Error('missing retry')
    await reopened.saveProject(retry.token, 'Renamed', '', retry.revision, undefined, register)
    expect(register).toHaveBeenLastCalledWith(expect.objectContaining({projectId:shellProjectId(draft.path),expectedVersion:1,title:'Renamed'}))
    expect(reopened.registeredProject(draft.path)?.version).toBe(2)
  })

  it('drops fabricated or mismatched persisted binding and refuses stale receipts', () => {
    const {store,file} = newStore()
    const path = 'C:\\work\\repo'
    store.saveProjectEntry(path,'Project',true)
    const binding = {projectId:shellProjectId(path),title:'Project',version:2,identityDigest:'b'.repeat(64)}
    store.saveCoreProjectBinding(path,binding)
    expect(() => store.saveCoreProjectBinding(path, {...binding, version:1})).toThrow('project-registration-rejected')
    expect(() => store.saveCoreProjectBinding(path, {...binding, identityDigest:'c'.repeat(64)})).toThrow('project-registration-rejected')
    const raw = JSON.parse(readFileSync(file,'utf8'))
    raw.recent[0].coreProject.projectId = 'shell-project-'+'0'.repeat(64)
    writeFileSync(file, JSON.stringify(raw), 'utf8')
    expect(new WorkspaceStore(file).registeredProject(path)).toBeUndefined()
    expect(new WorkspaceStore(file).getPermissionMode(path)).toBe('ask')
  })
})
