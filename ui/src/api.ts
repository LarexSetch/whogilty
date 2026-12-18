export interface FileInfo {
  id: string;
  responsibility: string;
  bound: string;
}

export interface DocInfo {
  id: string;
  summary: string;
}

export interface UnitView {
  id: string;
  description: string;
  bound: string;
  /** The parent unit; null for a root unit. Missing from backends without the unit hierarchy. */
  parentId?: string | null;
  docs: DocInfo[];
  files: FileInfo[];
}

export interface Relation {
  sourceFileId: string;
  targetFileId: string;
  summary: string;
}

export interface Graph {
  project: string;
  units: UnitView[];
  /** Files no unit contains, but that reach a unit's file through relations. */
  files: FileInfo[];
  fileRelations: Relation[];
  /** Files that reach no unit at all. */
  unlinkedFiles: FileInfo[];
  unlinkedDocs: DocInfo[];
  /** Skills with at least one link. */
  skills: SkillRef[];
  skillRelations: SkillRelation[];
  /** Skills with no links. */
  unlinkedSkills: SkillRef[];
}

export interface SkillRef {
  id: string;
  description: string;
}

export interface Skill extends SkillRef {
  explanation: string;
}

export interface SkillRelation {
  type: "unit" | "file" | "doc";
  skillId: string;
  targetId: string;
}

/** In the order a task moves through them, one step at a time. */
export const TASK_STATUSES = ["create", "todo", "progress", "done"] as const;

export type TaskStatus = (typeof TASK_STATUSES)[number];

export interface TaskRef {
  id: string;
  title: string;
  status: TaskStatus;
  /** UTC, RFC 3339. */
  created_at: string;
  updated_at: string;
}

export interface Task extends TaskRef {
  description: string;
  /** Full git hash; null until it is set. */
  start_commit: string | null;
  has_snapshot: boolean;
}

export type EvaluationAgent = "claude" | "opencode";

export type EvaluationStatus =
  | "queued"
  | "running"
  | "classifying"
  | "optimizing"
  | "review"
  | "passed"
  | "exhausted"
  | "accepted"
  | "rejected"
  | "failed"
  | "canceled";

export interface Evaluation {
  id: string;
  task_id: string;
  status: EvaluationStatus;
  /** null: the default agent of the runner. */
  agent: EvaluationAgent | null;
  error: string | null;
  /** Empty until the runner reports what it really used. */
  settings: {
    agent?: EvaluationAgent;
    agent_version?: string | null;
    model?: string | null;
    scoring?: { threshold: number };
  };
  created_at: string;
  updated_at: string;
}

/** Written by the runner, so every field may be missing. */
export interface RunMetrics {
  [name: string]: unknown;
  contaminated?: string | null;
  changed_tests?: string[];
  /** Only for the run with whogilty. */
  comparison?: {
    comparable: boolean;
    reason: string | null;
    tests_at_start: string;
    tests_comparable: boolean;
    difference: Record<string, { absolute: number; percent: number | null } | null>;
  };
}

export interface EvaluationRun {
  id: string;
  /** default: without whogilty (A). */
  arm: "default" | "whogilty";
  iteration: number;
  metrics: RunMetrics;
  score: number | null;
}

export interface EvaluationView extends Evaluation {
  /** The default run first, then by iteration. */
  runs: EvaluationRun[];
}

export type Flag = "used" | "relevant" | "irrelevant" | "confusing";

export interface ToolItem {
  rank: number;
  kind: string;
  ref: string;
  flag: Flag;
  stale: boolean;
  decided_by: "rule" | "critic";
  reason: string;
  evidence: ({ call: number } | { path: string })[];
}

export interface ToolCall {
  seq: number;
  tool: string;
  source: "default" | "whogilty";
  class: "retrieval" | "action" | "unknown";
  query: string;
  item_count: number;
  utility: number | null;
  items: ToolItem[];
}

/** A mutate op as the Optimizer wrote it; the fields depend on `op`. */
export interface ProposedOp {
  opid: string;
  op: string;
  [field: string]: unknown;
}

/** What an op changes, as it was when the proposal arrived. */
export interface BeforeEntry {
  kind: "unit" | "file" | "doc" | "unit_file" | "unit_doc" | "relation" | "parent" | "skill_link";
  id: string[];
  /** null: it did not exist. */
  value: unknown;
}

export interface ReplayDifference {
  task: string;
  tool: string;
  query: string;
  kind: string;
  ref: string;
}

/** Written by the runner, so every field may be missing. */
export interface ReplayResult {
  confidence?: "normal" | "weak" | "not_checked";
  tasks?: string[];
  queries?: number;
  lost?: ReplayDifference[];
  gained?: ReplayDifference[];
  noise?: { before: number; after: number };
  suggestion?: { threshold: number } | null;
}

export interface Proposal {
  ops: ProposedOp[];
  /** The reason of every op by its opid. */
  why: Record<string, string>;
  replay: ReplayResult | null;
  before: BeforeEntry[];
  /** Descriptions of the named units by id. */
  units: Record<string, string>;
}

/** Skill id rule from the spec: latin letters, digits and "-", 10 to 200 characters. */
export const SKILL_ID_PATTERN = /^[A-Za-z0-9-]{10,200}$/;

export class UnauthorizedError extends Error {}

/** A non-2xx reply other than 401; `status` lets callers tell 400, 404 and 422 apart. */
export class ApiError extends Error {
  constructor(
    readonly status: number,
    message: string,
  ) {
    super(message);
  }
}

