// Synthetic subprocess entrypoint for local-assistant-mcp.test.mjs only.
// It injects a disposable in-memory credential store; the production CLI has
// no environment or argv option for replacing its Windows credential store.
import { runMcpAdapter } from './local-assistant-mcp.mjs'
import { spawn } from 'node:child_process'

const fixtureExecutable = process.argv[2]
let credentialBlob = null
const credentialStore = {
  async read() { return credentialBlob === null ? null : Buffer.from(credentialBlob) },
  async createIfAbsent(candidate) {
    if (credentialBlob === null) credentialBlob = Buffer.from(candidate)
    return Buffer.from(credentialBlob)
  },
}
function spawnSyntheticCli(executable, args, options) {
  if (executable !== fixtureExecutable || options.shell !== false) {
    throw new Error('Synthetic CLI spawn contract mismatch.')
  }
  return spawn(process.execPath, [executable, ...args], options)
}

try {
  await runMcpAdapter({
    executable: fixtureExecutable,
    profileId: process.argv[3],
    credentialStore,
    spawnProcess: spawnSyntheticCli,
  })
} catch {
  process.stderr.write('Synthetic MCP fixture could not start.\n')
  process.exitCode = 2
} finally {
  credentialBlob?.fill(0)
}
