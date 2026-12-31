import { Globals } from '@react-spring/web'
import { createRoot } from 'react-dom/client'
import { App } from './App'
import './styles.css'
import { setUp } from './telegram'
import { keepUpdated } from './update'

setUp()
keepUpdated()
Globals.assign({
  skipAnimation: window.matchMedia('(prefers-reduced-motion: reduce)').matches,
})
createRoot(document.getElementById('root')!).render(<App />)
