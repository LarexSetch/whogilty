import {
  approveEvaluation,
  cancelEvaluation,
  createEvaluation,
  getEvaluation,
  getProposal,
  getRun,
  listEvaluations,
  rejectEvaluation,
  UnauthorizedError,
  type Evaluation,
  type EvaluationAgent,
  type EvaluationRun,
  type EvaluationStatus,
  type EvaluationView,
  type Flag,
  type Proposal,
  type RunMetrics,
  type Task,
  type ToolCall,
  type ToolItem,
} from "./api";
import { countChanges, proposalElements } from "./proposal";

const $ = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;

const REFRESH_MS = 5_000;
/** An evaluation that waits longer was probably not seen by any runner. */
const QUEUED_MS = 60_000;

const AGENTS: Record<EvaluationAgent, string> = { claude: "Claude", opencode: "OpenCode" };

/** Not only a color: every flag has its own sign and its name. */
const SIGNS: Record<Flag, string> = { used: "✓", relevant: "+", irrelevant: "−", confusing: "!" };

const ACTIVE: readonly EvaluationStatus[] = ["queued", "running", "classifying", "optimizing"];
const isActive = (evaluation: Evaluation) => ACTIVE.includes(evaluation.status);

/** Only here run B has passed with the proposal; elsewhere it is a record of an attempt that did not help. */
const PROPOSED: readonly EvaluationStatus[] = ["review", "accepted", "rejected"];

/** Metrics in the table; only those with a difference come from `comparison.difference`. */
const ROWS: readonly (readonly [string, string])[] = [
  ["end", "End"],
  ["tests", "Tests"],
  ["input_tokens", "Input tokens"],
  ["output_tokens", "Output tokens"],
  ["cache_read_tokens", "Cache read tokens"],
  ["cache_write_tokens", "Cache write tokens"],
  ["turns", "Turns"],
  ["cost_usd", "Cost, USD"],
  ["duration_s", "Time, s"],
  ["files_changed", "Files changed"],
  ["lines_changed", "Lines changed"],
];

/** The run of B that counts: the last one. */
const lastRunB = (runs: EvaluationRun[]) => runs.filter((r) => r.arm === "whogilty").at(-1);

/** The short text for the card of a task. */
export function evaluationLabel(evaluation: EvaluationView): string {
  const score = lastRunB(evaluation.runs)?.score;
  return `Evaluation: ${evaluation.status}${score == null ? "" : `, score ${format(score)}`}`;
}

/**
 * The evaluations of the selected task: the panel in its form (start, cancel, history) and the report in place of
 * the board. Refreshes itself only while an evaluation is active and the page is visible.
 */
export class EvaluationsView {
  private readonly panel = $<HTMLElement>("evaluation-panel");
  private readonly agentSelect = $<HTMLSelectElement>("evaluation-agent");
  private readonly startButton = $<HTMLButtonElement>("evaluation-start");
  private readonly hint = $<HTMLParagraphElement>("evaluation-hint");
  private readonly history = $<HTMLUListElement>("evaluation-history");
  private readonly message = $<HTMLParagraphElement>("evaluation-message");
  private readonly board = $<HTMLElement>("tasks-overview");
  private readonly report = $<HTMLElement>("evaluation-report");
  private readonly summary = $<HTMLElement>("evaluation-summary");
  private readonly proposalPanel = $<HTMLElement>("evaluation-proposal");
  private readonly approveButton = $<HTMLButtonElement>("evaluation-approve");
  private readonly rejectButton = $<HTMLButtonElement>("evaluation-reject");
  private readonly cancelButton = $<HTMLButtonElement>("evaluation-cancel");
  private readonly runSelect = $<HTMLSelectElement>("evaluation-run");
  private readonly sourceSelect = $<HTMLSelectElement>("evaluation-source");
  private readonly classSelect = $<HTMLSelectElement>("evaluation-class");
  private readonly calls = $<HTMLElement>("evaluation-calls");

  private task: Task | null = null;
  private evaluations: Evaluation[] = [];
  /** The newest evaluation could not be loaded yet, so nothing can be started. */
  private loaded = false;
  private busy = false;
  /** The evaluation in the report. */
  private opened: EvaluationView | null = null;
  /** The proposal of the opened evaluation; null while it is loaded or if there is none to show. */
  private proposal: Proposal | null = null;
  private proposalRequest = 0;
  /** Calls of the selected run; null while they are loaded or no run is selected. */
  private openedCalls: ToolCall[] | null = null;
  private timer: number | undefined;
  private refreshing = false;
  /** Change with the task and with the selected run, so that late answers are dropped. */
  private session = 0;
  private runRequest = 0;

