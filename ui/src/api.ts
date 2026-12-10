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
}

export class UnauthorizedError extends Error {}

/** Backend host without the /api prefix. Empty = same origin as the UI. */
const apiHost = (window.__WHOGILTY_CONFIG__?.API_HOST || import.meta.env.API_HOST || "").replace(/\/+$/, "");

export async function fetchGraph(token: string): Promise<Graph> {
  const response = await fetch(`${apiHost}/api/graph`, {
    headers: { Authorization: `Bearer ${token}` },
  });
  if (response.status === 401) {
    throw new UnauthorizedError("The token was rejected.");
  }
  if (!response.ok) {
    let message = `HTTP ${response.status}`;
    try {
      const body = (await response.json()) as { error?: string };
      if (body.error) message += `: ${body.error}`;
    } catch {
      // Not JSON; keep the status only.
    }
    throw new Error(message);
  }
  return (await response.json()) as Graph;
}
