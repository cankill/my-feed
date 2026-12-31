import { type FormEvent, useCallback, useEffect, useRef, useState } from 'react'
import { Unauthorized } from './api'
import { backend } from './backend'
import { Feed } from './Feed'
import { Swiped } from './Swiped'
import { usePull } from './usePull'

const tabs = { feed: 'Лента', like: 'Любимое', read: 'Прочитано', trash: 'Мусорка' } as const
type Tab = keyof typeof tabs

function Locked({ onKey }: { onKey(): void }) {
  const [error, setError] = useState<string>()
  if (backend.loginLabel === null) {
    return <p className="empty">Нет доступа. Закройте ленту и откройте её заново.</p>
  }
  function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault()
    try {
      backend.saveLogin(String(new FormData(event.currentTarget).get('key')).trim())
      onKey()
    } catch (cause) {
      setError((cause as Error).message)
    }
  }
  return (
    <form className="empty" onSubmit={submit}>
      <label htmlFor="key">{backend.loginLabel}</label>
      <input id="key" name="key" type="password" autoComplete="current-password" required />
      {error && <p role="alert">{error}</p>}
      <button>Войти</button>
    </form>
  )
}

export function App() {
  const [locked, setLocked] = useState(false)
  const lock = useCallback(() => setLocked(true), [])
  return locked ? <Locked onKey={() => setLocked(false)} /> : <Screen onLocked={lock} />
}

function Screen({ onLocked }: { onLocked(): void }) {
  const [tab, setTab] = useState<Tab>('feed')
  const [error, setError] = useState<string>()
  const [unsent, setUnsent] = useState(0)
  const [remaining, setRemaining] = useState<number>()
  /** Панель спрятана, пока её не вытянут вниз. */
  const [pulled, setPulled] = useState(false)
  /** Лента кончилась: читать нечего, поэтому панель на виду. */
  const [ended, setEnded] = useState(false)
  const content = useRef<HTMLDivElement>(null)
  usePull(content, setPulled)

  useEffect(() => backend.onUnsent(setUnsent), [])

  const onError = useCallback(
    (cause: unknown) => {
      if (cause instanceof Unauthorized) onLocked()
      else setError(cause instanceof TypeError ? 'Нет связи' : (cause as Error).message)
    },
    [onLocked],
  )

  function open(name: Tab) {
    setTab(name)
    setEnded(false)
    setPulled(name !== 'feed')
  }

  return (
    <div ref={content} className="content">
      <header className={pulled || ended || error ? 'bar shown' : 'bar'}>
        <nav>
          {(Object.keys(tabs) as Tab[]).map((name) => (
            <button
              key={name}
              aria-current={tab === name ? 'page' : undefined}
              onClick={() => open(name)}
            >
              {tabs[name]}
            </button>
          ))}
        </nav>
        {tab === 'feed' && (
          <p className="count">
            {remaining !== undefined && `Не разобрано: ${remaining}`}
            {unsent > 0 && ` · ждут отправки: ${unsent}`}
          </p>
        )}
        {error && (
          <button className="error" role="alert" onClick={() => setError(undefined)}>
            {error}. Нажмите, чтобы скрыть
          </button>
        )}
      </header>
      {tab === 'feed' ? (
        <Feed
          remaining={remaining}
          setRemaining={setRemaining}
          onEnded={setEnded}
          onError={onError}
        />
      ) : (
        <Swiped key={tab} verdict={tab} onError={onError} />
      )}
    </div>
  )
}