  constructor(
    private readonly token: () => string | null,
    /** Called with every 401. Other errors are shown in the panel. */
    private readonly onUnauthorized: (error: unknown) => void,
    /** Called with the newest evaluation of a task whenever it was loaded. */
    private readonly onLatest: (taskId: string, latest: EvaluationView) => void,
  ) {
    this.startButton.addEventListener("click", () => void this.start());
    this.cancelButton.addEventListener("click", () => void this.cancel());
    this.approveButton.addEventListener("click", () => void this.approve());
    this.rejectButton.addEventListener("click", () => void this.reject());
    $("evaluation-back").addEventListener("click", () => this.closeReport());
    this.runSelect.addEventListener("change", () => void this.loadCalls());
    for (const select of [this.sourceSelect, this.classSelect]) {
      select.addEventListener("change", () => this.renderCalls());
    }
  }

  /** Shows the evaluations of a task. Only a finished task can have them. */
  show(task: Task | null): void {
    const next = task?.status === "done" ? task : null;
    if (next?.id !== this.task?.id) {
      this.session++;
      this.busy = this.refreshing = this.loaded = false;
      this.evaluations = [];
      this.closeReport();
      this.setMessage("");
    }
    this.task = next;
    this.renderPanel();
    if (next) void this.refresh();
  }

  private async refresh(): Promise<void> {
    const token = this.token();
    const task = this.task;
    if (!token || !task || this.refreshing) return;
    const session = this.session;
    this.refreshing = true;
    try {
      const evaluations = await listEvaluations(token, task.id);
      const newest = evaluations[0];
      const latest = newest ? await getEvaluation(token, newest.id) : null;
      const openedId = this.opened?.id;
      const opened = !openedId || openedId === latest?.id ? latest : await getEvaluation(token, openedId);
      if (session !== this.session) return;
      this.evaluations = evaluations;
      this.loaded = true;
      if (latest) this.onLatest(task.id, latest);
      // The report may have been closed or changed in the meantime.
      if (opened && this.opened?.id === opened.id) this.updateReport(opened);
      if (this.message.dataset.source === "refresh") this.setMessage("");
    } catch (error) {
      if (session === this.session) this.fail(error, "refresh");
    } finally {
      if (session === this.session) {
        this.refreshing = false;
        this.renderPanel();
      }
    }
  }

  private async start(): Promise<void> {
    const task = this.task;
    if (!task || this.startButton.disabled) return;
    const agent = this.agentSelect.value as EvaluationAgent;
    await this.act((token) => createEvaluation(token, task.id, agent), "Queued.");
  }

  private async cancel(): Promise<void> {
    const evaluation = this.opened;
    if (!evaluation || !window.confirm("Cancel this evaluation? What was already spent on it is lost.")) return;
    await this.act((token) => cancelEvaluation(token, evaluation.id), "Canceled.");
  }

  private async approve(): Promise<void> {
    const { opened, proposal } = this;
    if (!opened || !proposal) return;
    const question = `Apply these changes to the real graph? ${countChanges(proposal)}. A backup of the database is saved before.`;
    if (!window.confirm(question)) return;
    await this.act((token) => approveEvaluation(token, opened.id), "Approved: the graph is changed.");
  }

  private async reject(): Promise<void> {
    const evaluation = this.opened;
    const reason = evaluation && window.prompt("Reject these changes? The graph stays as it is. Reason (may stay empty):", "");
    if (!evaluation || reason === null) return;
    await this.act((token) => rejectEvaluation(token, evaluation.id, reason), "Rejected.");
  }

  /** One change at a time, then the new state. */
  private async act(action: (token: string) => Promise<unknown>, done: string): Promise<void> {
    const token = this.token();
    if (this.busy || !token) return;
    const session = this.session;
    this.busy = true;
    this.setMessage("");
    this.renderPanel();
    try {
      await action(token);
      if (session === this.session) this.setMessage(done);
    } catch (error) {
      if (session === this.session) this.fail(error);
    }
    if (session !== this.session) return;
    this.busy = false;
    this.renderPanel();
    // Also after an error: the state was probably not the one on the screen.
    await this.refresh();
  }

  private fail(error: unknown, source = "action"): void {
    if (error instanceof UnauthorizedError) this.onUnauthorized(error);
    else this.setMessage((error as Error).message, true, source);
  }

