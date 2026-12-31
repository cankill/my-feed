import { type Dispatch, type SetStateAction, useCallback, useEffect, useRef, useState } from 'react'
import { flushSync } from 'react-dom'
import type { Post, Reason, Verdict } from './api'
import { backend } from './backend'
import { type Decision, Item } from './Item'

/** Следующую страницу просим заранее, за столько пикселей до конца. */
const AHEAD = 3000

type Decisions = ReadonlyMap<number, Decision>
/** Каналы, у которых здесь переключили саммари: включено или выключено. */
type Modes = ReadonlyMap<number, boolean>

/** Пост ждёт выжимки: из ленты он пропал, но место в списке за ним остаётся. */
const waits = (post: Post, decisions: Decisions, modes: Modes) =>
  !post.summary && !!modes.get(post.channel_id) && !decisions.has(post.id)

interface Props {
  /** Сколько новостей ещё не разобрано. */
  remaining: number | undefined
  setRemaining: Dispatch<SetStateAction<number | undefined>>
  /** Долистали ли до конца ленты. */
  onEnded(ended: boolean): void
  onError(error: unknown): void
}

export function Feed({ remaining, setRemaining, onEnded, onError }: Props) {
  const [posts, setPosts] = useState<Post[]>([])
  const [state, setState] = useState<'more' | 'ended' | 'failed'>('more')
  const [decisions, setDecisions] = useState<Decisions>(new Map())
  const [modes, setModes] = useState<Modes>(new Map())
  /** Пост, у которого открыты кнопки. */
  const [opened, setOpened] = useState<number>()
  const list = useRef<HTMLElement>(null)
  const cursor = useRef<number>(undefined)
  const loading = useRef(false)
  /** Сколько постов уже ушло за верхний край. */
  const passed = useRef(0)
  // Те же значения для обработчиков, которым нельзя пересоздаваться.
  const now = useRef({ posts, decisions, modes })
  now.current.posts = posts

  const change = useCallback((id: number, decision: Decision | undefined) => {
    const next = new Map(now.current.decisions)
    if (decision) next.set(id, decision)
    else next.delete(id)
    now.current.decisions = next
    setDecisions(next)
  }, [])

  const decide = useCallback(
    (post: Post, verdict: Verdict, reason?: Reason) => {
      const before = now.current.decisions.get(post.id)
      change(post.id, { verdict, reason })
      if (!before) setRemaining((n) => Math.max(0, (n ?? 1) - 1))
      backend.swipe(post.id, verdict, reason).catch((error) => {
        change(post.id, before)
        if (!before) setRemaining((n) => (n ?? 0) + 1)
        onError(error)
      })
    },
    [change, setRemaining, onError],
  )

  /** Меняет режим канала на экране и пересчитывает, сколько новостей осталось. */
  const switchMode = useCallback(
    (post: Post, on: boolean, decision: Decision | undefined) => {
      const count = () => {
        const { posts, decisions, modes } = now.current
        return posts.filter((p) => !decisions.has(p.id) && !waits(p, decisions, modes)).length
      }
      const before = count()
      now.current.modes = new Map(now.current.modes).set(post.channel_id, on)
      setModes(now.current.modes)
      if (!post.summary) change(post.id, decision)
      const gone = before - count()
      setRemaining((n) => Math.max(0, (n ?? 0) - gone))
    },
    [change, setRemaining],
  )

  const setSummaryOnly = useCallback(
    (post: Post, on: boolean) => {
      const before = now.current.decisions.get(post.id)
      const restored = before?.verdict === 'summary' ? before.before : before
      switchMode(post, on, on ? { verdict: 'summary', before } : restored)
      backend.setSummaryOnly(post.id, on).catch((error) => {
        switchMode(post, !on, before)
        onError(error)
      })
    },
    [switchMode, onError],
  )

  /** Показывает кнопки поста, а у прежнего прячет. */
  const toggle = useCallback((post: Post, card: HTMLElement) => {
    const before = card.getBoundingClientRect().top
    flushSync(() => setOpened((id) => (id === post.id ? undefined : post.id)))
    // Пост выше стал короче: без поправки текст под пальцем подпрыгнул бы.
    list.current!.scrollTop += card.getBoundingClientRect().top - before
  }, [])

  const undo = useCallback(
    (post: Post) => {
      if (now.current.decisions.get(post.id)?.verdict === 'summary') {
        setSummaryOnly(post, false)
        return
      }
      change(post.id, undefined)
      setRemaining((n) => (n ?? 0) + 1)
      backend.undoSwipe(post.id).catch(onError)
    },
    [change, setSummaryOnly, setRemaining, onError],
  )

  const load = useCallback(async () => {
    if (loading.current) return
    loading.current = true
    try {
      const page = await backend.loadFeed(cursor.current)
      cursor.current = page.posts.at(-1)?.id ?? cursor.current
      // После «Проверить новое» страница может принести то, что уже есть на экране.
      setPosts((old) => [...old, ...page.posts.filter((p) => !old.some((o) => o.story === p.story))])
      setRemaining(page.remaining)
      setState(page.posts.length === 0 ? 'ended' : 'more')
    } catch (error) {
      setState('failed')
      onError(error)
    } finally {
      loading.current = false
    }
  }, [setRemaining, onError])

  /** Отмечает прочитанным всё, что пролистали, и догружает ленту. */
  const check = useCallback(() => {
    const view = list.current
    if (!view) return
    const top = view.getBoundingClientRect().top
    for (;;) {
      const post = now.current.posts[passed.current]
      const item = view.children[passed.current]
      if (!post || !item) break
      const { decisions, modes } = now.current
      if (!waits(post, decisions, modes)) {
        if (item.getBoundingClientRect().bottom > top) break
        if (!decisions.has(post.id)) decide(post, 'read')
      }
      passed.current += 1
    }
    const left = view.scrollHeight - view.scrollTop - view.clientHeight
    if (state === 'more' && left < AHEAD) void load()
    // Последний блок высотой в экран: он виден хотя бы наполовину.
    onEnded(state !== 'more' && left < view.clientHeight / 2)
  }, [state, load, decide, onEnded])

  useEffect(check, [check, posts, modes])

  function refresh() {
    if (state === 'ended') cursor.current = undefined
    setState('more')
  }

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      const verdict = ({ ArrowLeft: 'trash', ArrowRight: 'like' } as const)[event.key]
      if (!verdict || !list.current) return
      const middle = list.current.getBoundingClientRect().top + 80
      const index = [...list.current.children].findIndex(
        (item) => item.getBoundingClientRect().bottom > middle,
      )
      const post = now.current.posts[index]
      if (post) decide(post, verdict)
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [decide])

  return (
    // Прямые дети списка идут в том же порядке, что и посты: на это опирается check.
      <main className="list feed" ref={list} onScroll={check} tabIndex={-1}>
        {posts.map((post) =>
          waits(post, decisions, modes) ? (
            <div key={post.id} hidden />
          ) : (
            <Item
              key={post.id}
              post={post}
              decision={decisions.get(post.id)}
              summaryOnly={modes.get(post.channel_id) ?? post.summary_only}
              opened={opened === post.id}
              onToggle={toggle}
              onDecide={decide}
              onSummaryOnly={setSummaryOnly}
              onUndo={undo}
            />
          ),
        )}
        {/* Высотой в экран, чтобы и последний пост можно было пролистать. */}
        <div className="empty end">
          {state !== 'more' && (
            <>
              <p>
                {state === 'failed'
                  ? 'Лента не загрузилась'
                  : remaining
                    ? 'Дальше пока пусто'
                    : 'Всё разобрано'}
              </p>
              <button onClick={refresh}>
                {state === 'ended' ? 'Проверить новое' : 'Повторить'}
              </button>
            </>
          )}
        </div>
      </main>
  )
}
