import { StrictMode } from 'react'
import { createRoot } from 'react-dom/client'
import { animateHistory, ErrorBoundary, installScheme, installSheen, loadConfig } from '@kow/shared'
import { loadAdmin } from './adminChunk'
import { App } from './App'
import { installStaleBuildReload } from './staleBuild'
import './styles.css'

const root = document.getElementById('root')
if (!root) throw new Error('missing #root')

installStaleBuildReload()
installSheen()
installScheme()
animateHistory((hash) => (hash.startsWith('#/admin') ? loadAdmin() : undefined))

void loadConfig().then(() => {
  createRoot(root).render(
    <StrictMode>
      <ErrorBoundary>
        <App />
      </ErrorBoundary>
    </StrictMode>,
  )
})
