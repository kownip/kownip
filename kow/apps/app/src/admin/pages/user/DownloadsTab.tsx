import { DownloadIcon, EmptyState } from '@kow/shared'
import type { UserTabProps } from './userTabs'
import { Card } from '../insights/InsightsParts'

/** kownip keeps no copies on a user's devices, so the tab says so. */
export function DownloadsTab({ user }: UserTabProps) {
  return (
    <Card title="Downloads">
      <EmptyState fill={false} icon={<DownloadIcon />}>
        {`Titles play from the server, and kownip keeps no copies on the devices of ${user.display_name}. There is nothing to list or remove here.`}
      </EmptyState>
    </Card>
  )
}
