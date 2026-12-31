/** `read` — просто прочитал: пост уходит из ленты, но на обучение не влияет. */
export type Verdict = 'like' | 'trash' | 'read'
export type Reason = 'ad' | 'exclude' | 'off_topic' | 'seen'
export type Media = 'photo' | 'video' | 'audio' | 'file' | 'poll' | 'other'

export type AdSign = 'erid' | 'label' | 'advertiser' | 'promo' | 'betting' | 'offer'

/** Размеченный кусок текста, отступы как в строках JavaScript. */
export interface Entity {
  kind:
    | 'bold'
    | 'italic'
    | 'underline'
    | 'strike'
    | 'code'
    | 'pre'
    | 'spoiler'
    | 'quote'
    | 'long_quote'
    | 'link'
    | 'url'
    | 'email'
    | 'phone'
    | 'mention'
  offset: number
  length: number
  url?: string
}

export interface Preview {
  url: string
  site: string | null
  title: string | null
  description: string | null
}

/** Оформление автора. Пустое, пока сборщик его не загрузил. */
export interface Layout {
  entities?: Entity[]
  preview?: Preview
  buttons?: { text: string; url: string }[][]
  text_first?: boolean
  /** Названия приложенных файлов и песен. */
  files?: string[]
}

export interface Picture {
  id: number
  width: number
  height: number
  video: boolean
}

/** Перевод на русский, сделанный на компьютере. */
export interface Translation {
  text: string
  entities: Entity[]
  title: string | null
  description: string | null
}

export interface Post {
  id: number
  channel_id: number
  channel: string
  url: string
  posted_at: string
  text: string
  media: Media | null
  media_count: number
  reason: Reason | 'digest' | null
  ad_signs: AdSign[]
  layout: Layout
  pictures: Picture[]
  translation?: Translation | null
  /** Общий номер у всех постов об одной новости. */
  story: number
  /** Та же новость в других каналах. */
  copies: { channel: string; url: string }[]
  /** Это карточка с выжимкой, а не пост автора. */
  summary: boolean
  /** Канал сейчас приходит только выжимкой. */
  summary_only: boolean
}

export interface FeedPage {
  posts: Post[]
  remaining: number
}

export const reasons: Record<Reason | 'digest', string> = {
  ad: 'Реклама',
  exclude: 'Исключить',
  off_topic: 'Не моя тема',
  seen: 'Уже видел',
  digest: 'Дайджест',
}

/** Ключ или код не подошли: нужно войти заново. */
export class Unauthorized extends Error {}

/** Откуда лента берёт посты и куда отдаёт решения. */
export interface Backend {
  /** Что просить при входе. `null` — вводить нечего, вход через Telegram. */
  loginLabel: string | null
  saveLogin(text: string): void
  loadFeed(after?: number): Promise<FeedPage>
  loadSwiped(verdict: Verdict, after?: number): Promise<Post[]>
  swipe(id: number, verdict: Verdict, reason?: Reason): Promise<unknown>
  undoSwipe(id: number): Promise<unknown>
  /** Включает или выключает саммари канала, которому принадлежит пост. */
  setSummaryOnly(id: number, on: boolean): Promise<unknown>
  /** Адрес картинки для `<img>`. `undefined`, если её ещё не прислали. */
  picture(id: number): Promise<string | undefined>
  /** Сообщает, сколько решений ещё не отправлено. */
  onUnsent(listener: (count: number) => void): () => void
}
