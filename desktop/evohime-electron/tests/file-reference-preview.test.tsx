// @vitest-environment jsdom
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { describe, expect, it, vi } from 'vitest'
import { FileReferencePreview, WorkbenchFileReference } from '../src/renderer/src/FileReferencePreview'
import { MarkdownMessage } from '../src/renderer/src/MarkdownMessage'

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }))
vi.mock('../src/renderer/src/shell-api', () => ({ useShellApi: () => ({ invoke }) }))

describe('project file preview', () => {
  it('only makes safe inline references actionable and never displays stale chat content', async () => {
    let finish: (value: unknown) => void = () => {}
    invoke.mockImplementationOnce(() => new Promise(resolve => { finish = resolve }))
    const onOpen = vi.fn()
    const content = '`src/main.rs:2-3` `git status` `../secret.rs` `src/private_key.txt`\n\n```\nsrc/not-link.rs\n```'
    const view = (chatId: string, workspace: string) => <FileReferencePreview chatId={chatId} workspace={workspace} workbenchVisible onOpenWorkbench={onOpen}>
      <MarkdownMessage text={content} /><aside aria-label="Рабочая панель"><WorkbenchFileReference /></aside>
    </FileReferencePreview>
    const { rerender } = render(view('chat-one','C:\\work\\one'))
    expect(screen.getAllByRole('button')).toHaveLength(1)
    fireEvent.click(screen.getByRole('button', { name: 'src/main.rs:2-3' }))
    expect(onOpen).toHaveBeenCalledTimes(1)
    expect(invoke).toHaveBeenCalledWith('chat.previewSourceReference',{chatId:'chat-one',reference:'src/main.rs:2-3'})
    rerender(view('chat-two','C:\\work\\two'))
    await act(async()=>finish({ok:true,value:{path:'src/main.rs',content:'PRIVATE OLD CHAT',truncated:false}}))
    expect(screen.queryByText('PRIVATE OLD CHAT')).toBeNull()
    invoke.mockResolvedValueOnce({ok:true,value:{path:'src/main.rs',content:'one\ntwo\nthree\nfour',truncated:false}})
    fireEvent.click(screen.getByRole('button',{name:'src/main.rs:2-3'}))
    await waitFor(()=>expect(screen.getByText('three')).toBeTruthy())
    expect(screen.getByText('two')).toBeTruthy()
    expect(screen.queryByText('one')).toBeNull()
    expect(screen.queryByText('four')).toBeNull()
    expect(screen.getByRole('region',{name:'Просмотр файла'}).closest('aside')).toBeTruthy()
  })
})
