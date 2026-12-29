/** `read` — просто прочитал: пост уходит из ленты, но на обучение не влияет. */
export type Verdict = 'like' | 'trash' | 'read'
/** Решения, у которых есть свой список. */
export type Listed = Exclude<Verdict, 'read'>
export type Reason = 'ad' | 'exclude' | 'off_topic' | 'seen'
export type Media = 'photo' | 'video' | 'audio' | 'file' | 'poll' | 'other'

export type AdSign = 'erid' | 'label' | 'advertiser' | 'promo' | 'betting' | 'offer'

export interface Post {
  id: number
  channel: string
  url: string
  posted_at: string
  text: string
  media: Media | null
  media_count: number
  reason: Reason | null
  ad_signs: AdSign[]
  /** Общий номер у всех постов об одной новости. */
  story: number
  /** Та же новость в других каналах. */
  copies: { channel: string; url: string }[]
}

export interface FeedPage {
  posts: Post[]
  remaining: number
}

export const reasons: Record<Reason, string> = {
  ad: 'Реклама',
  exclude: 'Исключить',
  off_topic: 'Не моя тема',
  seen: 'Уже видел',
}

/** Ключ или код не подошли: нужно войти заново. */
export class Unauthorized extends Error {}

/** Откуда лента берёт посты и куда отдаёт решения. */
export interface Backend {
  /** Что просить при входе. `null` — вводить нечего, вход через Telegram. */
  loginLabel: string | null
  saveLogin(text: string): void
  loadFeed(after?: number): Promise<FeedPage>
  loadSwiped(verdict: Listed, after?: number): Promise<Post[]>
  swipe(id: number, verdict: Verdict, reason?: Reason): Promise<unknown>
  undoSwipe(id: number): Promise<unknown>
  /** Сообщает, сколько решений ещё не отправлено. */
  onUnsent(listener: (count: number) => void): () => void
}
