import { useState } from 'react'
import { api, type Project } from './api'
import { useAct } from './hooks'

export function Projects({ projects }: { projects: Project[] }) {
  const act = useAct()
  const [name, setName] = useState('')
  const active = projects.filter((p) => !p.archived)
  const archived = projects.filter((p) => p.archived)
  return (
    <main className="page">
      <form
        className="stack"
        onSubmit={async (e) => {
          e.preventDefault()
          const ok = await act(async () => {
            location.hash = `#/${(await api.createProject(name)).id}/runner`
          })
          if (ok) setName('')
        }}
      >
        <h2>New project</h2>
        <p className="hint">A project has its own tasks and its own runner.</p>
        <div className="row">
          <input className="grow" required placeholder="Name" aria-label="Project name" value={name} onChange={(e) => setName(e.target.value)} />
          <button className="primary">Create project</button>
        </div>
      </form>
      {active.length > 0 && (
        <section>
          <h3>Projects</h3>
          {active.map((p) => (
            <Item key={p.id} project={p} />
          ))}
        </section>
      )}
      {archived.length > 0 && (
        <section>
          <h3>Archived</h3>
          <p className="hint">Tasks stay readable. No new tasks are created and the runner does not start any.</p>
          {archived.map((p) => (
            <Item key={p.id} project={p} />
          ))}
        </section>
      )}
    </main>
  )
}

function Item({ project }: { project: Project }) {
  const act = useAct()
  const [name, setName] = useState<string>()
  if (name !== undefined) {
    return (
      <form
        className="row"
        onSubmit={async (e) => {
          e.preventDefault()
          if (await act(() => api.updateProject(project.id, { name }))) setName(undefined)
        }}
      >
        <input className="grow" aria-label="Project name" autoFocus required value={name} onChange={(e) => setName(e.target.value)} />
        <button className="primary">Save</button>
        <button type="button" onClick={() => setName(undefined)}>
          Discard
        </button>
      </form>
    )
  }
  return (
    <div className="row">
      <a className="grow" href={`#/${project.id}`}>
        {project.name}
      </a>
      <button aria-label={`Rename: ${project.name}`} onClick={() => setName(project.name)}>
        Rename
      </button>
      <button
        aria-label={`${project.archived ? 'Restore' : 'Archive'}: ${project.name}`}
        onClick={() => act(() => api.updateProject(project.id, { archived: !project.archived }))}
      >
        {project.archived ? 'Restore' : 'Archive'}
      </button>
    </div>
  )
}
