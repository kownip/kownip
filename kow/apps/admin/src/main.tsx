import { StrictMode } from 'react'
import { createRoot } from 'react-dom/client'
import { loadConfig } from '@kow/shared'
import { applyPrefs } from './prefs'
import { App } from './App'
import './styles/index.css'

const root = document.getElementById('root')
if (!root) throw new Error('missing #root')

applyPrefs()

void loadConfig().then(() => {
  createRoot(root).render(
    <StrictMode>
      <App />
    </StrictMode>,
  )
})
