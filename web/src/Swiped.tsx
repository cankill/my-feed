import { useCallback, useEffect, useState } from 'react'
import { type Post, type Verdict, reasons } from './api'
import { backend } from './backend'
import { PostView } from './PostView'

const PAGE = 20

interface Props {
  verdict: Verdict
  onError(error: unknown): void
}

export function Swiped({ verdict, onError }: Props) {
  const [posts, setPosts] = useState<Post[]>()
  const [more, setMore] = useState(false)

  const load = useCallback(
    async (after?: number) => {
      try {
        const page = await backend.loadSwiped(verdict, after)
        setPosts((now) => (after === undefined ? page : [...(now ?? []), ...page]))
        setMore(page.length === PAGE)
      } catch (error) {
        onError(error)
      }
    },
    [verdict, onError],
  )

  useEffect(() => void load(), [load])

  function giveBack(post: Post) {
    backend.undoSwipe(post.id).then(
      () => setPosts((now) => now?.filter((p) => p.id !== post.id)),
      onError,
    )
  }

  return (
    <main className="list">
      {posts?.length === 0 && <p className="empty">Здесь пока пусто</p>}
      {posts?.map((post) => (
        <article key={post.id} className="item">
          {post.reason && !(post.reason === 'ad' && post.ad_signs.length > 0) && <p className="media">{reasons[post.reason]}</p>}
          <PostView post={post} />
          <button onClick={() => giveBack(post)}>Вернуть в ленту</button>
        </article>
      ))}
      {more && <button onClick={() => load(posts?.at(-1)?.id)}>Показать ещё</button>}
    </main>
  )
}
