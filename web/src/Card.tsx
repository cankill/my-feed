import { animated, to, useSpring } from '@react-spring/web'
import { useDrag } from '@use-gesture/react'
import { type Ref, useImperativeHandle, useRef } from 'react'
import type { Post, Reason, Verdict } from './api'
import { PostView } from './PostView'
import { tick } from './telegram'

export interface CardHandle {
  fly(verdict: Verdict, reason?: Reason): void
}

interface Props {
  post: Post
  onSwipe(post: Post, verdict: Verdict, reason?: Reason): void
  ref?: Ref<CardHandle>
}

/** Засчитываем свайп, если карточку увели далеко или резко бросили в ту же сторону. */
function decide(offset: number, speed: number, direction: number, width: number): Verdict | null {
  const far = Math.abs(offset) > width * 0.3
  const flung = Math.abs(offset) > 40 && speed > 0.5 && Math.sign(offset) === direction
  if (!far && !flung) return null
  return offset > 0 ? 'like' : 'trash'
}

export function Card({ post, onSwipe, ref }: Props) {
  const element = useRef<HTMLDivElement>(null)
  const gone = useRef(false)
  const [{ x }, spring] = useSpring(() => ({ x: 0, config: { tension: 320, friction: 30 } }))

  function fly(verdict: Verdict, reason?: Reason) {
    if (gone.current) return
    gone.current = true
    tick()
    spring.start({
      x: (verdict === 'like' ? 1 : -1) * window.innerWidth * 1.2,
      config: { duration: 180 },
      onRest: () => onSwipe(post, verdict, reason),
    })
  }

  useImperativeHandle(ref, () => ({ fly }))

  const bind = useDrag(
    ({ active, movement: [offset], velocity: [speed], direction: [direction] }) => {
      if (gone.current) return
      if (active) {
        spring.start({ x: offset, immediate: true })
        return
      }
      const verdict = decide(offset, speed, direction, element.current?.offsetWidth ?? 1)
      if (verdict) fly(verdict)
      else spring.start({ x: 0, immediate: false })
    },
    { axis: 'x', filterTaps: true },
  )

  return (
    <animated.div
      {...bind()}
      ref={element}
      className="card"
      style={{ x, rotate: to(x, (v) => `${v / 40}deg`) }}
    >
      <animated.span className="stamp like" style={{ opacity: to(x, (v) => v / 100) }}>
        В любимое
      </animated.span>
      <animated.span className="stamp trash" style={{ opacity: to(x, (v) => -v / 100) }}>
        В мусорку
      </animated.span>
      <article className="card-body">
        <PostView post={post} />
      </article>
    </animated.div>
  )
}
