import { createContext } from 'react'
import type { WidgetSize } from './catalog'

/** The size of the Dashboard cell that a widget is drawn in. A widget fills its cell. Outside the Dashboard (a
    downloader's page) there is no cell, and a widget is a panel as high as its content. */
export const CellSize = createContext<WidgetSize | undefined>(undefined)
