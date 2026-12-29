import { readFileSync } from 'node:fs'
import { join } from 'node:path'

export function readInstalledModules(installDirectory: string): Readonly<Record<string, string>> {
  try {
    const value = JSON.parse(readFileSync(join(installDirectory, 'evohime.components.json'), 'utf8')) as {
      components?: Array<{ id?: unknown; version?: unknown }>
    }
    const result: Record<string, string> = {}
    for (const component of value.components ?? []) {
      if (typeof component.id === 'string' && typeof component.version === 'string') {
        result[component.id] = component.version
      }
    }
    return result
  } catch {
    return {}
  }
}

/** Fresh installed-manifest observation for signed control receipts. A missing,
 * malformed or ambiguous manifest is unavailable, never a successful cached
 * observation. Versions are still manifest metadata, not executable hashes. */
export function readInstalledModulesObservation(installDirectory: string): Readonly<Record<string, string>> | null {
  try {
    const value = JSON.parse(readFileSync(join(installDirectory, 'evohime.components.json'), 'utf8')) as unknown
    if (typeof value !== 'object' || value === null || Array.isArray(value)) return null
    const components = (value as {components?: unknown}).components
    if (!Array.isArray(components) || components.length === 0 || components.length > 64) return null
    const result: Record<string, string> = Object.create(null) as Record<string, string>
    for (const component of components) {
      if (typeof component !== 'object' || component === null || Array.isArray(component)) return null
      const {id,version} = component as {id?: unknown; version?: unknown}
      if (typeof id !== 'string' || !/^[a-z0-9-]{1,48}$/.test(id)
        || typeof version !== 'string' || version.length > 32 || !/^[0-9]+\.[0-9]+\.[0-9]+$/.test(version)
        || Object.hasOwn(result,id)) return null
      result[id] = version
    }
    return result
  } catch { return null }
}
