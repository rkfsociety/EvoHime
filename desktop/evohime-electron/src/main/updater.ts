import { app } from 'electron'

import { JsonlLogger } from './diagnostics/logger'
import { dataDirectory, logDirectory } from './paths'
import { diagnosticDeviceId } from './diagnostics/device-id'
import { hardenProcess, type HardeningOptions } from './security'
import { updaterUserDataDirectory } from './updater-instance'
import { runUpdaterApplication } from './updater-window'

// The updater launches the shell while flushing its own logs. Give it a
// separate Electron lock so that it cannot block EvoHime.exe from starting.
app.setPath('userData', updaterUserDataDirectory(app.getPath('appData')))

const logger = new JsonlLogger({
  directory: logDirectory(),
  stream: 'updater',
  deviceId: diagnosticDeviceId(dataDirectory())
})
const log: HardeningOptions['log'] = (level, event, fields) => logger.write(level, event, fields)
const hardening: HardeningOptions = { rendererOrigin: 'file://', log }

if (!app.requestSingleInstanceLock()) {
  log('info', 'updater.second_instance_exit', {})
  void logger.flush().then((flushed) => {
    if (!flushed) process.stderr.write('EvoHime updater diagnostics flush timed out; exiting with a bounded log tail.\n')
    app.exit(0)
  })
} else {
  hardenProcess(hardening)
  void runUpdaterApplication({ ...hardening, flushLogs: () => logger.flush() }).catch((error: unknown) => {
    console.error(error instanceof Error ? error.message : String(error))
    void logger.flush().then((flushed) => {
      if (!flushed) process.stderr.write('EvoHime updater diagnostics flush timed out; exiting with a bounded log tail.\n')
      app.exit(1)
    })
  })
}
