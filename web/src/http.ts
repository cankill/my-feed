/** Лента прямо с компьютера, по HTTP. */
import { type Backend, Unauthorized } from './api'
import { initData, insideTelegram } from './telegram'

const KEY = 'feed-key'

function authorization(): string {
  return insideTelegram ? `tma ${initData}` : `key ${localStorage.getItem(KEY) ?? ''}`
}

async function send(method: string, path: string, body?: unknown): Promise<Response> {
  const response = await fetch(`/api${path}`, {
    method,
    headers: {
      Authorization: authorization(),
      ...(body !== undefined && { 'Content-Type': 'application/json' }),
    },
    body: body === undefined ? undefined : JSON.stringify(body),
  })
  if (response.status === 401) throw new Unauthorized()
  if (!response.ok) throw new Error(`Сервер ответил ${response.status}`)
  return response
}

// Запросы идут строго по очереди. Иначе отмена может обогнать сам свайп,
// а новая страница ленты — вернуть пост, который ещё сохраняется.
let queue: Promise<unknown> = Promise.resolve()

function request(method: string, path: string, body?: unknown): Promise<Response> {
  const result = queue.then(() => send(method, path, body))
  queue = result.catch(() => {})
  return result
}

const pictures = new Map<number, Promise<string>>()

/** `<img>` не умеет передавать ключ, поэтому скачиваем сами. */
function picture(id: number): Promise<string> {
  let url = pictures.get(id)
  if (!url) {
    url = send('GET', `/pictures/${id}`)
      .then((response) => response.blob())
      .then((blob) => URL.createObjectURL(blob))
    url.catch(() => pictures.delete(id))
    pictures.set(id, url)
  }
  return url
}

const afterParam = (after?: number) => (after === undefined ? '' : `?after=${after}`)

export const http: Backend = {
  loginLabel: insideTelegram ? null : 'Ключ LOCAL_KEY из файла .env',
  saveLogin: (key) => localStorage.setItem(KEY, key),
  loadFeed: async (after) => (await request('GET', `/feed${afterParam(after)}`)).json(),
  loadSwiped: async (verdict, after) =>
    (await request('GET', `/swiped/${verdict}${afterParam(after)}`)).json(),
  swipe: (id, verdict, reason) => request('PUT', `/posts/${id}/swipe`, { verdict, reason }),
  undoSwipe: (id) => request('DELETE', `/posts/${id}/swipe`),
  setSummaryOnly: (id, on) => request(on ? 'PUT' : 'DELETE', `/posts/${id}/summary`),
  picture,
  onUnsent: () => () => {},
}