  private setMessage(text: string, isError = false, source = "action"): void {
    this.message.textContent = text;
    this.message.className = isError ? "error" : "muted";
    this.message.dataset.source = source;
  }

  /** Why the task cannot be evaluated now; empty if it can. */
  private obstacle(task: Task): string {
    const newest = this.evaluations[0];
    if (!task.start_commit) return "The task has no start commit. Set it first.";
    if (!task.has_snapshot) return "The task has no snapshot of the graph, and it cannot be added later.";
    if (newest && isActive(newest)) return "An evaluation is already running.";
    if (newest?.status === "review") return "The last evaluation waits for a review.";
    return "";
  }

  private renderPanel(): void {
    const task = this.task;
    this.panel.hidden = !task;
    this.schedule();
    if (!task) return;
    const obstacle = this.obstacle(task);
    this.startButton.disabled = this.busy || !this.loaded || obstacle !== "";
    this.agentSelect.disabled = this.startButton.disabled;
    this.cancelButton.disabled = this.rejectButton.disabled = this.busy;
    this.approveButton.disabled = this.busy || !this.proposal;
    const newest = this.evaluations[0];
    const waits = newest?.status === "queued" && Date.now() - Date.parse(newest.created_at) > QUEUED_MS;
    this.hint.textContent = waits
      ? "Queued for more than a minute: the runner (whogilty-runner) may not be running."
      : obstacle || "Repeats the task twice with the agent, without and with whogilty. This costs money.";
    this.history.replaceChildren(
      ...this.evaluations.map((evaluation) => {
        const item = document.createElement("li");
        const open = document.createElement("button");
        open.type = "button";
        open.textContent = `${new Date(evaluation.created_at).toLocaleString()} · ${evaluation.status}`;
        if (evaluation.id === this.opened?.id) open.setAttribute("aria-current", "true");
        open.addEventListener("click", () => void this.openReport(evaluation.id));
        item.append(open);
        return item;
      }),
    );
  }

  /** Keeps the timer only while something can change. */
  private schedule(): void {
    const needed = this.task !== null && this.evaluations.some(isActive);
    if (needed && this.timer === undefined) {
      this.timer = window.setInterval(() => {
        // The panel has no layout while another page is open.
        if (document.visibilityState === "visible" && this.panel.offsetParent && !this.busy) void this.refresh();
      }, REFRESH_MS);
    } else if (!needed && this.timer !== undefined) {
      window.clearInterval(this.timer);
      this.timer = undefined;
    }
  }

  private async openReport(id: string): Promise<void> {
    const token = this.token();
    if (!token) return;
    const session = this.session;
    try {
      const evaluation = await getEvaluation(token, id);
      if (session !== this.session) return;
      this.closeReport();
      this.board.hidden = true;
      this.report.hidden = false;
      this.updateReport(evaluation);
      this.renderPanel();
    } catch (error) {
      if (session === this.session) this.fail(error);
    }
  }

  private closeReport(): void {
    this.opened = null;
    this.openedCalls = null;
    this.proposal = null;
    this.runRequest++;
    this.proposalRequest++;
    this.proposalPanel.replaceChildren();
    this.board.hidden = false;
    this.report.hidden = true;
    this.summary.replaceChildren();
    this.calls.replaceChildren();
    this.runSelect.replaceChildren();
    for (const button of this.history.querySelectorAll("[aria-current]")) button.removeAttribute("aria-current");
  }

  /** Draws only what changed, so that a refresh does not close what the user opened. */
  private updateReport(evaluation: EvaluationView): void {
    const before = this.opened;
    this.opened = evaluation;
    this.cancelButton.hidden = !isActive(evaluation);
    this.approveButton.hidden = this.rejectButton.hidden = evaluation.status !== "review";
    if (before && JSON.stringify(before) === JSON.stringify(evaluation)) return;
    this.renderSummary(evaluation);
    // It can no longer change.
    if (PROPOSED.includes(evaluation.status) && !this.proposal) void this.loadProposal(evaluation);

    const selected = this.runSelect.value;
    const placeholder = new Option(evaluation.runs.length ? "Select a run…" : "No run has finished yet", "");
    this.runSelect.replaceChildren(placeholder, ...evaluation.runs.map((run) => new Option(runName(run), run.id)));
    const run = evaluation.runs.find((r) => r.id === selected);
    this.runSelect.value = run ? selected : "";
    // The runner sends a run again once it is scored.
    const old = before?.runs.find((r) => r.id === selected);
    if (run && JSON.stringify(run) !== JSON.stringify(old)) void this.loadCalls();
    else if (!run) this.renderCalls();
  }

