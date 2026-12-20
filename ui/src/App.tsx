import { useCallback, useEffect, useState } from 'react'
import { api, ApiError, setAdminToken, type Project } from './api'
import { Board } from './Board'
import { ActContext, ProjectContext, useHash, usePoll, type Act } from './hooks'
import { Projects } from './Projects'
import { RunnerPage } from './Runners'
import { TaskPanel } from './TaskPanel'

const PROJECT_KEY = 'whogilty-project'

export function App() {
  const [projectId, page, id] = useHash()
  const projects = usePoll('projects', api.projects)
  const byId = (wanted: string | null) => projects.data?.find((p) => String(p.id) === wanted)
  // Without a project in the address: the last used one, or the first.
  const project =
    byId(projectId) ?? byId(localStorage.getItem(PROJECT_KEY)) ?? projects.data?.find((p) => !p.archived) ?? projects.data?.[0]
  const current = project?.id
  useEffect(() => {
    if (current) localStorage.setItem(PROJECT_KEY, String(current))
  }, [current])
  const tasks = usePoll(`tasks-${current}`, async () => (current ? api.tasks(current) : []))
  const runner = usePoll(`runner-${current}`, async () => (current ? api.runner(current) : null))
  const [failure, setFailure] = useState<string>()
  // Tells the open panel to load its own data again.
  const [version, setVersion] = useState(0)

  const { reload: reloadProjects } = projects
  const { reload: reloadTasks } = tasks
  const { reload: reloadRunner } = runner
  const reloadAll = useCallback(
    () => Promise.all([reloadProjects(), reloadTasks(), reloadRunner()]),
    [reloadProjects, reloadTasks, reloadRunner],
  )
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
      await reloadAll()
      return ok
    },
    [reloadAll],
  )

  const error = projects.error ?? tasks.error ?? runner.error
  if (error instanceof ApiError && error.status === 401) {
    return <Login onDone={() => void reloadAll()} />
  }
  const tab = page === 'runner' || page === 'projects' ? page : 'board'
  const link = (name: string, path: string, label: string) => (
    <a href={`#/${current}${path}`} aria-current={tab === name ? 'page' : undefined}>
      {label}
    </a>
  )
  return (
    <ActContext value={act}>
      <header className="top">
        <strong>Whogilty</strong>
        {project && (
          <>
            <ProjectSelect projects={projects.data ?? []} project={project} page={tab} />
            <nav>
              {link('board', '', 'Board')}
              {link('runner', '/runner', 'Runner')}
              {link('projects', '/projects', 'Projects')}
            </nav>
          </>
        )}
      </header>
      {(failure ?? error) && (
        <div className="failure" role="alert">
          <span>{failure ?? `Cannot load the data: ${error?.message}`}</span>
          {failure && <button onClick={() => setFailure(undefined)}>Dismiss</button>}
        </div>
      )}
      {!projects.data || !tasks.data || runner.data === undefined ? (
        <p className="empty">{error ? '' : 'Loading…'}</p>
      ) : !project || tab === 'projects' ? (
        <Projects projects={projects.data} />
      ) : (
        <ProjectContext value={project}>
          {tab === 'runner' ? (
            <RunnerPage key={project.id} runner={runner.data} />
          ) : (
            <main className="board-page">
              <Board key={project.id} tasks={tasks.data} selected={page === 'task' ? Number(id) : undefined} />
              {page === 'task' && (
                <TaskPanel key={id} id={Number(id)} tasks={tasks.data} runner={runner.data} version={version} />
              )}
            </main>
          )}
        </ProjectContext>
      )}
    </ActContext>
  )
}

/** Shows the name of the project and switches to another one on the same page. */
function ProjectSelect({ projects, project, page }: { projects: Project[]; project: Project; page: string }) {
  const options = (archived: boolean) =>
    projects
      .filter((p) => p.archived === archived)
      .map((p) => (
        <option key={p.id} value={p.id}>
          {p.name}
        </option>
      ))
  const archived = options(true)
  return (
    <select
      className="project"
      aria-label="Project"
      value={project.id}
      onChange={(e) => {
        location.hash = `#/${e.target.value}${page === 'board' ? '' : `/${page}`}`
      }}
    >
      {options(false)}
      {archived.length > 0 && <optgroup label="Archived">{archived}</optgroup>}
    </select>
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
