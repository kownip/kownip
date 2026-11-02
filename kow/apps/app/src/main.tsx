import { StrictMode } from 'react'
import { createRoot } from 'react-dom/client'
import { installSheen, loadConfig } from '@kow/shared'
import { App } from './App'
import './styles.css'

const root = document.getElementById('root')
if (!root) throw new Error('missing #root')

installSheen()

void loadConfig().then(() => {
  createRoot(root).render(
    <StrictMode>
      <App />
    </StrictMode>,
  )
})
