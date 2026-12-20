export const STATUSES = ['created', 'detailing', 'todo', 'progress', 'done'] as const
export type Status = (typeof STATUSES)[number]
export type LinkKind = 'causes' | 'depends_on'
export type RunStatus = 'running' | 'succeeded' | 'failed' | 'cancelled'

export interface Project {
  id: number
  name: string
  archived: boolean
}

export interface TaskSummary {
  id: number
  project_id: number
  title: string
  status: Status
  todo_total: number
  todo_done: number
  blocked_by: number[]
  running: boolean
  last_run: RunStatus | null
}

export interface Todo {
  id: number
  title: string
  description: string
  done: boolean
}

export interface Comment {
  id: number
  author: 'user' | 'agent'
  body: string
  created_at: number
}

export interface Link {
  source_id: number
  kind: LinkKind
  target_id: number
}

export interface Run {
  id: number
  task_id: number
  task_title: string
  runner_id: number | null
  status: RunStatus
  error: string | null
  cancel_requested: boolean
  started_at: number
  finished_at: number | null
}

export interface Task extends TaskSummary {
  description: string
  todos: Todo[]
  comments: Comment[]
  links: Link[]
  runs: Run[]
}

export interface RunnerInput {
  name: string
  agent: 'claude' | 'opencode'
  workdir: string
  agents_md: string
  claude_json: string
  opencode_json: string
  enabled: boolean
}

export interface Runner extends RunnerInput {
  id: number
  token: string
  online: boolean
  last_seen: number | null
  host: string | null
}

export class ApiError extends Error {
  constructor(
    readonly status: number,
    message: string,
  ) {
    super(message)
  }
}

const TOKEN_KEY = 'whogilty-admin-token'

export function setAdminToken(token: string) {
  localStorage.setItem(TOKEN_KEY, token)
}

async function call<T>(method: string, path: string, body?: unknown): Promise<T> {
  const headers: Record<string, string> = {}
  const token = localStorage.getItem(TOKEN_KEY)
  if (token) headers.authorization = `Bearer ${token}`
  if (body !== undefined) headers['content-type'] = 'application/json'
  const res = await fetch(`/api${path}`, { method, headers, body: body === undefined ? undefined : JSON.stringify(body) })
  const text = await res.text()
  if (!res.ok) {
    let message = text || res.statusText
    try {
      message = JSON.parse(text).error ?? message
    } catch {
      // Not JSON: show the text.
    }
    throw new ApiError(res.status, message)
  }
  return (text ? JSON.parse(text) : undefined) as T
}

export const api = {
  projects: () => call<Project[]>('GET', '/projects'),
  createProject: (name: string) => call<Project>('POST', '/projects', { name }),
  updateProject: (id: number, patch: Partial<Omit<Project, 'id'>>) => call<Project>('PATCH', `/projects/${id}`, patch),
  tasks: (projectId: number) => call<TaskSummary[]>('GET', `/projects/${projectId}/tasks`),
  task: (id: number) => call<Task>('GET', `/tasks/${id}`),
  createTask: (projectId: number, title: string) => call<Task>('POST', `/projects/${projectId}/tasks`, { title }),
  updateTask: (id: number, patch: Partial<Pick<Task, 'title' | 'description' | 'status'>>) =>
    call<Task>('PATCH', `/tasks/${id}`, patch),
  deleteTask: (id: number) => call<void>('DELETE', `/tasks/${id}`),
  addTodo: (taskId: number, title: string) => call<Task>('POST', `/tasks/${taskId}/todos`, { title }),
  updateTodo: (id: number, patch: Partial<Omit<Todo, 'id'>>) => call<Task>('PATCH', `/todos/${id}`, patch),
  deleteTodo: (id: number) => call<Task>('DELETE', `/todos/${id}`),
  addComment: (taskId: number, body: string) => call<Task>('POST', `/tasks/${taskId}/comments`, { body }),
  addLink: (link: Link) => call<Task>('POST', '/links', link),
  removeLink: (l: Link) => call<Task>('DELETE', `/links/${l.source_id}/${l.kind}/${l.target_id}`),
  run: (id: number) => call<Run & { log: string }>('GET', `/runs/${id}`),
  cancelRun: (id: number) => call<void>('POST', `/runs/${id}/cancel`),
  runner: (projectId: number) => call<Runner | null>('GET', `/projects/${projectId}/runner`),
  createRunner: (projectId: number, input: RunnerInput) => call<Runner>('POST', `/projects/${projectId}/runner`, input),
  updateRunner: (id: number, input: RunnerInput) => call<Runner>('PUT', `/runners/${id}`, input),
  deleteRunner: (id: number) => call<void>('DELETE', `/runners/${id}`),
  rotateToken: (id: number) => call<Runner>('POST', `/runners/${id}/token`),
  runnerRuns: (id: number) => call<Run[]>('GET', `/runners/${id}/runs`),
}
