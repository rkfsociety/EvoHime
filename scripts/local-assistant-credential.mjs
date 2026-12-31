// Store the MCP signing identity in Windows Credential Manager. The private
// key is never written to a file, command-line argument, or environment value.
import { generateKeyPairSync, createPrivateKey, createPublicKey, createHash } from 'node:crypto'
import { spawn } from 'node:child_process'
import { join } from 'node:path'

const profilePattern = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/
const publicPrefix = Buffer.from('302a300506032b6570032100', 'hex')
const nativeCredential = String.raw`
using System;
using System.Runtime.InteropServices;
public static class NativeCredential {
  [StructLayout(LayoutKind.Sequential, CharSet=CharSet.Unicode)]
  public struct CREDENTIAL {
    public UInt32 Flags; public UInt32 Type; public string TargetName; public string Comment;
    public System.Runtime.InteropServices.ComTypes.FILETIME LastWritten;
    public UInt32 CredentialBlobSize; public IntPtr CredentialBlob; public UInt32 Persist;
    public UInt32 AttributeCount; public IntPtr Attributes; public string TargetAlias; public string UserName;
  }
  [DllImport("advapi32.dll", EntryPoint="CredReadW", CharSet=CharSet.Unicode, SetLastError=true)]
  public static extern bool CredRead(string target, UInt32 type, UInt32 flags, out IntPtr credential);
  [DllImport("advapi32.dll", EntryPoint="CredWriteW", CharSet=CharSet.Unicode, SetLastError=true)]
  public static extern bool CredWrite(ref CREDENTIAL credential, UInt32 flags);
  [DllImport("advapi32.dll")] public static extern void CredFree(IntPtr buffer);
}`

function validProfile(profileId) {
  return typeof profileId === 'string' && profilePattern.test(profileId)
}

/** Returns the non-secret, profile-specific Windows Credential Manager target. */
export function localAssistantCredentialTarget(profileId) {
  if (!validProfile(profileId)) throw new Error('invalid_local_assistant_profile')
  return `EvoHime.LocalAssistant.Ed25519.v1.${profileId}`
}

function localAssistantGrantTarget(profileId) {
  if (!validProfile(profileId)) throw new Error('invalid_local_assistant_profile')
  return `EvoHime.LocalAssistant.Grant.v1.${profileId}`
}

