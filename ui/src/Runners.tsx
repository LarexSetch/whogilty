import { useState } from 'react'
import { api, type Runner, type RunnerInput, type TaskSummary } from './api'
import { time, useAct, usePoll } from './hooks'
import { Runs } from './Runs'

const NEW: RunnerInput = {
  name: '',
  agent: 'claude',
  workdir: '',
  agents_md: '',
  claude_json: JSON.stringify({ permissions: { defaultMode: 'acceptEdits', allow: [] }, mcpServers: {} }, null, 2),
  opencode_json: JSON.stringify({ $schema: 'https://opencode.ai/config.json' }, null, 2),
  enabled: true,
}

interface Props {
  runners: Runner[]
  tasks: TaskSummary[]
  selected?: string
}

export function Runners({ runners, tasks, selected }: Props) {
  const runner = runners.find((r) => String(r.id) === selected)
  return (
    <main className="runners">
      <nav className="runner-list" aria-label="Runners">
        {runners.map((r) => {
          const own = tasks.filter((t) => t.runner_id === r.id)
          const active = own.find((t) => t.running)
          return (
            <a key={r.id} className={`card ${r === runner ? 'selected' : ''}`} href={`#/runners/${r.id}`}>
              <span className="card-title">{r.name}</span>
              <span className="meta">
                <span>
                  <i className={`dot ${r.online ? 'online' : 'offline'}`} />
                  {r.online ? 'online' : 'offline'}
                </span>
                <span>{r.agent}</span>
                {!r.enabled && <span>paused</span>}
                <span>{active ? `working on #${active.id}` : `${own.filter((t) => t.status !== 'done').length} open`}</span>
              </span>
            </a>
          )
        })}
        <a className="button" href="#/runners/new">
          New runner
        </a>
      </nav>
      {runner ? (
        <div className="runner-page" key={runner.id}>
          <Connection runner={runner} />
          <Work runner={runner} tasks={tasks.filter((t) => t.runner_id === runner.id)} />
          <Configuration runner={runner} />
        </div>
      ) : selected === 'new' ? (
        <div className="runner-page" key="new">
          <Configuration />
        </div>
      ) : (
        <p className="empty">
          {runners.length
            ? 'Choose a runner to see its configuration and tasks.'
            : 'A runner executes tasks with Claude Code or OpenCode on a machine of yours. Create one to get its token.'}
        </p>
      )}
    </main>
  )
}

function Connection({ runner }: { runner: Runner }) {
  const act = useAct()
  const [shown, setShown] = useState(false)
  const command = (token: string) => `BACKEND_URL=${location.origin} RUNNER_TOKEN=${token} whogilty-runner`
  return (
    <section>
      <h2>{runner.name}</h2>
      <p className="hint">
        {runner.online ? 'Online' : 'Offline'}
        {runner.host && ` on ${runner.host}`}
        {runner.last_seen ? `, last seen ${time(runner.last_seen)}` : '. Start it with this command:'}
      </p>
      <pre className="command">{command(shown ? runner.token : '••••••••')}</pre>
      <div className="row">
        <button onClick={() => setShown(!shown)}>{shown ? 'Hide token' : 'Show token'}</button>
        <button onClick={() => act(() => navigator.clipboard.writeText(command(runner.token)))}>Copy command</button>
        <button
          onClick={() => {
            if (confirm('Replace the token? A connected runner stops until it is started with the new one.')) {
              void act(() => api.rotateToken(runner.id))
            }
          }}
        >
          New token
        </button>
      </div>
    </section>
  )
}

function Work({ runner, tasks }: { runner: Runner; tasks: TaskSummary[] }) {
  const runs = usePoll(`runs-${runner.id}`, () => api.runnerRuns(runner.id))
  const open = tasks.filter((t) => t.status !== 'done')
  return (
    <>
      <section>
        <h3>Assigned tasks</h3>
        {open.length === 0 && <p className="hint">No open tasks. Assign one in the task panel on the board.</p>}
        {open.map((t) => (
          <div className="row" key={t.id}>
            <i className={`dot ${t.status}`} />
            <a className="grow" href={`#/task/${t.id}`}>
              #{t.id} {t.title}
            </a>
            <span className="hint">{t.status}</span>
          </div>
        ))}
      </section>
      <section>
        <h3>Runs</h3>
        {runs.data ? <Runs runs={runs.data} showTask /> : <p className="hint">{runs.error?.message ?? 'Loading…'}</p>}
      </section>
    </>
  )
}

