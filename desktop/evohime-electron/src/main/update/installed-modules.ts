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
