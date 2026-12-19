import { basename, dirname, join, resolve } from 'node:path'

/** Returns a user-data directory reserved for the updater process. */
export function updaterUserDataDirectory(appDataDirectory: string): string {
  return join(appDataDirectory, 'EvoHimeUpdater')
}

/** Resolves the installation root for packaged and development Electron arguments. */
export function updaterInstallDirectory(argv: readonly string[], executablePath: string): string {
  const index = argv.indexOf('--install-dir')
  if (index >= 0) {
    const value = argv[index + 1]
    if (!value?.trim() || value.startsWith('--')) throw new Error('Не указан каталог установки EvoHime.')
    return resolve(value)
  }
  const executableDirectory = dirname(executablePath)
  return basename(executableDirectory).toLowerCase() === 'updater'
    ? resolve(executableDirectory, '..')
    : resolve(executableDirectory)
}
