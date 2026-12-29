import { type FormEvent, useCallback, useEffect, useState } from 'react'
import { Unauthorized } from './api'
import { backend } from './backend'
import { Feed } from './Feed'
import { Swiped } from './Swiped'

const tabs = { feed: 'Лента', like: 'Любимое', trash: 'Мусорка' } as const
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
  const [tab, setTab] = useState<Tab>('feed')
  const [locked, setLocked] = useState(false)
  const [error, setError] = useState<string>()
  const [unsent, setUnsent] = useState(0)

  useEffect(() => backend.onUnsent(setUnsent), [])

  const onError = useCallback((cause: unknown) => {
    if (cause instanceof Unauthorized) setLocked(true)
    else setError(cause instanceof TypeError ? 'Нет связи' : (cause as Error).message)
  }, [])

  if (locked) return <Locked onKey={() => setLocked(false)} />

  return (
    <>
      <nav>
        {(Object.keys(tabs) as Tab[]).map((name) => (
          <button
            key={name}
            aria-current={tab === name ? 'page' : undefined}
            onClick={() => setTab(name)}
          >
            {tabs[name]}
          </button>
        ))}
      </nav>
      {error && (
        <button className="error" role="alert" onClick={() => setError(undefined)}>
          {error}. Нажмите, чтобы скрыть
        </button>
      )}
      {unsent > 0 && <p className="count">Ждут отправки: {unsent}</p>}
      {tab === 'feed' ? (
        <Feed onError={onError} />
      ) : (
        <Swiped key={tab} verdict={tab} onError={onError} />
      )}
    </>
  )
}
