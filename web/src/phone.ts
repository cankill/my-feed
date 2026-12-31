/**
 * Лента без сервера. Компьютер закрепляет в закрытом канале файл feed.bin, а телефон —
 * файл swipes.bin в чате с ботом. Картинки лежат в канале пачками, в файлах pictures.bin.
 * Всё зашифровано, ключ есть только у компьютера и телефона.
 *
 * Решения сразу сохраняются на телефоне и живут там, пока компьютер не подтвердит,
 * что записал их в базу. Поэтому разбирать ленту можно и без связи.
 */
import {
  type Backend,
  type FeedPage,
  type Post,
  type Reason,
  type Verdict,
  Unauthorized,
} from './api'

const TELEGRAM = import.meta.env.VITE_TELEGRAM_API ?? 'https://api.telegram.org'
const FEED = 'feed.bin'
const SWIPES = 'swipes.bin'
const PICTURES = 'pictures.bin'
const PAGE = 20
/** Ждём паузы в свайпах, чтобы не менять файл на каждый. */
const SEND_AFTER = 4_000
const RETRY_AFTER = 30_000
const DOWNLOAD_TIMEOUT = 60_000

interface Config {
  token: string
  key: string
  channel: number
  owner: number
}

interface Pack {
  file_id: string
  pictures: number[]
}

interface Snapshot {
  posts: Post[]
  remaining: number
  like: Post[]
  trash: Post[]
  read: Post[]
  packs: Pack[]
  applied: string[]
}

interface Action {
  key: string
  at: number
  id: number
  /** `null` — отмена. */
  verdict: Verdict | null
  reason?: Reason
  /** Вместо решения о посте: включить или выключить саммари его канала. */
  summary?: boolean
}

interface Pinned {
  message_id: number
  document?: { file_id: string; file_unique_id: string; file_name?: string }
}

class Refused extends Error {}

function read<T>(name: string): T | undefined {
  const text = localStorage.getItem(`phone-${name}`)
  return text === null ? undefined : (JSON.parse(text) as T)
}

function write(name: string, value: unknown) {
  localStorage.setItem(`phone-${name}`, JSON.stringify(value))
}

/** Дополняет ленту, которую выложила прежняя версия программы на компьютере. */
function complete(old: Snapshot | undefined): Snapshot | undefined {
  if (!old) return undefined
  const posts = (list: Post[] = []) => list.map((p) => ({
      ...p,
      // Номера канала раньше не было. Считаем такой пост отдельным каналом, чтобы не задеть чужие.
      channel_id: p.channel_id ?? -p.id,
      layout: p.layout ?? {},
      pictures: p.pictures ?? [],
      summary: p.summary ?? false,
      summary_only: p.summary_only ?? false,
    }))
  return {
    ...old,
    posts: posts(old.posts),
    like: posts(old.like),
    trash: posts(old.trash),
    read: posts(old.read),
    packs: old.packs ?? [],
  }
}

let config = read<Config>('config')
let snapshot = complete(read<Snapshot>('snapshot'))
let version = read<string>('version')
let actions = read<Action[]>('actions') ?? []
let unsent = new Set(read<string[]>('unsent') ?? [])

function saveActions() {
  write('actions', actions)
  write('unsent', [...unsent])
  for (const listener of listeners) listener(unsent.size)
}

const listeners = new Set<(count: number) => void>()

// --- Bot API ---

async function call<T>(method: string, fields: Record<string, string | File>): Promise<T> {
  if (!config) throw new Unauthorized()
  // Форма, а не JSON: на JSON браузер сначала шлёт OPTIONS, а Telegram его не понимает.
  const body = new FormData()
  for (const [name, value] of Object.entries(fields)) body.append(name, value)
  const response = await fetch(`${TELEGRAM}/bot${config.token}/${method}`, {
    method: 'POST',
    body,
  })
  if (response.status === 401 || response.status === 404) throw new Unauthorized()
  const answer = await response.json()
  if (answer.ok) return answer.result
  throw answer.error_code === 400
    ? new Refused(answer.description)
    : new Error(`Telegram ответил: ${answer.description}`)
}