function powershellSource(mode, profileId, grant = false) {
  const target = grant ? localAssistantGrantTarget(profileId) : localAssistantCredentialTarget(profileId)
  const mutexName = `Global\\EvoHime.LocalAssistant.Ed25519.${profileId}`
  return String.raw`
$ErrorActionPreference = 'Stop'
$mode = '${mode}'
$target = '${target}'
$mutex = [System.Threading.Mutex]::new($false, '${mutexName}')
$held = $false
$ptr = [IntPtr]::Zero
$blobPtr = [IntPtr]::Zero
$bytes = $null
try {
  try { $held = $mutex.WaitOne(5000) }
  catch [System.Threading.AbandonedMutexException] { $held = $true }
  if (-not $held) { throw 'identity_lock_timeout' }
  $found = [NativeCredential]::CredRead($target, 1, 0, [ref]$ptr)
  $credentialError = [System.Runtime.InteropServices.Marshal]::GetLastWin32Error()
  if ($mode -eq 'grant-write' -and $found) {
    [NativeCredential]::CredFree($ptr)
    $ptr = [IntPtr]::Zero
    $found = $false
  }
  if ($found) {
    $credential = [System.Runtime.InteropServices.Marshal]::PtrToStructure($ptr, [type][NativeCredential+CREDENTIAL])
    if ($credential.CredentialBlobSize -gt 512) { throw 'identity_blob_invalid' }
    $bytes = [byte[]]::new([int]$credential.CredentialBlobSize)
    if ($bytes.Length -gt 0) { [System.Runtime.InteropServices.Marshal]::Copy($credential.CredentialBlob, $bytes, 0, $bytes.Length) }
  } elseif ($mode -eq 'grant-write' -or ($credentialError -eq 1168 -and $mode -eq 'create')) {
    $candidate = [Console]::In.ReadLine()
    if ([string]::IsNullOrEmpty($candidate)) { throw 'identity_candidate_missing' }
    $bytes = [Convert]::FromBase64String($candidate)
    if (($mode -eq 'create' -and $bytes.Length -ne 48) -or ($mode -eq 'grant-write' -and
        [System.Text.Encoding]::ASCII.GetString($bytes) -notmatch '^local-assistant-[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$')) { throw 'identity_candidate_invalid' }
    $blobPtr = [System.Runtime.InteropServices.Marshal]::AllocHGlobal($bytes.Length)
    [System.Runtime.InteropServices.Marshal]::Copy($bytes, 0, $blobPtr, $bytes.Length)
    $credential = [NativeCredential+CREDENTIAL]::new()
    $credential.Type = 1
    $credential.TargetName = $target
    $credential.UserName = 'Eva local assistant'
    $credential.CredentialBlobSize = [uint32]$bytes.Length
    $credential.CredentialBlob = $blobPtr
    $credential.Persist = 2
    if (-not [NativeCredential]::CredWrite([ref]$credential, 0)) { throw 'identity_store_write_failed' }
  } elseif ($credentialError -eq 1168 -and $mode -in @('read','grant-read')) {
    [Console]::Out.WriteLine('missing')
    return
  } else { throw 'identity_store_read_failed' }
  if ($mode -eq 'grant-read') { [Console]::Out.WriteLine([System.Text.Encoding]::ASCII.GetString($bytes)) }
  else { [Console]::Out.WriteLine([Convert]::ToBase64String($bytes)) }
} finally {
  if ($ptr -ne [IntPtr]::Zero) { [NativeCredential]::CredFree($ptr) }
  if ($blobPtr -ne [IntPtr]::Zero) {
    if ($bytes) { for ($i = 0; $i -lt $bytes.Length; $i++) { [System.Runtime.InteropServices.Marshal]::WriteByte($blobPtr, $i, 0) } }
    [System.Runtime.InteropServices.Marshal]::FreeHGlobal($blobPtr)
  }
  if ($bytes) { [Array]::Clear($bytes, 0, $bytes.Length) }
  if ($held) { $mutex.ReleaseMutex() }
  $mutex.Dispose()
}`
}

async function runCredentialHelper(mode, profileId, candidate, grant = false) {
  if (process.platform !== 'win32') throw new Error('secure_identity_store_unavailable')
  const powershellPath = join(process.env.SystemRoot || 'C:\\Windows', 'System32', 'WindowsPowerShell', 'v1.0', 'powershell.exe')
  const script = `Add-Type -TypeDefinition @'\n${nativeCredential}\n'@\n${powershellSource(mode, profileId, grant)}`
  const candidateBytes = Buffer.isBuffer(candidate) ? candidate : typeof candidate === 'string' ? Buffer.from(candidate, 'ascii') : null
  try { return await new Promise((resolve, reject) => {
    const child = spawn(powershellPath, ['-NoLogo', '-NoProfile', '-NonInteractive', '-Command', script], {
      windowsHide: true, shell: false, stdio: ['pipe', 'pipe', 'pipe'],
      env: Object.fromEntries(Object.entries({ SystemRoot: process.env.SystemRoot, WINDIR: process.env.WINDIR, TEMP: process.env.TEMP, TMP: process.env.TMP }).filter(([, value]) => typeof value === 'string')),
    })
    let output = Buffer.alloc(0)
    let settled = false
    let timer
    const finish = (error, value, kill = false) => {
      if (settled) return
      settled = true
      clearTimeout(timer)
      if (error) {
        output.fill(0)
        if (kill) { try { child.kill() } catch {} }
        reject(new Error('secure_identity_store_unavailable'))
      } else {
        output.fill(0)
        resolve(value)
      }
    }
    timer = setTimeout(() => finish('timeout', null, true), 10_000)
    child.on('error', error => finish(error))
    child.stdout.on('error', error => finish(error, null, true))
    child.stderr.on('error', error => finish(error, null, true))
    child.stdin.on('error', error => finish(error, null, true))
    child.stdout.on('data', chunk => {
      if (settled) return
      if (output.length + chunk.length > 128) { finish('oversize', null, true); return }
      output = Buffer.concat([output, chunk])
    })
    child.stderr.resume() // OS diagnostics stay private and are never forwarded.
    child.on('close', code => {
      if (settled) return
      if (code !== 0) { finish('rejected'); return }
      const text = output.toString('ascii')
      if (['read','grant-read'].includes(mode) && (text === 'missing\r\n' || text === 'missing\n')) { finish(null, null); return }
      if (mode === 'grant-read') {
        const match = /^(local-assistant-[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12})\r?\n$/.exec(text)
        finish(match ? null : 'protocol', match?.[1] ?? null)
        return
      }
      if (mode === 'grant-write') {
        const expected = candidateBytes?.toString('base64')
        finish(expected && (text === `${expected}\r\n` || text === `${expected}\n`) ? null : 'protocol', true)
        return
      }
      const match = /^([A-Za-z0-9+/]{64})\r?\n$/.exec(text)
      if (!match) { finish('protocol'); return }
      const bytes = Buffer.from(match[1], 'base64')
      if (bytes.length !== 48 || bytes.toString('base64') !== match[1]) { bytes.fill(0); finish('protocol'); return }
      finish(null, bytes)
    })
    child.stdin.end(candidateBytes ? candidateBytes.toString('base64') + '\n' : '')
  }) } finally { if (typeof candidate === 'string') candidateBytes?.fill(0) }
}

