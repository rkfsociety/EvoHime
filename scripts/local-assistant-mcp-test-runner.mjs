// Synthetic subprocess entrypoint for local-assistant-mcp.test.mjs only.
// It injects a deterministic in-memory signer and persists only the synthetic
// grant ID for restart regressions; production has no store override option.
import { runMcpAdapter } from './local-assistant-mcp.mjs'
import { spawn } from 'node:child_process'
import { createHash } from 'node:crypto'
import { existsSync, readFileSync, writeFileSync } from 'node:fs'

const fixtureExecutable = process.argv[2]
const profileId = process.argv[3]
const credentialBlob = Buffer.concat([
  Buffer.from('302e020100300506032b657004220420', 'hex'),
  createHash('sha256').update(profileId).digest(),
])
const grantIdPath = `${fixtureExecutable}.grant-id`
const storeFailurePath = `${fixtureExecutable}.store-failure`
let grantId = null
try { if (existsSync(grantIdPath)) grantId = readFileSync(grantIdPath, 'utf8') } catch {}
const credentialStore = {
  async read() { return Buffer.from(credentialBlob) },
  async readGrantId() {
    if (existsSync(storeFailurePath) && readFileSync(storeFailurePath, 'utf8') === 'read') throw new Error('grant_store_unavailable')
    return grantId
  },
  async saveGrantId(value) {
    if (existsSync(storeFailurePath) && readFileSync(storeFailurePath, 'utf8') === 'write') throw new Error('grant_store_unavailable')
    grantId = value
    writeFileSync(grantIdPath, value)
  },
  async createIfAbsent(candidate) {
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
    profileId,
    credentialStore,
    spawnProcess: spawnSyntheticCli,
  })
} catch {
  process.stderr.write('Synthetic MCP fixture could not start.\n')
  process.exitCode = 2
} finally {
  credentialBlob.fill(0)
}
