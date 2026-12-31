import { onReturn } from './telegram'

const TRIED = 'updated-to'

/** Имена файлов страницы. Сборщик меняет имя вместе с содержимым, поэтому это и есть версия. */
function version(page: Document): string {
  const files = page.querySelectorAll('script[type=module][src], link[rel=stylesheet][href]')
  return [...files].map((f) => f.getAttribute('src') ?? f.getAttribute('href')).join(' ')
}

/** Адрес с меткой версии: по прежнему адресу Telegram мог бы снова показать сохранённую страницу. */
function reload(latest: string) {
  const url = new URL(location.href)
  url.searchParams.set('v', latest.replace(/[^\w]+/g, '-').slice(-40))
  // Часть после # не трогаем: в ней Telegram передаёт данные для входа.
  location.replace(url)
}

let checking = false

async function check() {
  if (checking) return
  checking = true
  // Если человек уже читает, страницу у него из-под пальца не убираем: обновимся в другой раз.
  let touched = false
  const touch = () => (touched = true)
  const events = ['pointerdown', 'wheel', 'keydown'] as const
  for (const name of events) window.addEventListener(name, touch, { once: true, passive: true })
  try {
    const response = await fetch(location.pathname, { cache: 'no-store' })
    if (!response.ok) return
    const latest = version(new DOMParser().parseFromString(await response.text(), 'text/html'))
    if (!latest || latest === version(document) || touched) return
    // Второй раз ради той же версии не перезагружаемся, иначе можно зациклиться.
    if (sessionStorage.getItem(TRIED) === latest) return
    sessionStorage.setItem(TRIED, latest)
    reload(latest)
  } catch {
    // Нет связи: остаёмся на той версии, что есть.
  } finally {
    for (const name of events) window.removeEventListener(name, touch)
    checking = false
  }
}

/** Проверяет новую версию при открытии и каждый раз, когда к ленте возвращаются. */
export function keepUpdated() {
  void check()
  onReturn(() => void check())
}
