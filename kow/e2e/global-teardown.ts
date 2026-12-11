import { stopServers } from './support/servers'

export default async function globalTeardown() {
  await stopServers()
}
