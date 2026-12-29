import { animated, to, useSpring } from '@react-spring/web'
import { useDrag } from '@use-gesture/react'
import { memo, useLayoutEffect, useRef } from 'react'
import { type Post, type Reason, type Verdict, reasons } from './api'
import { PostView } from './PostView'
import { tick } from './telegram'

export interface Decision {
  verdict: Verdict
  reason?: Reason
}

interface Props {
  post: Post
  decision?: Decision
  onDecide(post: Post, verdict: Verdict, reason?: Reason): void
  onUndo(post: Post): void
}

/** Уточнения к уже выброшенному посту. Остальные причины — отдельные кнопки. */
const later: Reason[] = ['off_topic', 'seen']

/** Свайп засчитан, если пост увели далеко или резко бросили в ту же сторону. */
function passed(offset: number, speed: number, direction: number, width: number): boolean {
  const far = Math.abs(offset) > width * 0.3
  const flung = Math.abs(offset) > 40 && speed > 0.5 && Math.sign(offset) === direction
  return far || flung
}

function Card({ post, decision, onDecide }: Omit<Props, 'onUndo'>) {
  const element = useRef<HTMLElement>(null)
  const gone = useRef(false)
  const [{ x }, spring] = useSpring(() => ({ x: 0, config: { tension: 320, friction: 30 } }))

  function fly(verdict: 'like' | 'trash', reason?: Reason) {
    if (gone.current) return
    gone.current = true
    tick()
    spring.start({
      x: (verdict === 'like' ? 1 : -1) * window.innerWidth * 1.2,
      config: { duration: 180 },
      onRest: () => onDecide(post, verdict, reason),
    })
  }

  const bind = useDrag(
    ({ active, event, movement: [offset], velocity: [speed], direction: [direction] }) => {
      if (gone.current) return
      if (active) {
        spring.start({ x: offset, immediate: true })
        return
      }
      // Жест прервал сам браузер, например начал прокрутку: это не решение.
      const done =
        event.type !== 'pointercancel' &&
        passed(offset, speed, direction, element.current!.offsetWidth)
      if (done) fly(offset > 0 ? 'like' : 'trash')
      else spring.start({ x: 0, immediate: false })
    },
    { axis: 'x', filterTaps: true },
  )

  return (
    <animated.article
      {...bind()}
      ref={element}
      className={decision ? 'item card seen' : 'item card'}
      style={{ x }}
    >
      <div className="stamps" aria-hidden>
        <animated.span className="stamp like" style={{ opacity: to(x, (v) => v / 100) }}>
          В любимое
        </animated.span>
        <animated.span className="stamp trash" style={{ opacity: to(x, (v) => -v / 100) }}>
          В мусорку
        </animated.span>
      </div>
      <PostView post={post} />
      <div className="actions">
        <button className="trash" onClick={() => fly('trash')}>
          В мусорку
        </button>
        <button onClick={() => fly('trash', 'ad')}>Реклама</button>
        <button
          title="Больше не показывать посты на эту тему"
          onClick={() => fly('trash', 'exclude')}
        >
          Исключить
        </button>
        <button className="like" onClick={() => fly('like')}>
          Любимое
        </button>
      </div>
    </animated.article>
  )
}

/** Полоска на месте поста, который смахнули. */
function Strip({ post, decision, onDecide, onUndo }: Props & { decision: Decision }) {
  const element = useRef<HTMLElement>(null)
  // Длинный пост сжался в полоску: без этого лента перескочила бы на несколько постов вперёд.
  useLayoutEffect(() => element.current?.scrollIntoView({ block: 'nearest' }), [])

  const { verdict, reason } = decision
  const name = verdict === 'like' ? 'В любимом' : reason ? reasons[reason] : 'В мусорке'
  const explain = verdict === 'trash' && (!reason || later.includes(reason))
  return (
    <section ref={element} className="strip">
      <span>
        <strong className={verdict}>{name}</strong> · {post.channel}
      </span>
      <button onClick={() => onUndo(post)}>Вернуть</button>
      {explain &&
        later.map((reason) => (
          <button
            key={reason}
            aria-pressed={decision.reason === reason}
            onClick={() => onDecide(post, 'trash', reason)}
          >
            {reasons[reason]}
          </button>
        ))}
    </section>
  )
}

export const Item = memo(function Item({ decision, ...props }: Props) {
  return decision && decision.verdict !== 'read' ? (
    <Strip decision={decision} {...props} />
  ) : (
    <Card decision={decision} {...props} />
  )
})
