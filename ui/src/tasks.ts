import {
  createTask,
  deleteTask,
  getEvaluation,
  getTask,
  listEvaluations,
  listTasks,
  setTaskCommit,
  setTaskStatus,
  TASK_STATUSES,
  UnauthorizedError,
  updateTask,
  type Task,
  type TaskRef,
  type TaskStatus,
} from "./api";
import { evaluationLabel, EvaluationsView } from "./evaluation";

const $ = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;

const LABELS: Record<TaskStatus, string> = { create: "Create", todo: "Todo", progress: "Progress", done: "Done" };

/** The status after this one; undefined for the last. */
const nextStatus = (status: TaskStatus): TaskStatus | undefined => TASK_STATUSES[TASK_STATUSES.indexOf(status) + 1];

const isStarted = (status: TaskStatus) => status === "progress" || status === "done";

/**
 * The Tasks page: a board with one column per status and the form of the selected or new task.
 * One request runs at a time with the form locked. A refused request keeps what was typed.
 */
export class TasksView {
  private readonly board = $<HTMLDivElement>("task-board");
  private readonly addButton = $<HTMLButtonElement>("task-add");
  private readonly form = $<HTMLFormElement>("task-form");
  private readonly placeholder = $<HTMLParagraphElement>("task-placeholder");
  private readonly heading = $<HTMLHeadingElement>("task-form-title");
  private readonly facts = $<HTMLParagraphElement>("task-facts");
  private readonly titleInput = $<HTMLInputElement>("task-title");
  private readonly descriptionInput = $<HTMLTextAreaElement>("task-description");
  private readonly commitField = $<HTMLLabelElement>("task-commit-field");
  private readonly commitInput = $<HTMLInputElement>("task-commit");
  private readonly commitButton = $<HTMLButtonElement>("task-commit-save");
  private readonly saveButton = $<HTMLButtonElement>("task-save");
  private readonly nextButton = $<HTMLButtonElement>("task-next");
  private readonly deleteButton = $<HTMLButtonElement>("task-delete");
  private readonly message = $<HTMLParagraphElement>("task-message");

  private readonly evaluations: EvaluationsView;

  private tasks: TaskRef[] = [];
  /** Text about the last evaluation for the cards, by task. */
  private readonly labels = new Map<string, string>();
  /** The task in the form as last loaded; null for a new task or when the form is closed. */
  private task: Task | null = null;
  private busy = false;
  /** Changes with the token, so that late answers for another project are dropped. */
  private session = 0;

  constructor(
    private readonly token: () => string | null,
    /** Called with errors that do not belong to the form, and with every 401. */
    private readonly onError: (error: unknown) => void,
  ) {
    this.evaluations = new EvaluationsView(token, onError, (taskId, latest) => {
      const label = evaluationLabel(latest);
      if (this.labels.get(taskId) === label) return;
      this.labels.set(taskId, label);
      this.renderBoard();
    });
    this.addButton.addEventListener("click", () => this.startNew());
    for (const input of [this.titleInput, this.descriptionInput, this.commitInput]) {
      input.addEventListener("input", () => this.updateControls());
    }
    this.form.addEventListener("submit", (event) => {
      event.preventDefault();
      void this.save();
    });
    this.commitButton.addEventListener("click", () => void this.saveCommit());
    this.nextButton.addEventListener("click", () => void this.moveOn());
    this.deleteButton.addEventListener("click", () => void this.remove());
    this.renderBoard();
  }

  /** Reloads the board and the selected task. Unsaved text in the form is kept. */
  async load(): Promise<void> {
    await this.run(async (token, isCurrent) => {
      const tasks = await listTasks(token);
      if (!isCurrent()) return;
      this.tasks = tasks;
      this.renderBoard();
      void this.loadLabels(token, isCurrent);
      const selected = this.task;
      if (!selected || this.isDirty()) return;
      if (!tasks.some((t) => t.id === selected.id)) {
        this.closeForm();
        return;
      }
      const task = await getTask(token, selected.id);
      if (isCurrent()) this.openForm(task);
    }, false);
  }

  /** Adds the last evaluation to the cards of finished tasks, one after the other: the board can be used meanwhile. */
  private async loadLabels(token: string, isCurrent: () => boolean): Promise<void> {
    for (const task of this.tasks.filter((t) => t.status === "done")) {
      try {
        const newest = (await listEvaluations(token, task.id))[0];
        const label = newest && evaluationLabel(await getEvaluation(token, newest.id));
        if (!isCurrent()) return;
        if (label && this.labels.get(task.id) !== label) {
          this.labels.set(task.id, label);
          this.renderBoard();
        }
      } catch {
        // Only an addition to the board. Opening the task shows the error.
        return;
      }
    }
  }

