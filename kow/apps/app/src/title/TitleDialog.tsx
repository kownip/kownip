// The shell of a title's editing dialogs (Monitoring, and later Manage files, History, Edit and Delete). It is the shared
// Drawer: a modal in the middle of the window on a wide screen, and a bottom sheet at phone width (grab bar, drag down
// or a tap on the backdrop closes it, safe-area padding). Escape closes both.
import type { ReactNode } from 'react'
import { Drawer, usePhoneLayout } from '@kow/shared'
import './TitleDialog.css'

export function TitleDialog({ title, description, footer, className, onClose, children }: {
  title: string
  /** A short line under the title (the title's name). Only the modal shows it. */
  description?: ReactNode
  /** The actions under the scrolling body, for example Cancel and Save. */
  footer?: ReactNode
  className?: string
  onClose: () => void
  children: ReactNode
}) {
  const phone = usePhoneLayout()
  return (
    <Drawer variant={phone ? 'bottom' : 'modal'} title={title} description={description} footer={footer} onClose={onClose}
      className={`tdlg${className ? ` ${className}` : ''}`}>
      {children}
    </Drawer>
  )
}
