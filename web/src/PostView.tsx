import { useState } from 'react'
import type { AdSign, Media, Post } from './api'
import { Link } from './Link'
import { Pictures } from './Pictures'
import { RichText } from './RichText'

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

export function PostView({ post }: { post: Post }) {
  const { text_first, preview, buttons, files = [] } = post.layout
  const [translated, setTranslated] = useState(false)
  const translation = translated ? post.translation : undefined
  // В посте со ссылкой единственная картинка — это её превью.
  const pictures = preview ? [] : post.pictures
  const { text: words, entities } = translation ?? { text: post.text, entities: post.layout.entities }
  const text = words && <RichText key={String(translated)} text={words} entities={entities} />
  return (
    <>
      <header className="post-head">
        <strong>{post.channel}</strong>
        <time dateTime={post.posted_at}>{dateFormat.format(new Date(post.posted_at))}</time>
      </header>
      <AdLabel signs={post.ad_signs} />
      {text_first && text}
      {pictures.length > 0 && <Pictures pictures={pictures} url={post.url} />}
      {files.length > 0 && (
        <ul className="files">
          {files.map((name, i) => (
            <li key={i}>
              <Link url={post.url}>{name}</Link>
            </li>
          ))}
        </ul>
      )}
      {post.media && pictures.length === 0 && files.length === 0 && (
        <p className="media">
          {mediaNames[post.media]}
          {post.media_count > 1 && ` × ${post.media_count}`}
        </p>
      )}
      {!text_first && text}
      {preview && (
        <aside className="preview">
          {preview.site && <Link url={preview.url}>{preview.site}</Link>}
          {preview.title && <strong>{translation?.title ?? preview.title}</strong>}
          {preview.description && <p>{translation?.description ?? preview.description}</p>}
          {post.pictures.length > 0 && <Pictures pictures={post.pictures} url={preview.url} />}
        </aside>
      )}
      {buttons?.map((row, i) => (
        <div key={i} className="links">
          {row.map((button, j) => (
            <Link key={j} url={button.url}>
              {button.text}
            </Link>
          ))}
        </div>
      ))}
      <p className="source">
        <Link url={post.url}>Открыть в Telegram</Link>
        {post.translation && (
          <button lang="ru" onClick={() => setTranslated(!translated)}>
            {translated ? 'Оригинал' : 'Перевести'}
          </button>
        )}
      </p>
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