  /** Forgets everything of the current project. */
  reset(): void {
    this.session++;
    this.busy = false;
    this.tasks = [];
    this.labels.clear();
    this.closeForm();
  }

  private renderBoard(): void {
    this.board.replaceChildren(
      ...TASK_STATUSES.map((status) => {
        const tasks = this.tasks.filter((t) => t.status === status);
        const column = document.createElement("section");
        column.className = "task-column";
        const heading = document.createElement("h2");
        heading.textContent = `${LABELS[status]} (${tasks.length})`;
        const list = document.createElement("ul");
        // The backend sends the newest first.
        list.append(...tasks.map((task) => this.card(task)));
        column.append(heading, list);
        return column;
      }),
    );
  }

  private card(task: TaskRef): HTMLLIElement {
    const item = document.createElement("li");
    const open = document.createElement("button");
    open.type = "button";
    open.className = "task-card";
    if (task.id === this.task?.id) open.setAttribute("aria-current", "true");
    const title = document.createElement("span");
    title.className = "task-card-title";
    title.textContent = task.title;
    const created = document.createElement("span");
    created.className = "hint muted";
    created.textContent = formatDate(task.created_at);
    open.append(title, created);
    const label = this.labels.get(task.id);
    if (label) {
      const evaluation = document.createElement("span");
      evaluation.className = "hint";
      evaluation.textContent = label;
      open.append(evaluation);
    }
    open.addEventListener("click", () => void this.select(task.id));
    item.append(open);
    return item;
  }

  private async select(id: string): Promise<void> {
    if (this.busy || !this.confirmDiscard()) return;
    await this.run(async (token, isCurrent) => {
      const task = await getTask(token, id);
      if (isCurrent()) this.openForm(task);
    }, false);
  }

  private startNew(): void {
    if (this.busy || !this.confirmDiscard()) return;
    this.openForm(null);
    this.titleInput.focus();
  }

  /** Shows a task, or an empty form for a new one. `commit` is typed text to keep. */
  private openForm(task: Task | null, commit = task?.start_commit ?? ""): void {
    this.task = task;
    this.heading.textContent = task ? "Task" : "New task";
    this.titleInput.value = task?.title ?? "";
    this.descriptionInput.value = task?.description ?? "";
    this.commitInput.value = commit;
    this.facts.textContent = task
      ? [
          `Status: ${LABELS[task.status]}`,
          `Created: ${formatDate(task.created_at)}`,
          `Updated: ${formatDate(task.updated_at)}`,
          `Start commit: ${task.start_commit ?? "not set"}`,
          `Snapshot: ${task.has_snapshot ? "saved" : "none"}`,
        ].join("\n")
      : "";
    this.form.hidden = false;
    this.placeholder.hidden = true;
    this.evaluations.show(task);
    this.setMessage("");
    this.updateControls();
    this.renderBoard();
  }

  private closeForm(): void {
    this.task = null;
    this.titleInput.value = this.descriptionInput.value = this.commitInput.value = "";
    this.form.hidden = true;
    this.placeholder.hidden = false;
    this.evaluations.show(null);
    this.setMessage("");
    this.updateControls();
    this.renderBoard();
  }

  /** Which fields and buttons are shown and usable in the current state. */
  private updateControls(): void {
    const status = this.task?.status;
    const started = status !== undefined && isStarted(status);
    const next = status && nextStatus(status);
    const filled = this.titleInput.value.trim() !== "" && this.descriptionInput.value.trim() !== "";

    this.addButton.disabled = this.busy;
    this.titleInput.readOnly = this.descriptionInput.readOnly = started || this.busy;
    this.commitInput.readOnly = this.busy;
    this.commitField.hidden = !started && status !== "todo";
    this.commitButton.hidden = !started;
    this.commitButton.disabled = this.busy || !this.isCommitDirty() || this.commitInput.value.trim() === "";
    this.saveButton.hidden = started;
    this.saveButton.disabled = this.busy || !filled || !this.isTextDirty();
    this.nextButton.hidden = !next;
    this.nextButton.textContent = next ? `Move to ${LABELS[next]}` : "";
    const unsaved = this.isTextDirty() || (started && this.isCommitDirty());
    this.nextButton.disabled = this.busy || unsaved;
    this.nextButton.title = unsaved ? "Save the changes first" : "";
    this.deleteButton.hidden = !this.task;
    this.deleteButton.disabled = this.busy;
  }

