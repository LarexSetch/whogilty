import { useState } from 'react'
import { api, STATUSES, type Runner, type Status, type TaskSummary } from './api'
import { useAct } from './hooks'

interface Props {
  tasks: TaskSummary[]
  runners: Runner[]
  selected?: number
}

export function Board({ tasks, runners, selected }: Props) {
  const act = useAct()
  const [over, setOver] = useState<Status>()
  return (
    <div className="board">
      {STATUSES.map((status) => {
        const column = tasks.filter((t) => t.status === status)
        return (
          <section
            key={status}
            className={`column ${over === status ? 'over' : ''}`}
            aria-label={status}
            onDragOver={(e) => {
              if (!e.dataTransfer.types.includes('text/task')) return
              e.preventDefault()
              setOver(status)
            }}
            onDragLeave={(e) => {
              if (!e.currentTarget.contains(e.relatedTarget as Node | null)) setOver(undefined)
            }}
            onDrop={(e) => {
              e.preventDefault()
              setOver(undefined)
              const id = Number(e.dataTransfer.getData('text/task'))
              if (id && !column.some((t) => t.id === id)) void act(() => api.updateTask(id, { status }))
            }}
          >
            <h2>
              <i className={`dot ${status}`} />
              {status}
              <span className="count">{column.length}</span>
            </h2>
            {status === 'created' && <NewTask />}
            {column.map((t) => (
              <Card key={t.id} task={t} runner={runners.find((r) => r.id === t.runner_id)} selected={t.id === selected} />
            ))}
          </section>
        )
      })}
    </div>
  )
}

function NewTask() {
  const act = useAct()
  const [title, setTitle] = useState('')
  return (
    <form
      onSubmit={async (e) => {
        e.preventDefault()
        if (!title.trim()) return
        const ok = await act(async () => {
          location.hash = `#/task/${(await api.createTask(title)).id}`
        })
        if (ok) setTitle('')
      }}
    >
      <input placeholder="New task, then Enter" aria-label="New task" value={title} onChange={(e) => setTitle(e.target.value)} />
    </form>
  )
}

function Card({ task, runner, selected }: { task: TaskSummary; runner?: Runner; selected: boolean }) {
  return (
    <a
      className={`card ${selected ? 'selected' : ''}`}
      href={`#/task/${task.id}`}
      draggable
      onDragStart={(e) => {
        e.dataTransfer.setData('text/task', String(task.id))
        e.dataTransfer.effectAllowed = 'move'
      }}
    >
      <span className="card-title">{task.title}</span>
      <span className="meta">
        <span className="id">#{task.id}</span>
        {task.todo_total > 0 && (
          <span>
            {task.todo_done}/{task.todo_total} todo
          </span>
        )}
        {runner && (
          <span>
            <i className={`dot ${runner.online ? 'online' : 'offline'}`} title={runner.online ? 'online' : 'offline'} />
            {runner.name}
          </span>
        )}
        {task.running && <span className="badge running">running</span>}
        {!task.running && task.status !== 'done' && task.last_run === 'failed' && (
          <span className="badge failed">run failed</span>
        )}
        {task.status !== 'done' && task.blocked_by.length > 0 && (
          <span className="badge blocked">waits for {task.blocked_by.map((id) => `#${id}`).join(', ')}</span>
        )}
      </span>
    </a>
  )
}
