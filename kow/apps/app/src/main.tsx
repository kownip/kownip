import { StrictMode } from 'react'
import { createRoot } from 'react-dom/client'
import { loadConfig } from '@kow/shared'
import { App } from './App'
import './styles.css'

const root = document.getElementById('root')
if (!root) throw new Error('missing #root')

void loadConfig().then(() => {
  createRoot(root).render(
    <StrictMode>
      <App />
    </StrictMode>,
  )
})