  private isTextDirty(): boolean {
    return (
      this.titleInput.value !== (this.task?.title ?? "") || !sameText(this.descriptionInput.value, this.task?.description ?? "")
    );
  }

  private isCommitDirty(): boolean {
    return this.commitInput.value.trim() !== (this.task?.start_commit ?? "");
  }

  private isDirty(): boolean {
    return !this.form.hidden && (this.isTextDirty() || this.isCommitDirty());
  }

  private confirmDiscard(): boolean {
    return !this.isDirty() || window.confirm("Discard unsaved changes?");
  }

  private async save(): Promise<void> {
    if (this.saveButton.hidden || this.saveButton.disabled) return;
    const title = this.titleInput.value;
    const description = this.descriptionInput.value;
    const commit = this.commitInput.value;
    await this.run(async (token, isCurrent) => {
      let id = this.task?.id;
      if (id) await updateTask(token, id, title, description);
      else id = await createTask(token, title, description);
      await this.reopen(token, id, "Saved.", isCurrent, commit);
    });
  }

  private async saveCommit(): Promise<void> {
    const id = this.task?.id;
    if (!id) return;
    await this.run(async (token, isCurrent) => {
      await setTaskCommit(token, id, this.commitInput.value.trim());
      await this.reopen(token, id, "Start commit saved.", isCurrent);
    });
  }

  private async moveOn(): Promise<void> {
    const task = this.task;
    const next = task && nextStatus(task.status);
    if (!next) return;
    const commit = next === "progress" ? this.commitInput.value.trim() : "";
    await this.run(async (token, isCurrent) => {
      await setTaskStatus(token, task.id, next, commit || undefined);
      await this.reopen(token, task.id, `Moved to ${LABELS[next]}.`, isCurrent);
    });
  }

  private async remove(): Promise<void> {
    const task = this.task;
    if (!task) return;
    if (!window.confirm(`Delete task "${task.title}"? Its snapshot of the graph and its evaluations are deleted too.`)) return;
    await this.run(async (token, isCurrent) => {
      await deleteTask(token, task.id);
      if (!isCurrent()) return;
      this.tasks = this.tasks.filter((t) => t.id !== task.id);
      this.closeForm();
    });
  }

  /** Shows the new state after a successful change. */
  private async reopen(token: string, id: string, done: string, isCurrent: () => boolean, commit?: string): Promise<void> {
    let task: Task;
    let tasks: TaskRef[];
    try {
      [task, tasks] = await Promise.all([getTask(token, id), listTasks(token)]);
    } catch (error) {
      if (error instanceof UnauthorizedError) throw error;
      if (!isCurrent()) return;
      // The change itself is saved: an open form would offer to send it again.
      this.closeForm();
      this.onError(new Error(`${done} Reloading failed, use Refresh: ${(error as Error).message}`));
      return;
    }
    if (!isCurrent()) return;
    this.tasks = tasks;
    this.openForm(task, commit);
    this.setMessage(done);
  }

  /** Runs one request with the form locked. Errors of form actions are shown next to the form. */
  private async run(
    action: (token: string, isCurrent: () => boolean) => Promise<void>,
    inForm = true,
  ): Promise<void> {
    const token = this.token();
    if (this.busy || !token) return;
    const session = this.session;
    const isCurrent = () => session === this.session;
    this.busy = true;
    if (inForm) this.setMessage("");
    this.updateControls();
    try {
      await action(token, isCurrent);
    } catch (error) {
      if (!isCurrent()) return;
      if (inForm && !(error instanceof UnauthorizedError)) this.setMessage((error as Error).message, true);
      else this.onError(error);
    } finally {
      if (isCurrent()) {
        this.busy = false;
        this.updateControls();
      }
    }
  }

  private setMessage(text: string, isError = false): void {
    this.message.textContent = text;
    this.message.className = isError ? "error" : "muted";
  }
}

/** A textarea turns every line break into "\n", so that difference is not an edit. */
function sameText(typed: string, saved: string): boolean {
  return typed === saved.replace(/\r\n?/g, "\n");
}

function formatDate(value: string): string {
  return new Date(value).toLocaleString();
}
