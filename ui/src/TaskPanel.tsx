import { useEffect, useState } from 'react'
import { api, STATUSES, type Link, type LinkKind, type Runner, type Status, type Task, type TaskSummary, type Todo } from './api'
import { time, useAct, usePoll } from './hooks'
import { Runs } from './Runs'

interface Props {
  id: number
  tasks: TaskSummary[]
  runners: Runner[]
  /** Changes after every edit. */
  version: number
}

export function TaskPanel({ id, tasks, runners, version }: Props) {
  const { data: task, error, reload } = usePoll(`task-${id}`, () => api.task(id))
  const act = useAct()
  useEffect(() => {
    if (version) void reload()
  }, [version, reload])

  return (
    <aside className="panel" aria-label={`Task ${id}`}>
      <div className="row">
        <span className="id grow">#{id}</span>
        {task && (
          <button
            className="danger"
            onClick={() => {
              if (!confirm(`Delete task #${id} with its comments and runs?`)) return
              void act(async () => {
                await api.deleteTask(id)
                location.hash = '#/'
              })
            }}
          >
            Delete
          </button>
        )}
        <a className="button" href="#/">
          Close
        </a>
      </div>
      {!task ? (
        <p className="hint">{error?.message ?? 'Loading…'}</p>
      ) : (
        <>
          <Text task={task} />
          <div className="fields">
            <label>
              Status
              <select value={task.status} onChange={(e) => act(() => api.updateTask(id, { status: e.target.value as Status }))}>
                {STATUSES.map((s) => (
                  <option key={s}>{s}</option>
                ))}
              </select>
            </label>
            <label>
              Runner
              <select
                value={task.runner_id ?? ''}
                onChange={(e) => act(() => api.updateTask(id, { runner_id: e.target.value ? Number(e.target.value) : null }))}
              >
                <option value="">Nobody</option>
                {runners.map((r) => (
                  <option key={r.id} value={r.id}>
                    {r.name}
                  </option>
                ))}
              </select>
            </label>
          </div>
          <State task={task} runner={runners.find((r) => r.id === task.runner_id)} />
          <Todos task={task} />
          <Links task={task} tasks={tasks} />
          <section>
            <h3>Runs</h3>
            <Runs runs={task.runs} />
          </section>
          <Comments task={task} />
        </>
      )}
    </aside>
  )
}

/** Says what will happen next with an assigned task. */
function State({ task, runner }: { task: Task; runner?: Runner }) {
  if (!runner || task.running || task.status === 'done') return null
  let text: string
  if (task.status !== 'todo') text = `Move the task to todo to start it on ${runner.name}.`
  else if (task.blocked_by.length) text = `Starts when ${task.blocked_by.map((id) => `#${id}`).join(', ')} is done.`
  else if (!runner.enabled) text = `${runner.name} is paused.`
  else if (!runner.online) text = `${runner.name} is offline. The task starts when it connects.`
  else text = `Waiting for ${runner.name} to take the task.`
  return <p className="hint">{text}</p>
}

/** Title and description. The draft survives the periodic refresh. */
function Text({ task }: { task: Task }) {
  const act = useAct()
  const [draft, setDraft] = useState<{ title: string; description: string }>()
  const { title, description } = draft ?? task
  return (
    <form
      className="stack"
      onSubmit={async (e) => {
        e.preventDefault()
        if (draft && (await act(() => api.updateTask(task.id, draft)))) setDraft(undefined)
      }}
    >
      <input className="title" aria-label="Title" required value={title} onChange={(e) => setDraft({ title: e.target.value, description })} />
      <textarea
        aria-label="Description"
        placeholder="Description: what is needed and why"
        rows={Math.min(16, Math.max(4, description.split('\n').length + 1))}
        value={description}
        onChange={(e) => setDraft({ title, description: e.target.value })}
      />
      {draft && (
        <div className="row">
          <button className="primary">Save</button>
          <button type="button" onClick={() => setDraft(undefined)}>
            Discard
          </button>
        </div>
      )}
    </form>
  )
}

function Todos({ task }: { task: Task }) {
  const act = useAct()
  const [title, setTitle] = useState('')
  return (
    <section>
      <h3>
        Todo list {task.todo_total > 0 && <span className="count">{`${task.todo_done}/${task.todo_total}`}</span>}
      </h3>
      <ul className="todos">
        {task.todos.map((t) => (
          <TodoItem key={t.id} todo={t} />
        ))}
      </ul>
      <form
        className="row"
        onSubmit={async (e) => {
          e.preventDefault()
          if (title.trim() && (await act(() => api.addTodo(task.id, title)))) setTitle('')
        }}
      >
        <input className="grow" placeholder="Add an item" aria-label="New todo item" value={title} onChange={(e) => setTitle(e.target.value)} />
        <button>Add</button>
      </form>
    </section>
  )
}

