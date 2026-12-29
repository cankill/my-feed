import type { MouseEvent } from 'react'
import type { AdSign, Media, Post } from './api'
import { openLink } from './telegram'

const mediaNames: Record<Media, string> = {
  photo: 'Фото',
  video: 'Видео',
  audio: 'Аудио',
  file: 'Файл',
  poll: 'Опрос',
  other: 'Вложение',
}

const adNames: Record<AdSign, string> = {
  erid: 'маркировка erid',
  label: 'пометка в тексте',
  advertiser: 'указан рекламодатель',
  promo: 'промокод',
  betting: 'ставки',
  offer: 'призыв купить или записаться',
}
/** Обязательная по закону маркировка. Остальные признаки бывают и в обычных постах. */
const certain: AdSign[] = ['erid', 'label', 'advertiser']

function AdLabel({ signs }: { signs: AdSign[] }) {
  if (signs.length === 0) return null
  const title = signs.some((s) => certain.includes(s)) ? 'Реклама' : 'Похоже на рекламу'
  return (
    <p className="ad">
      <strong>{title}</strong>: {signs.map((s) => adNames[s]).join(', ')}
    </p>
  )
}

const dateFormat = new Intl.DateTimeFormat('ru', {
  day: 'numeric',
  month: 'short',
  hour: '2-digit',
  minute: '2-digit',
})

function follow(event: MouseEvent<HTMLAnchorElement>) {
  event.preventDefault()
  openLink(event.currentTarget.href)
}

function Link({ url, children }: { url: string; children: string }) {
  return (
    <a href={url} onClick={follow} draggable={false}>
      {children}
    </a>
  )
}

/** Адреса в тексте становятся ссылками, знаки препинания в конце к ним не относятся. */
function withLinks(text: string) {
  return text
    .split(/(https?:\/\/[^\s<>«»]*[^\s<>«».,:;!?)\]'"])/)
    .map((part, i) =>
      i % 2 ? (
        <Link key={i} url={part}>
          {part}
        </Link>
      ) : (
        part
      ),
    )
}

export function PostView({ post }: { post: Post }) {
  return (
    <>
      <header className="post-head">
        <strong>{post.channel}</strong>
        <time dateTime={post.posted_at}>{dateFormat.format(new Date(post.posted_at))}</time>
      </header>
      <AdLabel signs={post.ad_signs} />
      {post.media && (
        <p className="media">
          {mediaNames[post.media]}
          {post.media_count > 1 && ` × ${post.media_count}`}
        </p>
      )}
      {post.text && <p className="text">{withLinks(post.text)}</p>}
      <Link url={post.url}>Открыть в Telegram</Link>
      {post.copies.length > 0 && (
        <div className="copies">
          <p>Об этом же:</p>
          <ul>
            {post.copies.map((copy) => (
              <li key={copy.url}>
                <Link url={copy.url}>{copy.channel}</Link>
              </li>
            ))}
          </ul>
        </div>
      )}
    </>
  )
}
