import { createRoot } from 'react-dom/client'
import { App } from './App'
import './styles.css'

// StrictMode is left out on purpose: its double-run of effects in development
// would open every SSH connection twice.
createRoot(document.getElementById('root')!).render(<App />)
