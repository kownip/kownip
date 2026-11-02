import { StrictMode } from 'react'
import { createRoot } from 'react-dom/client'
import { installSheen, loadConfig } from '@kow/shared'
import { applyPrefs } from './prefs'
import { App } from './App'
import './styles/index.css'

const root = document.getElementById('root')
if (!root) throw new Error('missing #root')

applyPrefs()

installSheen()

void loadConfig().then(() => {
  createRoot(root).render(
    <StrictMode>
      <App />
    </StrictMode>,
  )
})
