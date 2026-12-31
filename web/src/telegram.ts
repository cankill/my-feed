/** Часть Telegram WebApp API, которой мы пользуемся. */
interface WebApp {
  initData: string
  ready(): void
  expand(): void
  isVersionAtLeast(version: string): boolean
  disableVerticalSwipes(): void
  onEvent(name: 'activated', listener: () => void): void
  openLink(url: string): void
  openTelegramLink(url: string): void
  HapticFeedback: { impactOccurred(style: 'light' | 'medium'): void }
}

declare global {
  interface Window {
    Telegram?: { WebApp: WebApp }
  }
}

// Скрипт Telegram создаёт WebApp и в обычном браузере, но initData там пустая.
const webApp = window.Telegram?.WebApp
const app = webApp?.initData ? webApp : undefined

export const insideTelegram = app !== undefined
export const initData = app?.initData ?? ''

export function setUp() {
  if (!app) return
  app.ready()
  app.expand()
  // Иначе прокрутка длинного поста вниз сворачивает мини-приложение.
  if (app.isVersionAtLeast('7.7')) app.disableVerticalSwipes()
}

/** Ленту свернули и открыли снова. */
export function onReturn(listener: () => void) {
  document.addEventListener('visibilitychange', () => {
    if (document.visibilityState === 'visible') listener()
  })
  app?.onEvent('activated', listener)
}

export function tick() {
  if (app?.isVersionAtLeast('6.1')) app.HapticFeedback.impactOccurred('light')
}

export function openLink(url: string) {
  if (!app) window.open(url, '_blank', 'noopener')
  else if (url.startsWith('https://t.me/')) app.openTelegramLink(url)
  else app.openLink(url)
}
