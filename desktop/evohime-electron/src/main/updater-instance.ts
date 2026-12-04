import { join } from 'node:path'

/** Returns a user-data directory reserved for the updater process. */
export function updaterUserDataDirectory(appDataDirectory: string): string {
  return join(appDataDirectory, 'EvoHimeUpdater')
}