async function pinned(chat: number, name: string): Promise<Pinned | undefined> {
  const info = await call<{ pinned_message?: Pinned }>('getChat', { chat_id: String(chat) })
  return info.pinned_message?.document?.file_name === name ? info.pinned_message : undefined
}

async function download(file_id: string, name: string): Promise<ArrayBuffer> {
  const file = await call<{ file_path: string }>('getFile', { file_id })
  const text = await runFile(`${TELEGRAM}/file/bot${config!.token}/${file.file_path}`)
  return open(name, text)
}

async function downloadJson(message: Pinned, name: string): Promise<unknown> {
  const bytes = await download(message.document!.file_id, name)
  return JSON.parse(new TextDecoder().decode(bytes))
}

/**
 * Прочитать файл через fetch Telegram странице не даёт (нет заголовка CORS), но подключить
 * его как скрипт можно. Поэтому файл — это вызов `feedFile("…base64…")`. Выполняем его
 * в изолированной рамке: до ключа и решений на странице ему оттуда не добраться.
 */
function runFile(url: string): Promise<string> {
  return new Promise((resolve, reject) => {
    const frame = document.createElement('iframe')
    const finish = () => {
      window.removeEventListener('message', receive)
      clearTimeout(timeout)
      frame.remove()
    }
    const receive = ({ source, data }: MessageEvent) => {
      if (source !== frame.contentWindow) return
      finish()
      if (typeof data.text === 'string') resolve(data.text)
      else if (data.failed) reject(new TypeError('Файл не скачался'))
      else reject(new Error('Файл в старом виде: обновите программу на компьютере'))
    }
    const timeout = setTimeout(() => {
      finish()
      reject(new TypeError('Файл не скачался вовремя'))
    }, DOWNLOAD_TIMEOUT)
    window.addEventListener('message', receive)
    frame.hidden = true
    frame.setAttribute('sandbox', 'allow-scripts')
    frame.srcdoc = `<script>
      const answer = {}
      function feedFile(text) { answer.text = text }
    </script>
    <script src="${encodeURI(url)}" onerror="answer.failed = true"></script>
    <script>parent.postMessage(answer, '*')</script>`
    document.body.append(frame)
  })
}

async function upload(chat: number, name: string, old: Pinned | undefined, bytes: BlobPart) {
  const file = new File([bytes], name)
  const chat_id = String(chat)
  if (old) {
    try {
      const media = JSON.stringify({ type: 'document', media: 'attach://file' })
      const message_id = String(old.message_id)
      await call('editMessageMedia', { chat_id, message_id, media, file })
      return
    } catch (error) {
      // Сообщение удалили или его больше нельзя менять: заводим новое.
      if (!(error instanceof Refused)) throw error
    }
  }
  const quiet = { chat_id, disable_notification: 'true' }
  const sent = await call<Pinned>('sendDocument', { ...quiet, document: file })
  await call('pinChatMessage', { ...quiet, message_id: String(sent.message_id) })
}

// --- Шифрование: AES-256-GCM, первые 12 байт — nonce ---

const cryptoKey = () =>
  crypto.subtle.importKey(
    'raw',
    Uint8Array.from(config!.key.match(/../g)!, (byte) => parseInt(byte, 16)),
    'AES-GCM',
    false,
    ['encrypt', 'decrypt'],
  )

const parameters = (name: string, iv: BufferSource) => ({
  name: 'AES-GCM',
  iv,
  additionalData: new TextEncoder().encode(name),
})

async function open(name: string, text: string): Promise<ArrayBuffer> {
  try {
    const bytes = Uint8Array.from(atob(text), (char) => char.charCodeAt(0))
    const nonce = bytes.slice(0, 12)
    const key = await cryptoKey()
    return await crypto.subtle.decrypt(parameters(name, nonce), key, bytes.slice(12))
  } catch {
    // Ключ на компьютере сменили: старый код подключения больше не годится.
    throw new Unauthorized()
  }
}

async function seal(name: string, text: string): Promise<Blob> {
  const nonce = crypto.getRandomValues(new Uint8Array(12))
  const plain = new TextEncoder().encode(text)
  const sealed = await crypto.subtle.encrypt(parameters(name, nonce), await cryptoKey(), plain)
  let bytes = ''
  for (const byte of [...nonce, ...new Uint8Array(sealed)]) bytes += String.fromCharCode(byte)
  return new Blob([`feedFile("${btoa(bytes)}")`])
}

