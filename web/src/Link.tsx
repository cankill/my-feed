import type { MouseEvent, ReactNode } from 'react'
import { openLink } from './telegram'

function follow(event: MouseEvent<HTMLAnchorElement>) {
  event.preventDefault()
  openLink(event.currentTarget.href)
}

/** Ссылка из поста. Чужую схему, например `javascript:`, показываем простым текстом. */
export function Link({ url, children }: { url: string; children: ReactNode }) {
  if (!/^(https?:|tg:|mailto:|tel:)/i.test(url)) return <span>{children}</span>
  return (
    <a href={url} onClick={follow} draggable={false}>
      {children}
    </a>
  )
}