function jsonError(text: string): string | undefined {
  try {
    const value: unknown = JSON.parse(text)
    return value && typeof value === 'object' && !Array.isArray(value) ? undefined : 'Must be a JSON object.'
  } catch (e) {
    return (e as Error).message
  }
}

function Configuration({ runner }: { runner?: Runner }) {
  const act = useAct()
  const [draft, setDraft] = useState<RunnerInput>()
  const saved: RunnerInput = runner ?? NEW
  const value = draft ?? saved
  const set = (patch: Partial<RunnerInput>) => {
    const { name, agent, workdir, agents_md, claude_json, opencode_json, enabled } = value
    setDraft({ name, agent, workdir, agents_md, claude_json, opencode_json, enabled, ...patch })
  }
  const file = value.agent === 'claude' ? 'claude_json' : 'opencode_json'
  const invalid = jsonError(value[file])
  return (
    <form
      className="stack"
      onSubmit={async (e) => {
        e.preventDefault()
        const ok = await act(async () => {
          if (runner) await api.updateRunner(runner.id, value)
          else location.hash = `#/runners/${(await api.createRunner(value)).id}`
        })
        if (ok) setDraft(undefined)
      }}
    >
      <h3>{runner ? 'Configuration' : 'New runner'}</h3>
      <div className="fields">
        <label>
          Name
          <input required value={value.name} onChange={(e) => set({ name: e.target.value })} />
        </label>
        <label>
          Agent
          <select value={value.agent} onChange={(e) => set({ agent: e.target.value as RunnerInput['agent'] })}>
            <option value="claude">Claude Code</option>
            <option value="opencode">OpenCode</option>
          </select>
        </label>
      </div>
      <label>
        Working directory on the runner’s machine
        <input required pattern="/.*" title="An absolute path" placeholder="/home/me/project" value={value.workdir} onChange={(e) => set({ workdir: e.target.value })} />
      </label>
      <label className="check">
        <input type="checkbox" checked={value.enabled} onChange={(e) => set({ enabled: e.target.checked })} />
        Take new tasks
      </label>
      <label>
        AGENTS.md
        <textarea className="code" rows={10} spellCheck={false} value={value.agents_md} onChange={(e) => set({ agents_md: e.target.value })} />
      </label>
      <p className="hint">Added to the instructions the project already has. Files in the working directory are not changed.</p>
      <label>
        {value.agent === 'claude' ? 'claude.json' : 'opencode.json'}
        <textarea
          className="code"
          rows={14}
          spellCheck={false}
          aria-invalid={!!invalid}
          value={value[file]}
          onChange={(e) => set({ [file]: e.target.value })}
        />
      </label>
      {invalid && <p className="error">{invalid}</p>}
      <p className="hint">
        {value.agent === 'claude'
          ? 'Claude Code settings (model, permissions, env, hooks) and mcpServers. Nobody can confirm a tool during a run: list the needed ones in permissions.allow.'
          : 'OpenCode configuration. Nobody can confirm an action during a run: “ask” permissions are rejected.'}{' '}
        The task tools are added automatically. Changes apply from the next run.
      </p>
      <div className="row">
        <button className="primary" disabled={!!invalid || (!!runner && !draft)}>
          {runner ? 'Save' : 'Create runner'}
        </button>
        {draft && (
          <button type="button" onClick={() => setDraft(undefined)}>
            Discard
          </button>
        )}
        <span className="grow" />
        {runner && (
          <button
            type="button"
            className="danger"
            onClick={() => {
              if (!confirm(`Delete the runner ${runner.name}? Its tasks stay, without a runner.`)) return
              void act(async () => {
                await api.deleteRunner(runner.id)
                location.hash = '#/runners'
              })
            }}
          >
            Delete runner
          </button>
        )}
      </div>
    </form>
  )
}
