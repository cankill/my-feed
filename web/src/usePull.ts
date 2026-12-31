import { type RefObject, useEffect } from 'react'

/** Сколько пикселей надо протянуть, чтобы жест не был случайным. */
const SHOW = 40
const HIDE = 12

/**
 * Следит, куда листают: вниз пальцем (к началу) — `onPull(true)`, вверх — `onPull(false)`.
 * Смотрим на палец, а не на прокрутку: в самом начале списка прокручивать уже нечего.
 */
export function usePull(area: RefObject<HTMLElement | null>, onPull: (down: boolean) => void) {
  useEffect(() => {
    const element = area.current
    if (!element) return
    let start = { x: 0, y: 0 }
    /** Место, где палец последний раз повернул в другую сторону. */
    let turn = 0
    let last = 0
    let wheel = 0

    function report(moved: number) {
      if (moved > SHOW) onPull(true)
      else if (moved < -HIDE) onPull(false)
    }
    function onStart(event: TouchEvent) {
      const { clientX: x, clientY: y } = event.touches[0]!
      start = { x, y }
      turn = last = y
    }
    function onMove(event: TouchEvent) {
      const { clientX: x, clientY: y } = event.touches[0]!
      // Свайп поста вбок и щипок двумя пальцами панели не касаются.
      if (event.touches.length > 1 || Math.abs(x - start.x) > Math.abs(y - start.y)) return
      if ((y - last) * (last - turn) < 0) turn = last
      last = y
      report(y - turn)
    }
    function onWheel(event: WheelEvent) {
      if (Math.abs(event.deltaX) > Math.abs(event.deltaY)) return
      if (event.deltaY * wheel > 0) wheel = 0
      wheel -= event.deltaY
      report(wheel)
    }
    const passive = { passive: true }
    element.addEventListener('touchstart', onStart, passive)
    element.addEventListener('touchmove', onMove, passive)
    element.addEventListener('wheel', onWheel, passive)
    return () => {
      element.removeEventListener('touchstart', onStart)
      element.removeEventListener('touchmove', onMove)
      element.removeEventListener('wheel', onWheel)
    }
  }, [area, onPull])
}