// --- Обмен ---

async function refresh() {
  if (!config) throw new Unauthorized()
  const message = await pinned(config.channel, FEED)
  if (!message) throw new Error('Компьютер ещё не выложил ленту')
  if (message.document!.file_unique_id === version && snapshot) return
  snapshot = complete((await downloadJson(message, FEED)) as Snapshot)!
  version = message.document!.file_unique_id
  write('snapshot', snapshot)
  write('version', version)
  const applied = new Set(snapshot.applied)
  actions = actions.filter((a) => !applied.has(a.key))
  unsent = new Set([...unsent].filter((key) => !applied.has(key)))
  saveActions()
}

let sending = false
let timer: number | undefined

function sendLater(delay: number) {
  clearTimeout(timer)
  timer = window.setTimeout(() => void send(), delay)
}

async function othersActions(file: Pinned): Promise<Action[]> {
  try {
    return (await downloadJson(file, SWIPES)) as Action[]
  } catch (error) {
    // Файл остался от прежнего ключа, компьютер его тоже не прочтёт.
    if (error instanceof Unauthorized) return []
    throw error
  }
}

/** Отправляет решения. Ещё не записанные решения с других устройств остаются в файле. */
async function send() {
  if (sending || !config || unsent.size === 0) return
  sending = true
  const now = [...actions]
  let failed = false
  try {
    const old = await pinned(config.owner, SWIPES)
    const theirs = old ? await othersActions(old) : []
    const applied = new Set(snapshot?.applied)
    const all = new Map([...theirs, ...now].map((a) => [a.key, a]))
    const rest = [...all.values()].filter((a) => !applied.has(a.key))
    await upload(config.owner, SWIPES, old, await seal(SWIPES, JSON.stringify(rest)))
    for (const action of now) unsent.delete(action.key)
    saveActions()
  } catch (error) {
    failed = true
    console.warn('решения не отправлены', error)
  } finally {
    sending = false
  }
  if (unsent.size > 0) sendLater(failed ? RETRY_AFTER : SEND_AFTER)
}

function decide(id: number, decision: Pick<Action, 'verdict' | 'reason' | 'summary'>) {
  // Время строго растёт, даже если часы телефона перевели назад.
  const at = Math.max(Date.now(), (actions.at(-1)?.at ?? 0) + 1)
  const key = crypto.randomUUID()
  actions.push({ key, at, id, ...decision })
  unsent.add(key)
  saveActions()
  sendLater(SEND_AFTER)
}

// --- Картинки ---

const opened = new Map<string, Promise<Map<number, string>>>()

/** Файл: длина заголовка (4 байта), заголовок `[[id, размер], …]`, картинки подряд. */
async function openPack(file_id: string): Promise<Map<number, string>> {
  const file = await download(file_id, PICTURES)
  const size = new DataView(file).getUint32(0, true)
  let start = 4 + size
  const header: [number, number][] = JSON.parse(new TextDecoder().decode(file.slice(4, start)))
  return new Map(
    header.map(([id, length]) => {
      const blob = new Blob([file.slice(start, (start += length))], { type: 'image/jpeg' })
      return [id, URL.createObjectURL(blob)]
    }),
  )
}

async function picture(id: number): Promise<string | undefined> {
  const file_id = snapshot?.packs.find((p) => p.pictures.includes(id))?.file_id
  if (!file_id) return undefined
  let pack = opened.get(file_id)
  if (!pack) {
    pack = openPack(file_id)
    pack.catch(() => opened.delete(file_id))
    opened.set(file_id, pack)
  }
  return (await pack).get(id)
}

// --- Лента с учётом решений, о которых компьютер ещё не знает ---

