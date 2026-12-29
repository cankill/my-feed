import { animated, to, useSpring } from '@react-spring/web'
import { useDrag } from '@use-gesture/react'
import { type Ref, useEffect, useImperativeHandle, useRef } from 'react'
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
function passed(offset: number, speed: number, direction: number, size: number): boolean {
  const far = Math.abs(offset) > size * 0.3
  const flung = Math.abs(offset) > 40 && speed > 0.5 && Math.sign(offset) === direction
  return far || flung
}

const targets: Record<Verdict, () => { x: number; y: number }> = {
  like: () => ({ x: window.innerWidth * 1.2, y: 0 }),
  trash: () => ({ x: window.innerWidth * -1.2, y: 0 }),
  read: () => ({ x: 0, y: window.innerHeight * -1.1 }),
}

export function Card({ post, onSwipe, ref }: Props) {
  const element = useRef<HTMLDivElement>(null)
  const body = useRef<HTMLElement>(null)
  const gone = useRef(false)
  /** Палец поставили, когда текст уже дочитан: движение вверх — свайп, а не прокрутка. */
  const atEnd = useRef(false)
  const [{ x, y }, spring] = useSpring(() => ({
    x: 0,
    y: 0,
    config: { tension: 320, friction: 30 },
  }))

  // Вертикальные движения браузер забирает себе под прокрутку. Отдаём ему все, кроме
  // движения вверх в конце текста. React вешает touchmove пассивным, поэтому вручную.
  useEffect(() => {
    const card = element.current!
    let startY = 0
    const onDown = () => {
      const { scrollTop, clientHeight, scrollHeight } = body.current!
      atEnd.current = scrollTop + clientHeight >= scrollHeight - 2
    }
    const onStart = (event: TouchEvent) => {
      startY = event.touches[0]!.clientY
    }
    const onMove = (event: TouchEvent) => {
      const up = event.touches[0]!.clientY < startY
      if (atEnd.current && up && event.cancelable) event.preventDefault()
    }
    card.addEventListener('pointerdown', onDown)
    card.addEventListener('touchstart', onStart, { passive: true })
    card.addEventListener('touchmove', onMove, { passive: false })
    return () => {
      card.removeEventListener('pointerdown', onDown)
      card.removeEventListener('touchstart', onStart)
      card.removeEventListener('touchmove', onMove)
    }
  }, [])

  function fly(verdict: Verdict, reason?: Reason) {
    if (gone.current) return
    gone.current = true
    tick()
    spring.start({
      ...targets[verdict](),
      config: { duration: 180 },
      onRest: () => onSwipe(post, verdict, reason),
    })
  }

  useImperativeHandle(ref, () => ({ fly }))

  const bind = useDrag(
    ({ active, event, movement: [dx, dy], velocity: [vx, vy], direction: [sx, sy] }) => {
      if (gone.current) return
      const up = atEnd.current ? Math.min(0, dy) : 0
      if (active) {
        spring.start({ x: dx, y: up, immediate: true })
        return
      }
      const { offsetWidth, offsetHeight } = element.current!
      // Жест прервал сам браузер, например начал прокрутку: это не решение.
      if (event.type !== 'pointercancel') {
        if (dx && passed(dx, vx, sx, offsetWidth)) return fly(dx > 0 ? 'like' : 'trash')
        if (up && passed(up, vy, sy, offsetHeight)) return fly('read')
      }
      spring.start({ x: 0, y: 0, immediate: false })
    },
    { axis: 'lock', filterTaps: true },
  )

  return (
    <animated.div
      {...bind()}
      ref={element}
      className="card"
      style={{ x, y, rotate: to(x, (v) => `${v / 40}deg`) }}
    >
      <animated.span className="stamp like" style={{ opacity: to(x, (v) => v / 100) }}>
        В любимое
      </animated.span>
      <animated.span className="stamp trash" style={{ opacity: to(x, (v) => -v / 100) }}>
        В мусорку
      </animated.span>
      <animated.span className="stamp read" style={{ opacity: to(y, (v) => -v / 100) }}>
        Прочитано
      </animated.span>
      <article ref={body} className="card-body">
        <PostView post={post} />
      </article>
    </animated.div>
  )
}
