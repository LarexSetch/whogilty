import { useState } from 'react'
import { api, type Run } from './api'
import { time, useAct, usePoll, useProject } from './hooks'

export function Runs({ runs, showTask }: { runs: Run[]; showTask?: boolean }) {
  const act = useAct()
  const project = useProject()
  const [open, setOpen] = useState<number>()
  if (runs.length === 0) return <p className="hint">No runs yet.</p>
  return (
    <ul className="runs">
      {runs.map((r) => (
        <li key={r.id}>
          <div className="row">
            <span className={`badge ${r.status}`}>{r.status}</span>
            {showTask ? (
              <a className="grow" href={`#/${project.id}/task/${r.task_id}`}>
                #{r.task_id} {r.task_title}
              </a>
            ) : (
              <span className="grow">Run {r.id}</span>
            )}
            <span className="hint">{time(r.started_at)}</span>
            {r.status === 'running' && (
              <button disabled={r.cancel_requested} onClick={() => act(() => api.cancelRun(r.id))}>
                {r.cancel_requested ? 'Stopping…' : 'Stop'}
              </button>
            )}
            <button aria-expanded={open === r.id} onClick={() => setOpen(open === r.id ? undefined : r.id)}>
              Log
            </button>
          </div>
          {r.error && <p className="error">{r.error}</p>}
          {open === r.id && <Log id={r.id} />}
        </li>
      ))}
    </ul>
  )
}

function Log({ id }: { id: number }) {
  const { data, error } = usePoll(`run-${id}`, () => api.run(id))
  return <pre className="log">{data ? data.log || 'No output yet.' : (error?.message ?? 'Loading…')}</pre>
}