function view() {
  const { posts, like, trash, read, remaining } = snapshot!
  const done = [...like, ...trash, ...read]
  const known = [...posts, ...done]
  const storyOf = new Map(known.map((p) => [p.id, p.story]))
  const channelOf = new Map(known.map((p) => [p.id, p.channel_id]))
  const latest = new Map<number, Action>()
  /** Каналы, у которых только что переключили саммари. */
  const modes = new Map<number, Action>()
  for (const action of actions) {
    const story = storyOf.get(action.id)
    if (story === undefined) continue
    if (action.summary === undefined) latest.set(story, action)
    else modes.set(channelOf.get(action.id)!, action)
  }
  /** Пост ушёл в выжимку. Возвращённый в ленту уже после этого остаётся. */
  const summarized = (p: Post) => {
    const mode = modes.get(p.channel_id)
    return !p.summary && !!mode?.summary && mode.at > (latest.get(p.story)?.at ?? 0)
  }

  const reopened = done.filter((p) => latest.get(p.story)?.verdict === null)
  const stories = new Map([...reopened, ...posts].map((p) => [p.story, p]))
  const open = [...stories.values()]
    .filter((p) => !latest.get(p.story)?.verdict && !summarized(p))
    .map((p) => ({ ...p, summary_only: modes.get(p.channel_id)?.summary ?? p.summary_only }))
    .sort((a, b) => Date.parse(b.posted_at) - Date.parse(a.posted_at) || b.id - a.id)

  const swiped = (verdict: Verdict) => {
    const fresh = [...latest.values()]
      .filter((a) => a.verdict === verdict)
      .sort((a, b) => b.at - a.at)
      .map((a) => ({ ...known.find((p) => p.id === a.id)!, reason: a.reason ?? null }))
    const old = { like, trash, read }[verdict].filter((p) => !latest.has(p.story))
    return [...fresh, ...old]
  }
  return { open, remaining: remaining + open.length - posts.length, swiped }
}

/** Страница списка после указанного поста. */
function pageAfter(posts: Post[], after: number | undefined): Post[] {
  const start = after === undefined ? 0 : posts.findIndex((p) => p.id === after) + 1
  return posts.slice(start, start + PAGE)
}

async function refreshOrKeep() {
  try {
    await refresh()
  } catch (error) {
    // Без связи показываем то, что уже скачано.
    if (!snapshot || error instanceof Unauthorized) throw error
  }
}

async function loadFeed(after?: number): Promise<FeedPage> {
  if (unsent.size > 0) sendLater(0)
  await refreshOrKeep()
  const { open, remaining } = view()
  // Пост, на котором остановились, уже разобран, поэтому ищем место по дате, а не по номеру.
  const { posts, like, trash, read } = snapshot!
  const last = [...posts, ...like, ...trash, ...read].find((p) => p.id === after)
  const rest = last
    ? open.filter((p) => {
        const gap = Date.parse(p.posted_at) - Date.parse(last.posted_at)
        return gap < 0 || (gap === 0 && p.id < last.id)
      })
    : open
  return { posts: rest.slice(0, PAGE), remaining }
}

function parseCode(text: string): Config {
  try {
    const json = atob(text.trim().replaceAll('-', '+').replaceAll('_', '/'))
    const { token, key, channel, owner } = JSON.parse(json)
    if (token && /^[0-9a-f]{64}$/i.test(key) && channel && owner) {
      return { token, key, channel, owner }
    }
  } catch {
    // Ниже одна ошибка на все случаи.
  }
  throw new Error('Код подключения не подходит, скопируйте его целиком')
}

export const phone: Backend = {
  loginLabel: 'Код подключения с компьютера',
  saveLogin(text) {
    config = parseCode(text)
    write('config', config)
    snapshot = undefined
    version = undefined
  },
  loadFeed,
  async loadSwiped(verdict, after) {
    if (after === undefined) await refreshOrKeep()
    return pageAfter(view().swiped(verdict), after)
  },
  swipe: async (id, verdict, reason) => decide(id, { verdict, reason }),
  undoSwipe: async (id) => decide(id, { verdict: null }),
  setSummaryOnly: async (id, summary) => decide(id, { verdict: null, summary }),
  picture,
  onUnsent(listener) {
    listeners.add(listener)
    listener(unsent.size)
    return () => listeners.delete(listener)
  },
}

if (import.meta.env.VITE_BACKEND === 'phone') {
  window.addEventListener('online', () => void send())
  // Мини-приложение могут закрыть сразу после последнего свайпа.
  document.addEventListener('visibilitychange', () => {
    if (document.visibilityState === 'hidden') void send()
  })
}
