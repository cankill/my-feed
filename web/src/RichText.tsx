import { type ReactNode, useState } from 'react'
import type { Entity } from './api'
import { Link } from './Link'

function Spoiler({ children }: { children: ReactNode }) {
  const [shown, setShown] = useState(false)
  if (shown) return <span>{children}</span>
  return (
    <span className="spoiler" role="button" aria-label="Показать скрытое" onClick={() => setShown(true)}>
      <span inert>{children}</span>
    </span>
  )
}

function LongQuote({ children }: { children: ReactNode }) {
  const [open, setOpen] = useState(false)
  return (
    <blockquote className={open ? undefined : 'folded'} onClick={() => setOpen(true)}>
      {children}
    </blockquote>
  )
}

/** Адреса в неразмеченном тексте. Знаки препинания в конце к ним не относятся. */
function withLinks(text: string): ReactNode[] {
  return text
    .split(/(https?:\/\/[^\s<>«»]*[^\s<>«».,:;!?)\]'"])/)
    .map((part, i) => (i % 2 ? <Link key={i} url={part}>{part}</Link> : part))
}

function wrap({ kind, url }: Entity, text: string, inside: ReactNode, key: number): ReactNode {
  switch (kind) {
    case 'bold':
      return <strong key={key}>{inside}</strong>
    case 'italic':
      return <em key={key}>{inside}</em>
    case 'underline':
      return <u key={key}>{inside}</u>
    case 'strike':
      return <s key={key}>{inside}</s>
    case 'code':
      return <code key={key}>{inside}</code>
    case 'pre':
      return <pre key={key}>{inside}</pre>
    case 'spoiler':
      return <Spoiler key={key}>{inside}</Spoiler>
    case 'quote':
      return <blockquote key={key}>{inside}</blockquote>
    case 'long_quote':
      return <LongQuote key={key}>{inside}</LongQuote>
    case 'link':
      return <Link key={key} url={url ?? ''}>{inside}</Link>
    case 'url':
      return <Link key={key} url={/^[a-z]+:/i.test(text) ? text : `https://${text}`}>{inside}</Link>
    case 'email':
      return <Link key={key} url={`mailto:${text}`}>{inside}</Link>
    case 'phone':
      return <Link key={key} url={`tel:${text.replace(/[^+\d]/g, '')}`}>{inside}</Link>
    case 'mention':
      return <Link key={key} url={`https://t.me/${text.slice(1)}`}>{inside}</Link>
  }
}

const blocks: Entity['kind'][] = ['pre', 'quote', 'long_quote']
const order = (a: Entity, b: Entity) => a.offset - b.offset || b.length - a.length

/** Разметка вкладывается друг в друга: жирное внутри цитаты, ссылка внутри жирного. */
function render(text: string, from: number, to: number, entities: Entity[]): ReactNode[] {
  const out: ReactNode[] = []
  const queue = [...entities]
  let at = from
  while (queue.length > 0) {
    const entity = queue.shift()!
    const end = Math.min(entity.offset + entity.length, to)
    if (entity.offset < at || end <= entity.offset) continue
    if (entity.offset > at) out.push(text.slice(at, entity.offset))

    const inside: Entity[] = []
    while (queue.length > 0 && queue[0]!.offset < end) {
      const next = queue.shift()!
      const nextEnd = next.offset + next.length
      inside.push({ ...next, length: Math.min(nextEnd, end) - next.offset })
      // Куски могут пересекаться: остаток разметим отдельно.
      if (nextEnd > end) queue.push({ ...next, offset: end, length: nextEnd - end })
    }
    queue.sort(order)
    const children = render(text, entity.offset, end, inside)
    out.push(wrap(entity, text.slice(entity.offset, end), children, entity.offset))
    at = end
    // Блок и так начинает новую строку, лишний перенос после него не нужен.
    if (blocks.includes(entity.kind) && text[at] === '\n') at += 1
  }
  if (at < to) out.push(text.slice(at, to))
  return out
}

export function RichText({ text, entities }: { text: string; entities?: Entity[] }) {
  return (
    <div className="text">
      {entities?.length
        ? render(text, 0, text.length, [...entities].sort(order))
        : withLinks(text)}
    </div>
  )
}
