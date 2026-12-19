import { ApiError, deleteSkill, getSkill, listSkills, putSkill, SKILL_ID_PATTERN, type Skill, type SkillRef } from "./api";

const $ = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;

/**
 * The Skills page: a sidebar with the list of skills (Add, Delete on each) and an edit form
 * with id, description and explanation. Saving is all or nothing: Save stays disabled until
 * every field is filled and the id is valid, and a refused save changes nothing.
 */
export class SkillsView {
  private readonly list = $<HTMLUListElement>("skill-list");
  private readonly empty = $<HTMLParagraphElement>("skill-empty");
  private readonly form = $<HTMLFormElement>("skill-form");
  private readonly placeholder = $<HTMLParagraphElement>("skill-placeholder");
  private readonly title = $<HTMLHeadingElement>("skill-form-title");
  private readonly idInput = $<HTMLInputElement>("skill-id");
  private readonly descriptionInput = $<HTMLInputElement>("skill-description");
  private readonly explanationInput = $<HTMLTextAreaElement>("skill-explanation");
  private readonly saveButton = $<HTMLButtonElement>("skill-save");
  private readonly message = $<HTMLSpanElement>("skill-message");

  private skills: SkillRef[] = [];
  /** Id of the skill in the form; null for a new skill or when the form is closed. */
  private selected: string | null = null;
  /** The form content as last loaded or saved, to detect unsaved edits. */
  private saved: Skill | null = null;

  constructor(
    private readonly project: () => string | null,
    private readonly onError: (error: unknown) => void,
  ) {
    $<HTMLButtonElement>("skill-add").addEventListener("click", () => this.startNew());
    for (const input of [this.idInput, this.descriptionInput, this.explanationInput]) {
      input.addEventListener("input", () => this.updateValidity());
    }
    this.form.addEventListener("submit", (event) => {
      event.preventDefault();
      void this.save();
    });
  }

  /** Reloads the list, keeping the current selection when it still exists. */
  async load(): Promise<void> {
    const project = this.project();
    if (!project) return;
    try {
      const skills = await listSkills(project);
      if (project !== this.project()) return;
      this.skills = skills;
    } catch (error) {
      if (project === this.project()) this.onError(error);
      return;
    }
    this.renderList();
    if (this.selected !== null && !this.skills.some((s) => s.id === this.selected)) {
      this.closeForm();
    }
  }

  /** Forgets everything of the current project. */
  reset(): void {
    this.skills = [];
    this.renderList();
    this.closeForm();
  }

  get count(): number {
    return this.skills.length;
  }

  private renderList(): void {
    this.list.replaceChildren(
      ...this.skills.map((skill) => {
        const item = document.createElement("li");
        item.className = "skill-item";
        item.classList.toggle("selected", skill.id === this.selected);

        const open = document.createElement("button");
        open.type = "button";
        open.className = "skill-open";
        const id = document.createElement("span");
        id.className = "skill-id";
        id.textContent = skill.id;
        const description = document.createElement("span");
        description.className = "skill-description muted";
        description.textContent = skill.description;
        open.append(id, description);
        open.addEventListener("click", () => void this.select(skill.id));

        const remove = document.createElement("button");
        remove.type = "button";
        remove.className = "skill-delete";
        remove.textContent = "Delete";
        remove.title = `Delete ${skill.id}`;
        remove.addEventListener("click", () => void this.remove(skill.id));

        item.append(open, remove);
        return item;
      }),
    );
    this.empty.hidden = this.skills.length > 0;
  }

  private async select(id: string): Promise<void> {
    if (id === this.selected || !this.confirmDiscard()) return;
    const project = this.project();
    if (!project) return;
    try {
      const skill = await getSkill(project, id);
      if (project !== this.project()) return;
      this.openForm(skill, false);
    } catch (error) {
      this.onError(error);
    }
  }

  private startNew(): void {
    if (!this.confirmDiscard()) return;
    this.openForm({ id: "", description: "", explanation: "" }, true);
    this.idInput.focus();
  }

  private openForm(skill: Skill, isNew: boolean): void {
    this.selected = isNew ? null : skill.id;
    this.saved = isNew ? null : skill;
    this.title.textContent = isNew ? "New skill" : skill.id;
    this.idInput.value = skill.id;
    this.idInput.readOnly = !isNew;
    this.descriptionInput.value = skill.description;
    this.explanationInput.value = skill.explanation;
    this.setMessage("");
    this.form.hidden = false;
    this.placeholder.hidden = true;
    this.updateValidity();
    this.renderList();
  }

  private closeForm(): void {
    this.selected = null;
    this.saved = null;
    this.form.hidden = true;
    this.placeholder.hidden = false;
    this.renderList();
  }

  private current(): Skill {
    return {
      id: this.idInput.value.trim(),
      description: this.descriptionInput.value,
      explanation: this.explanationInput.value,
    };
  }

  /** Enables Save only when every field is filled and the id matches the spec. */
  private updateValidity(): void {
    const skill = this.current();
    const idOk = SKILL_ID_PATTERN.test(skill.id);
    const filled = skill.description.trim() !== "" && skill.explanation.trim() !== "";
    this.idInput.classList.toggle("invalid", skill.id !== "" && !idOk);
    this.saveButton.disabled = !(idOk && filled);
  }

  private isDirty(): boolean {
    if (this.form.hidden) return false;
    const now = this.current();
    const before = this.saved ?? { id: "", description: "", explanation: "" };
    return now.id !== before.id || now.description !== before.description || now.explanation !== before.explanation;
  }

  confirmDiscard(): boolean {
    return !this.isDirty() || window.confirm("Discard unsaved changes?");
  }

  private async save(): Promise<void> {
    this.updateValidity();
    if (this.saveButton.disabled) return;
    const project = this.project();
    if (!project) return;
    const skill = this.current();
    const isNew = this.selected === null;
    if (isNew && this.skills.some((s) => s.id === skill.id)) {
      const replace = window.confirm(`A skill "${skill.id}" already exists. Replace it?`);
      if (!replace) return;
    }
    this.saveButton.disabled = true;
    try {
      await putSkill(project, skill);
    } catch (error) {
      if (error instanceof ApiError && (error.status === 400 || error.status === 422)) {
        this.setMessage(error.message, true);
      } else {
        this.onError(error);
      }
      this.updateValidity();
      return;
    }
    this.selected = skill.id;
    await this.load();
    this.openForm(skill, false);
    this.setMessage("Saved.");
  }

  private async remove(id: string): Promise<void> {
    if (!window.confirm(`Delete skill "${id}" and all its links?`)) return;
    const project = this.project();
    if (!project) return;
    try {
      await deleteSkill(project, id);
    } catch (error) {
      this.onError(error);
      return;
    }
    if (id === this.selected) this.closeForm();
    await this.load();
  }

  private setMessage(text: string, isError = false): void {
    this.message.textContent = text;
    this.message.className = isError ? "error" : "muted";
  }
}
