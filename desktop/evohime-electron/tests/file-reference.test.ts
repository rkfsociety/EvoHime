import { describe, expect, it } from 'vitest'
import { parseFileReference } from '../src/shared/file-reference'

describe('source file references', () => {
  it('recognizes only relative source and documentation names with bounded lines', () => {
    expect(parseFileReference('crates/core/src/main.rs:22-40')).toEqual({path:'crates/core/src/main.rs',startLine:22,endLine:40})
    expect(parseFileReference('src\\components\\App.tsx:2')).toEqual({path:'src/components/App.tsx',startLine:2})
    expect(parseFileReference('src/main.rs#L8-L12')).toEqual({path:'src/main.rs',startLine:8,endLine:12})
    expect(parseFileReference('README.md')).toEqual({path:'README.md'})
    for(const text of ['git status','foo()','https://example.com/a.rs','C:\\work\\main.rs','/tmp/file.rs','../main.rs','src/../file.rs','src/.env','src/private_key.txt','uploads/doc.md','a.rs:0','a.rs:9-2','a.rs:9-999999','foo.rs:1:2','foo%2Fbar.rs','CON.txt']) {
      expect(parseFileReference(text)).toBeNull()
    }
  })
})
