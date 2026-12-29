import { useEffect, useRef, useState } from 'react'
import type { Picture } from './api'
import { backend } from './backend'
import { openLink } from './telegram'

/** Загружает картинку, когда до неё осталось пара экранов. */
function usePicture(id: number) {
  const place = useRef<HTMLButtonElement>(null)
  const [url, setUrl] = useState<string>()
  useEffect(() => {
    let gone = false
    const observer = new IntersectionObserver(
      ([entry]) => {
        if (!entry?.isIntersecting) return
        observer.disconnect()
        backend.picture(id).then(
          (found) => !gone && setUrl(found),
          // Без картинки пост всё равно можно прочитать.
          (error) => console.warn('картинка не загрузилась', error),
        )
      },
      { root: place.current!.closest('.list'), rootMargin: '200%' },
    )
    observer.observe(place.current!)
    return () => {
      gone = true
      observer.disconnect()
    }
  }, [id])
  return { place, url }
}

interface TileProps {
  picture: Picture
  only: boolean
  onOpen(picture: Picture, url: string | undefined): void
}

function Tile({ picture, only, onOpen }: TileProps) {
  const { place, url } = usePicture(picture.id)
  const { width, height, video } = picture
  // Место занято заранее, чтобы лента не прыгала, когда картинка загрузится.
  const ratio = only ? Math.max(width / height, 0.75) : 1
  return (
    <button
      ref={place}
      className={video ? 'tile video' : 'tile'}
      style={{ aspectRatio: ratio }}
      aria-label={video ? 'Открыть видео в Telegram' : 'Открыть фото'}
      onClick={() => onOpen(picture, url)}
    >
      {url && <img src={url} alt="" draggable={false} />}
    </button>
  )
}

export function Pictures({ pictures, url }: { pictures: Picture[]; url: string }) {
  const [large, setLarge] = useState<string>()
  const only = pictures.length === 1
  return (
    <div className={only ? 'pictures' : 'pictures many'}>
      {pictures.map((picture) => (
        <Tile
          key={picture.id}
          picture={picture}
          only={only}
          onOpen={(picture, src) => (picture.video || !src ? openLink(url) : setLarge(src))}
        />
      ))}
      {large && (
        <dialog
          ref={(dialog) => {
            if (dialog && !dialog.open) dialog.showModal()
          }}
          className="large"
          // Иначе касание заберёт свайп поста, внутри которого стоит это окно.
          onPointerDown={(event) => event.stopPropagation()}
          onClick={() => setLarge(undefined)}
          onClose={() => setLarge(undefined)}
        >
          <img src={large} alt="" />
        </dialog>
      )}
    </div>
  )
}