function TodoItem({ todo }: { todo: Todo }) {
  const act = useAct()
  const [draft, setDraft] = useState<{ title: string; description: string }>()
  if (draft) {
    return (
      <li>
        <form
          className="stack"
          onSubmit={async (e) => {
            e.preventDefault()
            if (await act(() => api.updateTodo(todo.id, draft))) setDraft(undefined)
          }}
        >
          <input aria-label="Todo title" autoFocus required value={draft.title} onChange={(e) => setDraft({ ...draft, title: e.target.value })} />
          <textarea
            aria-label="Todo description"
            placeholder="Description"
            rows={3}
            value={draft.description}
            onChange={(e) => setDraft({ ...draft, description: e.target.value })}
          />
          <div className="row">
            <button className="primary">Save</button>
            <button type="button" onClick={() => setDraft(undefined)}>
              Discard
            </button>
            <span className="grow" />
            <button type="button" className="danger" onClick={() => act(() => api.deleteTodo(todo.id))}>
              Remove
            </button>
          </div>
        </form>
      </li>
    )
  }
  return (
    <li className="row top-aligned">
      <input
        type="checkbox"
        aria-label={`Done: ${todo.title}`}
        checked={todo.done}
        onChange={() => act(() => api.updateTodo(todo.id, { done: !todo.done }))}
      />
      <div className={`grow ${todo.done ? 'finished' : ''}`}>
        {todo.title}
        {todo.description && <p className="hint text">{todo.description}</p>}
      </div>
      <button aria-label={`Edit: ${todo.title}`} onClick={() => setDraft({ title: todo.title, description: todo.description })}>
        Edit
      </button>
    </li>
  )
}

/** A link seen from this task: either end can be chosen. */
const RELATIONS: { label: string; kind: LinkKind; outgoing: boolean }[] = [
  { label: 'depends on', kind: 'depends_on', outgoing: true },
  { label: 'is needed by', kind: 'depends_on', outgoing: false },
  { label: 'causes', kind: 'causes', outgoing: true },
  { label: 'is caused by', kind: 'causes', outgoing: false },
]

function Links({ task, tasks }: { task: Task; tasks: TaskSummary[] }) {
  const act = useAct()
  const [relation, setRelation] = useState(0)
  const [other, setOther] = useState('')
  return (
    <section>
      <h3>Links</h3>
      {RELATIONS.map(({ label, kind, outgoing }) => {
        const links = task.links.filter((l) => l.kind === kind && (outgoing ? l.source_id : l.target_id) === task.id)
        return links.map((l) => {
          const id = outgoing ? l.target_id : l.source_id
          const linked = tasks.find((t) => t.id === id)
          return (
            <div className="row" key={`${label}-${id}`}>
              <span className="hint relation">{label}</span>
              <a className="grow" href={`#/task/${id}`}>
                #{id} {linked?.title}
              </a>
              {linked && <span className="hint">{linked.status}</span>}
              <button aria-label={`Remove link: ${label} #${id}`} onClick={() => act(() => api.removeLink(l))}>
                Remove
              </button>
            </div>
          )
        })
      })}
      <form
        className="row"
        onSubmit={async (e) => {
          e.preventDefault()
          const { kind, outgoing } = RELATIONS[relation]
          const id = Number(other)
          const link: Link = outgoing
            ? { source_id: task.id, kind, target_id: id }
            : { source_id: id, kind, target_id: task.id }
          if (id && (await act(() => api.addLink(link)))) setOther('')
        }}
      >
        <select aria-label="Relation" value={relation} onChange={(e) => setRelation(Number(e.target.value))}>
          {RELATIONS.map((r, i) => (
            <option key={r.label} value={i}>
              {r.label}
            </option>
          ))}
        </select>
        <select className="grow" aria-label="Other task" value={other} onChange={(e) => setOther(e.target.value)}>
          <option value="">Choose a task</option>
          {tasks
            .filter((t) => t.id !== task.id)
            .map((t) => (
              <option key={t.id} value={t.id}>
                #{t.id} {t.title}
              </option>
            ))}
        </select>
        <button disabled={!other}>Link</button>
      </form>
    </section>
  )
}

function Comments({ task }: { task: Task }) {
  const act = useAct()
  const [body, setBody] = useState('')
  return (
    <section>
      <h3>Comments</h3>
      {task.comments.map((c) => (
        <article className={`comment ${c.author}`} key={c.id}>
          <header>
            <strong>{c.author === 'agent' ? 'Agent' : 'User'}</strong> <span className="hint">{time(c.created_at)}</span>
          </header>
          <p className="text">{c.body}</p>
        </article>
      ))}
      <form
        className="stack"
        onSubmit={async (e) => {
          e.preventDefault()
          if (await act(() => api.addComment(task.id, body))) setBody('')
        }}
      >
        <textarea aria-label="New comment" placeholder="Write a comment" rows={3} value={body} onChange={(e) => setBody(e.target.value)} />
        <div className="row">
          <button disabled={!body.trim()}>Comment</button>
        </div>
      </form>
    </section>
  )
}
