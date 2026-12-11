import { startServers, stopServers } from './support/servers'

export default async function globalSetup() {
  const s = await startServers()
  // The workers inherit the environment of this process.
  process.env.E2E_APP_URL = s.appUrl
  process.env.E2E_MOSS_URL = s.mossUrl
  process.env.E2E_DATA_DIR = s.dataDir
  const stop = () => { void stopServers().then(() => process.exit(1)) }
  process.once('SIGINT', stop)
  process.once('SIGTERM', stop)
}