  private renderSummary(evaluation: EvaluationView): void {
    const { runs, settings } = evaluation;
    const a = runs.find((r) => r.arm === "default");
    const b = lastRunB(runs);
    const agent = settings.agent ?? evaluation.agent;
    const threshold = settings.scoring?.threshold;
    const facts = [
      `Status: ${evaluation.status}`,
      `Agent: ${agent ? AGENTS[agent] : "default of the runner"}${settings.agent_version ? ` ${settings.agent_version}` : ""}`,
      `Model: ${settings.model ?? "default of the agent"}`,
      `Score: ${format(b?.score)}${threshold == null ? "" : ` (threshold ${format(threshold)})`}`,
    ];
    const parts = [element("p", facts.join("\n"), "facts"), element("p", explain(evaluation, b, threshold), "verdict")];
    if (a || b) parts.push(element("h3", "Comparison"), ...comparison(a, b));
    const iterations = runs.filter((r) => r.arm === "whogilty");
    if (iterations.length) {
      const list = document.createElement("ul");
      list.append(...iterations.map((run) => element("li", `${runName(run)}: score ${format(run.score)}`)));
      parts.push(element("h3", "Iterations"), list);
    }
    this.summary.replaceChildren(...parts);
  }

  private async loadProposal(evaluation: EvaluationView): Promise<void> {
    const token = this.token();
    if (!token) return;
    const request = ++this.proposalRequest;
    this.proposalPanel.replaceChildren(element("p", "Loading the proposed changes…", "muted"));
    try {
      const proposal = await getProposal(token, evaluation.id);
      if (request !== this.proposalRequest) return;
      const first = evaluation.runs.find((run) => run.arm === "whogilty");
      const scores = { before: format(first?.score), after: format(lastRunB(evaluation.runs)?.score) };
      this.proposalPanel.replaceChildren(...proposalElements(proposal, scores));
      this.proposal = proposal;
      this.renderPanel();
    } catch (error) {
      if (request !== this.proposalRequest) return;
      this.proposalPanel.replaceChildren(element("p", (error as Error).message, "error"));
      if (error instanceof UnauthorizedError) this.onUnauthorized(error);
    }
  }

  private async loadCalls(): Promise<void> {
    const token = this.token();
    const evaluation = this.opened;
    const id = this.runSelect.value;
    const request = ++this.runRequest;
    this.openedCalls = null;
    this.renderCalls();
    if (!token || !evaluation || !id) return;
    try {
      const run = await getRun(token, evaluation.id, id);
      if (request !== this.runRequest) return;
      this.openedCalls = run.calls;
      this.renderCalls();
    } catch (error) {
      if (request !== this.runRequest) return;
      this.calls.replaceChildren(element("p", (error as Error).message, "error"));
      if (error instanceof UnauthorizedError) this.onUnauthorized(error);
    }
  }

  private renderCalls(): void {
    if (!this.openedCalls) {
      this.calls.replaceChildren(element("p", this.runSelect.value ? "Loading…" : "", "muted"));
      return;
    }
    const [source, callClass] = [this.sourceSelect.value, this.classSelect.value];
    const shown = this.openedCalls.filter(
      (call) => (!source || call.source === source) && (!callClass || call.class === callClass),
    );
    const count = element("p", `${shown.length} of ${this.openedCalls.length} calls`, "muted");
    this.calls.replaceChildren(count, ...shown.map(callElement));
  }
}

function runName(run: EvaluationRun): string {
  return run.arm === "default" ? "A: without whogilty" : `B: with whogilty, iteration ${run.iteration}`;
}

/** One sentence about the result. */
function explain(evaluation: EvaluationView, b: EvaluationRun | undefined, threshold: number | undefined): string {
  if (evaluation.status === "review") {
    return `Run B passed with changes of the graph: the score ${format(b?.score)} reaches the threshold ${format(threshold)}. The changes wait for your approval.`;
  }
  if (evaluation.status === "accepted") return "The proposed changes were approved and are in the graph.";
  if (evaluation.status === "rejected") {
    return `The proposed changes were rejected${evaluation.error ? `: ${evaluation.error}` : "."}`;
  }
  if (evaluation.error) return `${isActive(evaluation) ? "Note" : "Not passed"}: ${evaluation.error}.`;
  if (evaluation.status === "passed") {
    return `Passed: the score ${format(b?.score)} reaches the threshold ${format(threshold)}.`;
  }
  return isActive(evaluation) ? "The evaluation is not finished yet." : `The evaluation is ${evaluation.status}.`;
}

