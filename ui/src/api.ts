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