/** Creates the profile-scoped Windows Credential Manager store for identity and grant metadata. */
export function createLocalAssistantCredentialStore(profileId) {
  if (!validProfile(profileId)) throw new Error('invalid_local_assistant_profile')
  return {
    read() { return runCredentialHelper('read', profileId) },
    createIfAbsent(candidate) { return runCredentialHelper('create', profileId, candidate) },
    readGrantId() {
      return runCredentialHelper('grant-read', profileId, undefined, true).catch(() => {
        throw new Error('grant_store_unavailable')
      })
    },
    saveGrantId(grantId) {
      if (typeof grantId !== 'string' || !/^local-assistant-[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(grantId)) {
        return Promise.reject(new Error('invalid_local_assistant_grant'))
      }
      return runCredentialHelper('grant-write', profileId, grantId, true).catch(() => {
        throw new Error('grant_store_unavailable')
      })
    },
  }
}

function readPublicBytes(privateKey) {
  const publicDer = createPublicKey(privateKey).export({ type: 'spki', format: 'der' })
  if (publicDer.length !== 44 || !publicDer.subarray(0, 12).equals(publicPrefix)) throw new Error('stored_identity_invalid')
  return Buffer.from(publicDer.subarray(12))
}

/** Loads one profile's signing key from an injected store or Windows Credential Manager. */
export async function loadLocalAssistantIdentity(profileId, credentialStore = createLocalAssistantCredentialStore(profileId)) {
  if (!validProfile(profileId)) throw new Error('invalid_local_assistant_profile')
  let stored = await credentialStore.read()
  if (stored === null) {
    const candidate = generateKeyPairSync('ed25519').privateKey.export({ type: 'pkcs8', format: 'der' })
    try { stored = await credentialStore.createIfAbsent(candidate) }
    finally { candidate.fill(0) }
  }
  if (!Buffer.isBuffer(stored) || stored.length !== 48) {
    stored?.fill?.(0)
    throw new Error('stored_identity_invalid')
  }
  let privateKey
  try { privateKey = createPrivateKey({ key: stored, type: 'pkcs8', format: 'der' }) }
  catch { stored.fill(0); throw new Error('stored_identity_invalid') }
  stored.fill(0)
  if (privateKey.asymmetricKeyType !== 'ed25519') throw new Error('stored_identity_invalid')
  const publicBytes = readPublicBytes(privateKey)
  return { privateKey, publicBytes, publicHex: publicBytes.toString('hex'), fingerprint: createHash('sha256').update(publicBytes).digest('hex') }
}
