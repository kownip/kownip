import { StrictMode } from 'react'
import { createRoot } from 'react-dom/client'
import { loadConfig } from './config'
import { App } from './App'
import { installMockServer } from './mock/install'
import './styles/index.css'

const root = document.getElementById('root')
if (!root) throw new Error('missing #root')

void loadConfig().then(() => {
  // config.json is read for real above; from here on ?mock answers the moss API in the browser.
  installMockServer()
  createRoot(root).render(
    <StrictMode>
      <App />
    </StrictMode>,
  )
})
