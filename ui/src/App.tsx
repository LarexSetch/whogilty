import { useCallback, useState } from 'react'
import { api, ApiError, setAdminToken } from './api'
import { Board } from './Board'
import { ActContext, useHash, usePoll, type Act } from './hooks'
import { Runners } from './Runners'
import { TaskPanel } from './TaskPanel'

export function App() {
  const [page, id] = useHash()
  const tasks = usePoll('tasks', api.tasks)
  const runners = usePoll('runners', api.runners)
  const [failure, setFailure] = useState<string>()
  // Tells the open panel to load its own data again.
  const [version, setVersion] = useState(0)

  const { reload: reloadTasks } = tasks
  const { reload: reloadRunners } = runners
  const act = useCallback<Act>(
    async (change) => {
      let ok = true
      try {
        await change()
        setFailure(undefined)
      } catch (e) {
        ok = false
        setFailure((e as Error).message)
      }
      setVersion((v) => v + 1)
      await Promise.all([reloadTasks(), reloadRunners()])
      return ok
    },
    [reloadTasks, reloadRunners],
  )

  const error = tasks.error ?? runners.error
  if (error instanceof ApiError && error.status === 401) {
    return <Login onDone={() => void Promise.all([reloadTasks(), reloadRunners()])} />
  }
  const onRunners = page === 'runners'
  return (
    <ActContext value={act}>
      <header className="top">
        <strong>Whogilty</strong>
        <nav>
          <a href="#/" aria-current={onRunners ? undefined : 'page'}>
            Board
          </a>
          <a href="#/runners" aria-current={onRunners ? 'page' : undefined}>
            Runners
          </a>
        </nav>
      </header>
      {(failure ?? error) && (
        <div className="failure" role="alert">
          <span>{failure ?? `Cannot load the data: ${error?.message}`}</span>
          {failure && <button onClick={() => setFailure(undefined)}>Dismiss</button>}
        </div>
      )}
      {!tasks.data || !runners.data ? (
        <p className="empty">{error ? '' : 'Loading…'}</p>
      ) : onRunners ? (
        <Runners runners={runners.data} tasks={tasks.data} selected={id} />
      ) : (
        <main className="board-page">
          <Board tasks={tasks.data} runners={runners.data} selected={page === 'task' ? Number(id) : undefined} />
          {page === 'task' && (
            <TaskPanel key={id} id={Number(id)} tasks={tasks.data} runners={runners.data} version={version} />
          )}
        </main>
      )}
    </ActContext>
  )
}

function Login({ onDone }: { onDone: () => void }) {
  const [token, setToken] = useState('')
  return (
    <form
      className="login"
      onSubmit={(e) => {
        e.preventDefault()
        setAdminToken(token.trim())
        onDone()
      }}
    >
      <h1>Whogilty</h1>
      <label>
        Admin token
        <input type="password" autoFocus required value={token} onChange={(e) => setToken(e.target.value)} />
      </label>
      <p className="hint">The value of ADMIN_TOKEN the backend was started with.</p>
      <button className="primary">Open the board</button>
    </form>
  )
}
