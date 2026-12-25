import { createHash, randomUUID } from 'node:crypto'
import { existsSync, lstatSync, mkdirSync, readFileSync, realpathSync, renameSync, rmSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'

const HEADER = '---\nid: eva-ui-project-settings\nactivation: always\n---\n\n'
const FILE = 'eva-ui-project-settings.md'
const MAX_BYTES = 60 * 1024
const EMPTY = '<!-- No additional project instructions. -->'
const revision = (bytes: string | null): string => bytes === null ? 'absent' : createHash('sha256').update(bytes).digest('hex')

// Resolve the selected project, reject symlink/junction rule-directory components,
// never edit AGENTS.md or other discovered rules.
function rulePath(path: string, create: boolean): string | null {
  const root = realpathSync(path)
  if (!lstatSync(root).isDirectory()) throw new Error('not_directory')
  let parent = root
  for (const segment of ['.evohime', 'rules']) {
    const child = join(parent, segment)
    if (!existsSync(child)) {
      if (!create) return null
      mkdirSync(child)
    }
    const metadata = lstatSync(child)
    if (!metadata.isDirectory() || metadata.isSymbolicLink() || realpathSync(child).toLowerCase() !== child.toLowerCase()) throw new Error('unsafe_rule_directory')
    parent = child
  }
  return join(parent, FILE)
}

function readManaged(target: string | null): string | null {
  if (target === null || !existsSync(target)) return null
  const info = lstatSync(target)
  if (info.isSymbolicLink() || !info.isFile() || info.nlink !== 1 || info.size > MAX_BYTES + HEADER.length || realpathSync(target).toLowerCase() !== target.toLowerCase()) throw new Error('unsafe_rule_file')
  const content = readFileSync(target, 'utf8')
  if (!content.startsWith(HEADER)) throw new Error('unmanaged_rule_file')
  return content
}

export function readProjectInstructions(path: string): { instructions: string; revision: string } {
  const content = readManaged(rulePath(path, false))
  const body = content?.slice(HEADER.length) ?? ''
  return { instructions: body === EMPTY + '\n' ? '' : body, revision: revision(content) }
}

export function saveProjectInstructions(path: string, instructions: string, expectedRevision: string): void {
  if (Buffer.byteLength(instructions, 'utf8') > MAX_BYTES || instructions.includes('\0')) throw new Error('rule_too_large')
  const previous = readManaged(rulePath(path, false))
  if (revision(previous) !== expectedRevision) throw new Error('rule_changed')
  if (previous === null && !instructions.trim()) return
  const content = HEADER + (instructions.trim() ? instructions : EMPTY + '\n')
  if (content === previous) return
  const target = rulePath(path, true)
  if (!target || revision(readManaged(target)) !== expectedRevision) throw new Error('rule_changed')
  if (previous === null) {
    // Exclusive create: never replace anything that appeared after discovery.
    writeFileSync(target, content, { encoding: 'utf8', flag: 'wx' })
    return
  }
  const temp = target + '.' + randomUUID() + '.tmp'
  try {
    writeFileSync(temp, content, { encoding: 'utf8', flag: 'wx' })
    if (rulePath(path, false) !== target || revision(readManaged(target)) !== expectedRevision) throw new Error('rule_changed')
    renameSync(temp, target)
  } finally { rmSync(temp, { force: true }) }
}
