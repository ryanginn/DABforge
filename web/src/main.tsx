import { StrictMode } from 'react'
import { createRoot } from 'react-dom/client'
import { App } from './App'
import { installTips } from './tips'
import '@fontsource-variable/figtree'
import '@fontsource-variable/jetbrains-mono'
import './styles.css'
import './theme.css'

installTips()

createRoot(document.getElementById('root')!).render(
  <StrictMode>
    <App />
  </StrictMode>,
)
