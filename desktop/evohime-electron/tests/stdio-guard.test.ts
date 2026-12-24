import { EventEmitter } from 'node:events'
import { describe, expect, it, vi } from 'vitest'

import { guardDiagnosticStdio } from '../src/main/diagnostics/stdio-guard'

const pipeError = (code = 'EPIPE') => Object.assign(new Error('closed pipe'), { code })

function fixture() {
  const stdout = Object.assign(new EventEmitter(), { write: vi.fn() })
  const stderr = Object.assign(new EventEmitter(), { write: vi.fn() })
  const sink = { log: vi.fn(), info: vi.fn(), debug: vi.fn(), warn: vi.fn(), error: vi.fn() }
  const closed = vi.fn()
  return { stdout, stderr, sink, closed }
}

describe('diagnostic standard-output guard', () => {
  it('handles asynchronous broken stderr and reports once without affecting stdout', () => {
    const { stdout, stderr, sink, closed } = fixture()
    const originalLog = sink.log
    const guard = guardDiagnosticStdio(stdout, stderr, sink, closed)
    expect(() => stderr.emit('error', pipeError())).not.toThrow()
    expect(() => stderr.emit('error', pipeError('ERR_STREAM_DESTROYED'))).not.toThrow()
    sink.warn('internal Electron warning')
    guard.writeStderr('flush warning')
    sink.log('stdout still usable')
    expect(closed).toHaveBeenCalledTimes(1)
    expect(closed).toHaveBeenCalledWith('stderr', 'EPIPE')
    expect(stderr.write).not.toHaveBeenCalled()
    expect(originalLog).toHaveBeenCalledWith('stdout still usable')
  })

  it('contains synchronous EPIPE from console warning during unrelated work', () => {
    const { stdout, stderr, sink, closed } = fixture()
    const originalWarn = sink.warn.mockImplementation(() => { throw pipeError() })
    guardDiagnosticStdio(stdout, stderr, sink, closed)
    expect(() => sink.warn('safeStorage diagnostic')).not.toThrow()
    sink.warn('second warning')
    expect(originalWarn).toHaveBeenCalledTimes(1)
    expect(closed).toHaveBeenCalledTimes(1)
    expect(closed).toHaveBeenCalledWith('stderr', 'EPIPE')
  })

  it('does not swallow other synchronous or asynchronous exceptions', () => {
    const { stdout, stderr, sink, closed } = fixture()
    const unrelated = pipeError('EACCES')
    sink.error.mockImplementation(() => { throw unrelated })
    const guard = guardDiagnosticStdio(stdout, stderr, sink, closed)
    expect(() => sink.error('failure')).toThrow(unrelated)
    expect(() => stdout.emit('error', unrelated)).toThrow(unrelated)
    stderr.write.mockImplementation(() => { throw unrelated })
    expect(() => guard.writeStderr('failure')).toThrow(unrelated)
    expect(closed).not.toHaveBeenCalled()
  })
})