function comparison(a: EvaluationRun | undefined, b: EvaluationRun | undefined): HTMLElement[] {
  const result = b?.metrics.comparison;
  const parts: HTMLElement[] = [];
  if (result && !result.comparable) parts.push(element("p", `⚠ Not comparable: ${result.reason ?? "unknown"}`, "warning"));
  for (const run of [a, b]) {
    const reason = run?.metrics.contaminated;
    if (run && reason) parts.push(element("p", `⚠ ${runName(run)} is contaminated: ${reason}`, "warning"));
  }
  if (result && result.comparable && !result.tests_comparable) {
    const atStart = words(result.tests_at_start);
    parts.push(element("p", `⚠ The tests are not comparable. Their result on the start commit: ${atStart}.`, "warning"));
  }
  for (const run of [a, b]) {
    const changed = run?.metrics.changed_tests;
    if (run && changed?.length) {
      parts.push(element("p", `${runName(run)} changed tests, so their result proves less: ${changed.join(", ")}`));
    }
  }
  parts.push(element("p", "One run each, so chance has a large part in the differences.", "muted"));

  const table = document.createElement("table");
  const head = table.createTHead().insertRow();
  for (const title of ["", "A: without", "B: with", "B − A", "%"]) {
    const cell = element("th", title);
    cell.setAttribute("scope", "col");
    head.append(cell);
  }
  const body = table.createTBody();
  for (const [name, title] of ROWS) {
    const row = body.insertRow();
    const heading = element("th", title);
    heading.setAttribute("scope", "row");
    const difference = result?.difference?.[name];
    const percent = difference?.percent;
    const values = [
      value(a?.metrics, name),
      value(b?.metrics, name),
      signed(difference?.absolute),
      percent == null ? "" : `${signed(percent)} %`,
    ];
    row.append(heading, ...values.map((text) => element("td", text)));
  }
  parts.push(table);
  return parts;
}

function value(metrics: RunMetrics | undefined, name: string): string {
  const found = metrics?.[name];
  return typeof found === "string" ? words(found) : format(typeof found === "number" ? found : null);
}

/** A call that shows its items when it is opened. */
function callElement(call: ToolCall): HTMLElement {
  const title = `${call.seq}. ${call.tool} (${call.source}, ${call.class})`;
  const numbers = `${call.item_count} items · utility ${format(call.utility)}`;
  if (!call.items.length) {
    const plain = element("div", "", "call");
    plain.append(element("strong", title), element("span", call.query, "query"), element("span", numbers, "muted"));
    return plain;
  }
  const details = document.createElement("details");
  details.className = "call";
  const summary = document.createElement("summary");
  summary.append(element("strong", title), element("span", call.query, "query"), element("span", numbers, "muted"));
  details.append(summary);
  details.addEventListener(
    "toggle",
    () => {
      const list = document.createElement("ul");
      list.append(...call.items.map(itemElement));
      details.append(list);
    },
    { once: true },
  );
  return details;
}

function itemElement(item: ToolItem): HTMLLIElement {
  const entry = document.createElement("li");
  const flag = element("span", `${SIGNS[item.flag] ?? "?"} ${item.flag}`, `flag ${item.flag}`);
  entry.append(flag);
  if (item.stale) entry.append(element("span", "⌫ stale", "flag stale"));
  entry.append(element("span", `${item.kind}: ${item.ref}`, "ref"));
  const by = item.decided_by === "rule" ? "a rule" : "the Critic";
  entry.append(element("div", `${item.reason} Decided by ${by}.${evidenceText(item.evidence)}`, "muted"));
  return entry;
}

function evidenceText(evidence: ToolItem["evidence"]): string {
  if (!Array.isArray(evidence) || !evidence.length) return "";
  return ` Evidence: ${evidence.map((e) => ("call" in e ? `call ${e.call}` : e.path)).join(", ")}.`;
}

function element(tag: string, text: string, className = ""): HTMLElement {
  const created = document.createElement(tag);
  created.textContent = text;
  if (className) created.className = className;
  return created;
}

const words = (text: string) => text.replaceAll("_", " ");

function format(number: number | null | undefined): string {
  return number == null ? "–" : number.toLocaleString(undefined, { maximumFractionDigits: 2 });
}

function signed(number: number | null | undefined): string {
  return number == null ? "" : number.toLocaleString(undefined, { maximumFractionDigits: 2, signDisplay: "exceptZero" });
}
