export interface FileReference { readonly path: string; readonly startLine?: number; readonly endLine?: number }

/** Conservative source/document paths only, no absolute/URI/virtual/hidden namespace. */
export function parseFileReference(value: string): FileReference | null {
  if (value.length < 3 || value.length > 300 || value.trim() !== value) return null
  const normalized = value.replace(/#L([1-9][0-9]{0,6})(?:-L([1-9][0-9]{0,6}))?$/u, (_, start: string, end?: string) => ':' + start + (end ? '-' + end : ''))
  const match = /^([\p{L}\p{N}_ -][\p{L}\p{N}_. /\\-]*?)(?::([1-9][0-9]{0,6})(?:-([1-9][0-9]{0,6}))?)?$/u.exec(normalized)
  if (!match) return null
  const path = match[1]!.replaceAll('\\', '/')
  const parts = path.split('/')
  if (parts.some(part => !part || part.startsWith('.') || part.endsWith('.') || part.trim() !== part ||
    /^(?:con|prn|aux|nul|com[1-9]|lpt[1-9])(?:\.|$)/i.test(part) ||
    /(?:secret|credential|password|token|private[-_]?key|api[-_]?key|keystore)/i.test(part))) return null
  if (['uploads','outputs','scratch','workspace','node_modules','target'].includes(parts[0]!.toLowerCase())) return null
  if (!/\.(?:rs|ts|tsx|js|jsx|mjs|cjs|py|go|java|kt|c|h|cpp|hpp|cs|swift|wgsl|glsl|css|scss|html|md|mdx|txt|sql)$/i.test(path)) return null
  const startLine = match[2] ? Number(match[2]) : undefined
  const endLine = match[3] ? Number(match[3]) : undefined
  if (endLine !== undefined && (startLine === undefined || endLine < startLine || endLine - startLine > 1000)) return null
  return { path, ...(startLine === undefined ? {} : {startLine}), ...(endLine === undefined ? {} : {endLine}) }
}
