import { useState, type ReactNode } from 'react'
import { QueryClient, QueryClientProvider, dehydrate, hydrate, useQueryClient, type DefaultedQueryObserverOptions, type QueryKey, type QueryObserverOptions } from '@tanstack/react-query'
import { BODIES } from './bodies'
import type { Dashboard as DashboardData } from '../../api/queries/jobs'
import { widgetDef, type WidgetId, type WidgetSize } from './catalog'
import { CellSize } from './cell'
import { cellSizeOf } from './layout'
import type { Attention } from './model'
import { SketchOf } from './Sketch'

/** A client that answers from what the page has read and never asks the server. */
class ReadClient extends QueryClient {
  override defaultQueryOptions<Fn, E, Data, QueryData, Key extends QueryKey, Page>(
    options: QueryObserverOptions<Fn, E, Data, QueryData, Key, Page> | DefaultedQueryObserverOptions<Fn, E, Data, QueryData, Key>,
  ): DefaultedQueryObserverOptions<Fn, E, Data, QueryData, Key> {
    return { ...super.defaultQueryOptions(options), enabled: false, refetchInterval: false }
  }
}

/** Holds the figures of the page as they are now, for the previews in it. */
export function PreviewData({ children }: { children: ReactNode }) {
  const client = useQueryClient()
  const [read] = useState(() => {
    const copy = new ReadClient()
    hydrate(copy, dehydrate(client))
    return copy
  })
  return <QueryClientProvider client={read}>{children}</QueryClientProvider>
}

const nothing = () => {}

/** A widget as it would look on the page, drawn smaller. Where its data was not read yet there is a sketch in its place
    (Dashboard.css looks for the empty body). It is a picture: nobody can press it, and a screen reader skips it. */
export function WidgetPreview({ id, size, grid, row, scale, data, attention }: {
  id: WidgetId
  size: WidgetSize
  grid: { columns: number; cell: number; gap: number }
  /** The height of a row of the grid, in px. */
  row: number
  scale: number
  data: DashboardData
  attention: Attention[]
}) {
  const Body = BODIES[id]
  const { width, height } = cellSizeOf({ id, size }, grid, row)
  return (
    <div className="dash-preview" inert aria-hidden="true" style={{ inlineSize: width * scale, blockSize: height * scale }}>
      <SketchOf id={id} size={size} columns={grid.columns} />
      <div className="dash-cell dash-preview-cell" data-size={size} style={{ inlineSize: width, blockSize: height, scale }}>
        <div className="dash-cell-body">
          <CellSize value={size}><Body size={size} option={widgetDef(id).choice?.initial} onOption={nothing} data={data} attention={attention} /></CellSize>
        </div>
      </div>
    </div>
  )
}
