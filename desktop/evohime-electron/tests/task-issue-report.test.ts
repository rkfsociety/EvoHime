
import { describe, expect, it, vi } from 'vitest'
import { buildTaskIssueDraft, type TaskIssueInput } from '../src/shared/task-issue-report'
import { reportTaskTraceIssue } from '../src/main/update/update-issue-reporter'

const task = 'private-task-id'
const secret = 'sk_super-secret-private-key'
function fixture(): TaskIssueInput {
  const row = (sequence: number, kind: string, payload: unknown, taskId = task) =>
    ({ source:'conversation', sequence, timestampMs: 1798047570000 + sequence * 1000, taskId, kind, payload })
  return {
    coreVersion:'0.0.000892', uiVersion:'0.0.0493',
    content: [
      {kind:'export_summary',chatId:'private-chat',taskStates:{old:'success',[task]:'budget_exhausted'}},
      row(1,'user_message_accepted',{content:'private prompt '+secret}),
      row(2,'model_trace',{phase:'request',model:'qwen/qwen4-35b',route:'rout'}),
      row(3,'tool_started',{tool_name:'read',arguments:'C:\\private\\file.txt'}),
      row(4,'tool_output',{tool_name:'read',output:'Этот диапазон файла private file '+secret}),
      row(5,'model_trace',{phase:'response',input_tokens:1000,output_tokens:100}),
      row(6,'usage_snapshot',{purpose:'primary_reasoning',cached_input_tokens:400}),
      row(7,'assistant_message_delta',{content:'private email roman@example.com'}),
      row(8,'task_completed',{terminal_status:'budget_exhausted'}),
      row(9,'tool_started',{tool_name:'write',arguments:'secret other task'},'old'),
      {source:'runtime',kind:'model.trace',taskId:task,sequence:10,payload:{phase:'response',input_tokens:1000,output_tokens:100}}
    ].map(row => JSON.stringify(row)).join('\n')
  }
}
describe('public task issue projection', () => {
  it('scopes the failed task, counts durable events once, and never copies raw content', () => {
    const draft = buildTaskIssueDraft(fixture())
    expect(draft?.title).toContain('budget_exhausted')
    expect(draft?.body).toContain('Requests: 1; responses: 1; tool calls: 1')
    expect(draft?.body).toContain('1000 input + 100 output')
    expect(draft?.body).toContain('400 input')
    expect(draft?.body).toContain('Duration: 7 s')
    expect(draft?.body).toContain('repeat-read pointer: 1')
    expect(draft?.body).toContain('qwen/qwen4-35b')
    for (const value of ['private-task-id','private-chat','private prompt',secret,'C:\\private','roman@example.com','tool:write','secret other task']) {
      expect(draft?.body).not.toContain(value)
    }
  })
  it('rejects a successful task, malformed trace, and missing failure selection', () => {
    expect(buildTaskIssueDraft({...fixture(),taskId:'old'})).toBeNull()
    expect(buildTaskIssueDraft({...fixture(),content:'not JSONL'})).toBeNull()
    expect(buildTaskIssueDraft({...fixture(),taskId:'unrelated'})).toBeNull()
  })
  it('posts exactly the preview to the source repository and does not upload a Gist', async () => {
    const input = fixture()
    const fetch = vi.fn(async () => new Response(JSON.stringify({html_url:'https://github.com/rkfsociety/EvoHime/issues/123'}),{status:201}))
    const url = await reportTaskTraceIssue(input,{fetch:fetch as typeof globalThis.fetch,token:'test-token'})
    expect(url).toContain('/issues/123')
    expect(fetch).toHaveBeenCalledTimes(1)
    const call = (fetch as unknown as {mock:{calls:[string,RequestInit][]}}).mock.calls[0]!
    expect(call[0]).toBe('https://api.github.com/repos/rkfsociety/EvoHime/issues')
    expect(JSON.parse(String(call[1].body))).toEqual(buildTaskIssueDraft(input))
    expect(String(call[1].body)).not.toContain(secret)
  })
  it('fails without a token and never posts an invalid report', async () => {
    const fetch = vi.fn()
    await expect(reportTaskTraceIssue(fixture(),{fetch:fetch as typeof globalThis.fetch})).rejects.toThrow('GitHub-токен')
    await expect(reportTaskTraceIssue({...fixture(),content:'bad'},{fetch:fetch as typeof globalThis.fetch,token:'test-token'})).rejects.toThrow('трейсе')
    expect(fetch).not.toHaveBeenCalled()
  })
})
