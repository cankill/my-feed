import { useCallback, useEffect, useRef, useState } from 'react'
import { type Post, type Reason, type Verdict, reasons } from './api'
import { backend } from './backend'
import { Card, type CardHandle } from './Card'

/** Уточнения к уже выброшенному посту. Остальные причины — отдельные кнопки. */
const later: Reason[] = ['off_topic', 'seen']

/** Когда карточек остаётся меньше, заранее просим следующую страницу. */
const LOW = 5

interface Last {
  post: Post
  verdict: Verdict
  reason?: Reason
}

export function Feed({ onError }: { onError(error: unknown): void }) {
  const [posts, setPosts] = useState<Post[]>([])
  const [remaining, setRemaining] = useState<number>()
  const [last, setLast] = useState<Last>()
  const [state, setState] = useState<'more' | 'ended' | 'failed'>('more')
  // Входит в key карточки: вернувшийся пост рисуем заново, а не там, куда он улетел.
  const [returns, setReturns] = useState(0)
  const cursor = useRef<number>(undefined)
  const loading = useRef(false)
  const card = useRef<CardHandle>(null)

  const load = useCallback(async () => {
    if (loading.current) return
    loading.current = true
    try {
      const page = await backend.loadFeed(cursor.current)
      cursor.current = page.posts.at(-1)?.id ?? cursor.current
      // Отменённый свайп возвращает пост на экран, и страница может принести его снова.
      setPosts((now) => [...now, ...page.posts.filter((p) => !now.some((n) => n.story === p.story))])
      setRemaining(page.remaining)
      setState(page.posts.length === 0 ? 'ended' : 'more')
    } catch (error) {
      setState('failed')
      onError(error)
    } finally {
      loading.current = false
    }
  }, [onError])

  useEffect(() => {
    if (posts.length < LOW && state === 'more') void load()
  }, [posts.length, state, load])

  const putBack = useCallback((post: Post) => {
    setPosts((now) => [post, ...now.filter((p) => p.id !== post.id)])
    setRemaining((n) => (n ?? 0) + 1)
    setReturns((n) => n + 1)
    setLast((now) => (now?.post.id === post.id ? undefined : now))
  }, [])

  const onSwipe = useCallback(
    (post: Post, verdict: Verdict, reason?: Reason) => {
      setPosts((now) => now.filter((p) => p.id !== post.id))
      setRemaining((n) => Math.max(0, (n ?? 1) - 1))
      setLast({ post, verdict, reason })
      backend.swipe(post.id, verdict, reason).catch((error) => {
        putBack(post)
        onError(error)
      })
    },
    [onError, putBack],
  )

  function undo() {
    if (!last) return
    putBack(last.post)
    backend.undoSwipe(last.post.id).catch(onError)
  }

  function explain(reason: Reason) {
    if (!last) return
    setLast({ ...last, reason })
    backend.swipe(last.post.id, 'trash', reason).catch(onError)
  }

  function refresh() {
    if (state === 'ended') cursor.current = undefined
    setState('more')
  }

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.key === 'ArrowLeft') card.current?.fly('trash')
      if (event.key === 'ArrowRight') card.current?.fly('like')
      if (event.key === 'ArrowUp') card.current?.fly('read')
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [])

  const [top, next] = posts

  return (
    <main className="feed">
      <p className="count">{remaining !== undefined && `Не разобрано: ${remaining}`}</p>
      <div className="stack">
        {next && (
          <div className="card under" key={`under-${next.id}`} aria-hidden inert>
            <article className="card-body">
              <strong>{next.channel}</strong>
            </article>
          </div>
        )}
        {top && <Card key={`${top.id}-${returns}`} ref={card} post={top} onSwipe={onSwipe} />}
        {!top && state !== 'more' && (
          <div className="empty">
            <p>{state === 'failed' ? 'Лента не загрузилась' : remaining ? 'Есть ещё посты' : 'Всё разобрано'}</p>
            <button onClick={refresh}>
              {state === 'ended' ? 'Проверить новое' : 'Повторить'}
            </button>
          </div>
        )}
      </div>
      <div className="reasons">
        {last?.verdict === 'trash' && (!last.reason || later.includes(last.reason)) && (
          <>
            <span>Прошлый пост:</span>
            {later.map((reason) => (
              <button
                key={reason}
                aria-pressed={last.reason === reason}
                onClick={() => explain(reason)}
              >
                {reasons[reason]}
              </button>
            ))}
          </>
        )}
      </div>
      <div className="actions">
        <button disabled={!top} onClick={() => card.current?.fly('trash', 'ad')}>
          Реклама
        </button>
        <button
          disabled={!top}
          title="Больше не показывать посты на эту тему"
          onClick={() => card.current?.fly('trash', 'exclude')}
        >
          Исключить
        </button>
        <button disabled={!last} onClick={undo}>
          Отменить
        </button>
      </div>
      <div className="actions">
        <button className="trash" disabled={!top} onClick={() => card.current?.fly('trash')}>
          В мусорку
        </button>
        <button
          disabled={!top}
          title="Убрать из ленты, на обучение не влияет"
          onClick={() => card.current?.fly('read')}
        >
          Прочитано
        </button>
        <button className="like" disabled={!top} onClick={() => card.current?.fly('like')}>
          В любимое
        </button>
      </div>
    </main>
  )
}