/** Backend host without the /api prefix. Empty = same origin as the UI. */
const apiHost = (window.__WHOGILTY_CONFIG__?.API_HOST || import.meta.env.API_HOST || "").replace(/\/+$/, "");

/** Sends one authorized request. Returns the parsed JSON body, or undefined for 204. */
async function request<T>(token: string, method: string, path: string, body?: unknown): Promise<T> {
  const headers: Record<string, string> = { Authorization: `Bearer ${token}` };
  if (body !== undefined) headers["Content-Type"] = "application/json";
  const response = await fetch(`${apiHost}${path}`, {
    method,
    headers,
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  if (response.status === 401) {
    throw new UnauthorizedError("The token was rejected.");
  }
  if (!response.ok) {
    let message = `HTTP ${response.status}`;
    try {
      const error = (await response.json()) as { error?: string };
      if (error.error) message += `: ${error.error}`;
    } catch {
      // Not JSON; keep the status only.
    }
    throw new ApiError(response.status, message);
  }
  if (response.status === 204) return undefined as T;
  return (await response.json()) as T;
}

const skillPath = (id: string) => `/api/skill/${encodeURIComponent(id)}`;

export function fetchGraph(token: string): Promise<Graph> {
  return request<Graph>(token, "GET", "/api/graph");
}

/** All skills of the project, sorted by id. */
export async function listSkills(token: string): Promise<SkillRef[]> {
  return (await request<{ items: SkillRef[] }>(token, "GET", "/api/skill")).items;
}

export function getSkill(token: string, id: string): Promise<Skill> {
  return request<Skill>(token, "GET", skillPath(id));
}

/** Creates the skill or replaces its description and explanation (204). */
export function putSkill(token: string, skill: Skill): Promise<void> {
  return request<void>(token, "PUT", skillPath(skill.id), {
    description: skill.description,
    explanation: skill.explanation,
  });
}

/** Removes the skill with its links; an unknown id also succeeds (204). */
export function deleteSkill(token: string, id: string): Promise<void> {
  return request<void>(token, "DELETE", skillPath(id));
}

const taskPath = (id: string) => `/api/task/${encodeURIComponent(id)}`;

/** All tasks of the project, newest first. */
export async function listTasks(token: string): Promise<TaskRef[]> {
  return (await request<{ items: TaskRef[] }>(token, "GET", "/api/task")).items;
}

export function getTask(token: string, id: string): Promise<Task> {
  return request<Task>(token, "GET", taskPath(id));
}

/** Returns the id of the new task. */
export async function createTask(token: string, title: string, description: string): Promise<string> {
  return (await request<{ id: string }>(token, "POST", "/api/task", { title, description })).id;
}

export function updateTask(token: string, id: string, title: string, description: string): Promise<void> {
  return request<void>(token, "PUT", taskPath(id), { title, description });
}

/** `commit` is the start commit, only allowed with the status "progress". */
export function setTaskStatus(token: string, id: string, status: TaskStatus, commit?: string): Promise<void> {
  return request<void>(token, "POST", `${taskPath(id)}/status`, { status, commit });
}

export function setTaskCommit(token: string, id: string, commit: string): Promise<void> {
  return request<void>(token, "PUT", `${taskPath(id)}/commit`, { commit });
}

/** Removes the task with its snapshot; an unknown id also succeeds (204). */
export function deleteTask(token: string, id: string): Promise<void> {
  return request<void>(token, "DELETE", taskPath(id));
}

const evaluationPath = (id: string) => `/api/evaluation/${encodeURIComponent(id)}`;

/** The evaluations of a task, newest first, without runs. */
export async function listEvaluations(token: string, taskId: string): Promise<Evaluation[]> {
  return (await request<{ items: Evaluation[] }>(token, "GET", `${taskPath(taskId)}/evaluation`)).items;
}

/** Queues an evaluation for the runner; 409 if one is open, 422 if the task cannot be evaluated. */
export function createEvaluation(token: string, taskId: string, agent: EvaluationAgent): Promise<{ id: string }> {
  return request<{ id: string }>(token, "POST", `${taskPath(taskId)}/evaluation`, { agent });
}

/** With its runs, but without their calls. */
export function getEvaluation(token: string, id: string): Promise<EvaluationView> {
  return request<EvaluationView>(token, "GET", evaluationPath(id));
}

export function getRun(token: string, id: string, runId: string): Promise<EvaluationRun & { calls: ToolCall[] }> {
  return request(token, "GET", `${evaluationPath(id)}/run/${encodeURIComponent(runId)}`);
}

export function cancelEvaluation(token: string, id: string): Promise<void> {
  return request<void>(token, "POST", `${evaluationPath(id)}/cancel`);
}

/** The proposed graph changes; 404 if there are none. */
export function getProposal(token: string, id: string): Promise<Proposal> {
  return request<Proposal>(token, "GET", `${evaluationPath(id)}/proposal`);
}

/** Applies all proposed changes to the real graph; 409 if the graph has changed or an op failed. */
export function approveEvaluation(token: string, id: string): Promise<void> {
  return request<void>(token, "POST", `${evaluationPath(id)}/approve`);
}

export function rejectEvaluation(token: string, id: string, reason: string): Promise<void> {
  return request<void>(token, "POST", `${evaluationPath(id)}/reject`, { reason });
}
