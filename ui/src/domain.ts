import type cytoscape from "cytoscape";

import {
  createDomainNode,
  deleteDomainNode,
  deleteDomainRelation,
  putDomainRelation,
  replaceDomainNode,
  UnauthorizedError,
  unlinkDomain,
  type DomainCodeLink,
  type DomainGraph,
  type DomainKind,
  type DomainNode,
  type DomainNodeInput,
  type DomainRelation,
} from "./api";
import { BASE_STYLE, createCanvas, element, ELK_OPTIONS, field, focusEdges, FOCUS_STYLE, highlightNodes, LAYOUT, list, paragraph, shorten, type StyleRule } from "./graph-common";

const KIND_LABELS: Record<DomainKind, string> = {
  domain: "Domain",
  context: "Context",
  glossary: "Glossary term",
  entity: "Entity",
  value_object: "Value object",
  operation: "Operation",
};

/** What a `parentId` stands for, by the kind of the owned node: the relation, and the kind and form label of the owner. */
const OWNER: Partial<Record<DomainKind, { relation: string; kind: DomainKind; label: string }>> = {
  domain: { relation: "subdomain", kind: "domain", label: "Parent domain" },
  glossary: { relation: "term", kind: "domain", label: "Owner (domain)" },
  operation: { relation: "operation", kind: "context", label: "Owner (context)" },
};

const isObject = (node: DomainNode) => node.kind === "entity" || node.kind === "value_object";

/** The stored relation that two nodes can have in this direction; null if their kinds cannot be related. */
function relationType(source: DomainNode, target: DomainNode): DomainRelation["type"] | null {
  if (source.kind === "domain") return target.kind === "context" ? "spans" : null;
  if (!isObject(target)) return null;
  if (source.kind === "context") return "contains";
  if (source.kind === "operation") return "targets";
  return isObject(source) ? "associations" : null;
}

/** The detail that a type of relation needs, and its possible values. */
const DETAILS: Partial<Record<DomainRelation["type"], { key: "access" | "cardinality"; label: string; values: string[] }>> = {
  targets: { key: "access", label: "Access", values: ["read", "mutate"] },
  associations: { key: "cardinality", label: "Cardinality", values: ["has_one", "has_many", "many_to_many"] },
};

/** A line from source to target; `owner` lines come from `parentId`, the others are stored relations. */
interface Edge {
  source: string;
  target: string;
  type: string;
  label: string;
  owner: boolean;
}

/** A term or operation without an owner. A domain without a parent is a root, not detached. */
const isDetached = (node: DomainNode) => node.parentId === null && (node.kind === "glossary" || node.kind === "operation");

function relationLabel(relation: DomainRelation): string {
  const detail = relation.access ?? relation.cardinality;
  return detail ? `${relation.type}: ${detail}` : relation.type;
}

/** The line from the owner or parent of a node. */
function ownerEdge(node: DomainNode): Edge | null {
  const type = OWNER[node.kind]?.relation;
  return node.parentId && type ? { source: node.parentId, target: node.id, type, label: type, owner: true } : null;
}

const relationEdge = (rel: DomainRelation): Edge => ({
  source: rel.sourceId,
  target: rel.targetId,
  type: rel.type,
  label: relationLabel(rel),
  owner: false,
});

/** The lines between existing nodes. */
function edgesOf(nodes: Map<string, DomainNode>, relations: DomainRelation[]): Edge[] {
  const edges = [...nodes.values()].map(ownerEdge).filter((e) => e !== null);
  for (const rel of relations) {
    edges.push(relationEdge(rel));
  }
  return edges.filter((e) => nodes.has(e.source) && nodes.has(e.target));
}

const nodeClasses = (node: DomainNode) => (isDetached(node) ? `${node.kind} detached` : node.kind);

const nodeElement = (node: DomainNode, label: string): cytoscape.ElementDefinition => ({
  group: "nodes",
  data: { id: node.id, label },
  classes: nodeClasses(node),
});

const edgeId = (edge: Edge) => `${edge.type}:${edge.source}->${edge.target}`;

const edgeElement = (edge: Edge): cytoscape.ElementDefinition => ({
  group: "edges",
  data: { id: edgeId(edge), source: edge.source, target: edge.target, label: edge.label },
  classes: edge.owner ? `${edge.type} owner` : edge.type,
});

/**
 * Many kinds of edges skip layers here, so the lines follow the routes of ELK around the nodes instead of
 * going straight, and ELK tries more orders of the nodes in each layer.
 */
const DOMAIN_LAYOUT = {
  ...LAYOUT,
  useElkEdgeGeometry: true,
  elk: { ...ELK_OPTIONS, "elk.layered.thoroughness": 50 },
};

/** Colors and shapes of the kinds; the legend in index.html and style.css shows the same. */
const STYLE: StyleRule[] = [
  ...BASE_STYLE,
  { selector: "node.domain", style: { shape: "round-rectangle", "background-color": "#dbe7ff", "border-color": "#3d6fd8", "font-weight": "bold" } },
  { selector: "node.context", style: { shape: "cut-rectangle", "background-color": "#d3f1f0", "border-color": "#1b7c83", "font-weight": "bold" } },
  { selector: "node.glossary", style: { shape: "tag", "background-color": "#f1e6fb", "border-color": "#8250df", "padding-right": "14px" } },
  { selector: "node.entity", style: { shape: "rectangle", "background-color": "#e3f4e8", "border-color": "#2f8f4e" } },
  { selector: "node.value_object", style: { shape: "ellipse", "background-color": "#fff4d6", "border-color": "#c08a00", "padding-left": "12px", "padding-right": "12px" } },
  { selector: "node.operation", style: { shape: "hexagon", "background-color": "#ffe3d9", "border-color": "#bc4c00", "padding-left": "14px", "padding-right": "14px" } },
  { selector: "node.detached", style: { "border-style": "dashed", "border-width": 2 } },
  {
    selector: "edge",
    style: {
      label: "data(label)",
      "font-size": 8,
      color: "#57606a",
      "text-rotation": "autorotate",
      "text-background-color": "#ffffff",
      "text-background-opacity": 0.85,
      "line-color": "#8c959f",
      "target-arrow-color": "#8c959f",
    },
  },
  { selector: "edge:loop", style: { "loop-direction": "0deg", "loop-sweep": "50deg", "text-rotation": "none" } },
  { selector: "edge.owner", style: { width: 2.2, "line-color": "#57606a", "target-arrow-color": "#57606a" } },
  ...FOCUS_STYLE,
  { selector: "edge:selected", style: { "line-color": "#0969da", "target-arrow-color": "#0969da" } },
  // While connecting; `target` also wins over the filter.
  { selector: ".blocked", style: { opacity: 0.15 } },
  { selector: "node.target", style: { opacity: 1 } },
];

const $ = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;

/** Gaps that keep a new node apart from its owner and from the nodes around it. */
const OWNER_GAP = 70;
const NODE_GAP = 12;

const count = (n: number, noun: string) => `${n} ${noun}${n === 1 ? "" : "s"}`;

/**
 * The Domain page: draws a domain graph, creates, edits, moves and deletes its nodes in the details panel, connects
 * them on the canvas, and shows and removes their code links.
 * Every action is one request. After it only the affected elements change, so the other nodes stay in place;
 * a refused request changes neither the graph nor the input.
 */
export class DomainView {
  private readonly container = $<HTMLDivElement>("domain-cy");
  /** Shown instead of the graph while there are no nodes. */
  private readonly empty = $<HTMLParagraphElement>("domain-empty");
  private readonly placeholder = $<HTMLParagraphElement>("domain-placeholder");
  private readonly form = $<HTMLFormElement>("domain-form");
  private readonly fields = $<HTMLFieldSetElement>("domain-fields");
  private readonly title = $<HTMLHeadingElement>("domain-form-title");
  private readonly kindInput = $<HTMLSelectElement>("domain-kind");
  private readonly nameInput = $<HTMLInputElement>("domain-name");
  private readonly descriptionInput = $<HTMLTextAreaElement>("domain-description");
  private readonly ownerRow = $<HTMLLabelElement>("domain-owner-row");
  private readonly ownerLabel = $<HTMLSpanElement>("domain-owner-label");
  private readonly ownerInput = $<HTMLSelectElement>("domain-owner");
  private readonly saveButton = $<HTMLButtonElement>("domain-save");
  private readonly deleteButton = $<HTMLButtonElement>("domain-delete");
  private readonly connectButton = $<HTMLButtonElement>("domain-connect");
  /** Shown instead of the form for a selected line and while connecting. */
  private readonly relationPanel = $<HTMLElement>("domain-relation");
  private readonly relationTitle = $<HTMLHeadingElement>("domain-relation-title");
  private readonly relationFields = $<HTMLFieldSetElement>("domain-relation-fields");
  private readonly message = $<HTMLParagraphElement>("domain-message");
  /** Warnings, relations, code links and id of the selected node. */
  private readonly info = $<HTMLDivElement>("domain-info");

  private cy: cytoscape.Core | null = null;
  private nodes = new Map<string, DomainNode>();
  private relations: DomainRelation[] = [];
  private edges: Edge[] = [];
  private links: DomainCodeLink[] = [];
  /** Descriptions of the linked units, by id. */
  private units = new Map<string, string>();

  /** Id of the node in the form or being connected; null for a new node or when neither is open. */
  private selected: string | null = null;
  /** Id of the selected line; null when a node or nothing is selected. */
  private selectedEdge: string | null = null;
  /** The user is choosing a target to connect `selected` to. */
  private connecting = false;
  /** The form content as last loaded or saved, to detect unsaved edits; null when the form is closed. */
  private saved: DomainNodeInput | null = null;
  /** A request is running: the form and the selection must stay as they are. */
  private busy = false;

  constructor(
    private readonly token: () => string | null,
    /** Called when the token is rejected; other errors are shown in the form. */
    private readonly onError: (error: unknown) => void,
    /** Called after the graph was changed here. */
    private readonly onChange: () => void,
  ) {
    for (const [kind, label] of Object.entries(KIND_LABELS)) this.kindInput.append(new Option(label, kind));
    $<HTMLButtonElement>("domain-add").addEventListener("click", () => this.startNew());
    $<HTMLButtonElement>("domain-cancel").addEventListener("click", () => {
      if (this.confirmDiscard()) this.clearSelection();
    });
    this.deleteButton.addEventListener("click", () => void this.remove());
    this.connectButton.addEventListener("click", () => this.startConnect());
    document.addEventListener("keydown", (event) => this.onKey(event));
    this.kindInput.addEventListener("change", () => this.fillOwners(null));
    for (const input of [this.nameInput, this.descriptionInput]) {
      input.addEventListener("input", () => this.updateValidity());
    }
    this.form.addEventListener("submit", (event) => {
      event.preventDefault();
      void this.save();
    });
  }

  /** Replaces the whole graph and computes a new layout. Closes the form. */
  render(graph: DomainGraph): void {
    this.nodes = new Map(graph.nodes.map((n) => [n.id, n]));
    this.relations = graph.relations;
    this.links = graph.links;
    this.units = new Map(graph.units.map((u) => [u.id, u.description]));
    this.edges = edgesOf(this.nodes, this.relations);
    this.empty.hidden = this.nodes.size > 0;
    this.cy?.destroy();

    const elements = [...graph.nodes.map((n) => nodeElement(n, this.labelOf(n))), ...this.edges.map(edgeElement)];
    this.cy = createCanvas(this.container, elements, STYLE, DOMAIN_LAYOUT, {
      select: (key) => this.select(key),
      clear: () => {
        if (!this.connecting && this.confirmDiscard()) this.clearSelection();
      },
    });
    this.cy.on("tap", "edge", (event) => this.selectEdge(event.target.id()));
    // Cytoscape changes its own selection on every tap, also when the user keeps the current form.
    this.cy.on("tap", () => setTimeout(() => this.syncSelection()));
    this.clearSelection();
  }

  /** Dims everything that does not match `text` (name, description, kind). */
  highlight(text: string): void {
    if (this.cy) highlightNodes(this.cy, text, (key) => this.searchText(key));
  }

  get counts(): { nodes: number; relations: number } {
    return { nodes: this.nodes.size, relations: this.relations.length };
  }

  isDirty(): boolean {
    if (!this.saved) return false;
    const now = this.current();
    return now.name !== this.saved.name || now.description !== this.saved.description || now.parentId !== this.saved.parentId;
  }

  /** Whether the form may be left. Asks if there are unsaved changes, and drops them if the user agrees. */
  confirmDiscard(): boolean {
    if (this.busy) return false;
    if (!this.isDirty()) return true;
    if (!window.confirm("Discard unsaved changes?")) return false;
    this.clearSelection();
    return true;
  }

  private searchText(key: string): string {
    const node = this.nodes.get(key);
    return node ? [node.name, node.description, KIND_LABELS[node.kind]].join("\n").toLowerCase() : "";
  }

  private select(key: string): void {
    const node = this.nodes.get(key);
    if (this.connecting) {
      if (node) this.pickTarget(node);
      return;
    }
    if (!node || key === this.selected || !this.confirmDiscard()) return;
    this.openForm(node);
  }

  private startNew(): void {
    if (!this.confirmDiscard()) return;
    this.openForm(null);
    this.nameInput.focus();
  }

  private clearSelection(): void {
    this.selected = null;
    this.saved = null;
    this.closeRelation();
    this.form.hidden = true;
    this.placeholder.hidden = false;
    this.info.replaceChildren();
    this.setMessage("");
    this.syncSelection();
  }

  /** Marks the selected node or line, and only it, on the canvas. */
  private syncSelection(): void {
    if (!this.cy) return;
    this.cy.elements(":selected").unselect();
    this.cy.edges().removeClass("focus");
    if (this.selectedEdge !== null) this.cy.getElementById(this.selectedEdge).addClass("focus").select();
    if (this.selected === null) return;
    this.cy.getElementById(this.selected).select();
    focusEdges(this.cy, this.selected);
  }

  /** Opens the form for a node, or for a new one. */
  private openForm(node: DomainNode | null): void {
    this.closeRelation();
    this.selected = node?.id ?? null;
    this.title.textContent = node ? KIND_LABELS[node.kind] + (isDetached(node) ? " (detached)" : "") : "New node";
    this.kindInput.value = node?.kind ?? "domain";
    this.kindInput.disabled = node !== null;
    this.nameInput.value = node?.name ?? "";
    this.descriptionInput.value = node?.description ?? "";
    this.fillOwners(node?.parentId ?? null);
    this.deleteButton.hidden = node === null;
    // Nothing starts at a term.
    this.connectButton.hidden = node === null || node.kind === "glossary";
    this.setMessage("");
    this.form.hidden = false;
    this.placeholder.hidden = true;
    // Read back from the inputs, which may normalize the text.
    this.saved = this.current();
    this.updateValidity();
    this.showInfo(node);
    this.syncSelection();
  }

  /** Lists the nodes that can own the kind in the form; hides the list for kinds without an owner. */
  private fillOwners(selected: string | null): void {
    const owner = OWNER[this.kindInput.value as DomainKind];
    this.ownerRow.hidden = !owner;
    this.ownerInput.replaceChildren(new Option("none", ""));
    if (!owner) return;
    this.ownerLabel.textContent = owner.label;
    const candidates = [...this.nodes.values()]
      .filter((n) => n.kind === owner.kind && !this.isInside(n, this.selected))
      .sort((a, b) => a.name.localeCompare(b.name));
    for (const node of candidates) {
      // Equal names are allowed, so the id tells them apart.
      const unique = candidates.every((n) => n === node || n.name !== node.name);
      this.ownerInput.append(new Option(unique ? node.name : `${node.name} (${node.id.slice(0, 8)})`, node.id));
    }
    this.ownerInput.value = selected ?? "";
  }

  /** Whether `node` is the node `id` or below it. Such a domain cannot become its parent. */
  private isInside(node: DomainNode, id: string | null): boolean {
    for (let at: DomainNode | undefined = node; at; at = at.parentId ? this.nodes.get(at.parentId) : undefined) {
      if (at.id === id) return true;
    }
    return false;
  }

  private current(): DomainNodeInput {
    return {
      kind: this.kindInput.value as DomainKind,
      name: this.nameInput.value.trim(),
      description: this.descriptionInput.value.trim(),
      parentId: this.ownerInput.value || null,
    };
  }

  private updateValidity(): void {
    const { name, description } = this.current();
    this.saveButton.disabled = !name || !description;
  }

  private async save(): Promise<void> {
    const input = this.current();
    if (!input.name || !input.description) return;
    const id = this.selected;
    const saved = await this.send(async (token) => {
      if (id === null) return createDomainNode(token, input);
      await replaceDomainNode(token, id, input);
      return id;
    });
    if (saved === undefined) return;

    const node = { id: saved, ...input };
    this.nodes.set(node.id, node);
    this.edges = edgesOf(this.nodes, this.relations);
    this.draw(node);
    this.openForm(node);
    this.setMessage("Saved.");
    this.changed();
  }

  /** Ends connecting and closes the panel of a line. The caller decides what is shown instead. */
  private closeRelation(): void {
    this.connecting = false;
    this.selectedEdge = null;
    this.relationPanel.hidden = true;
    this.relationFields.replaceChildren();
    this.cy?.elements().removeClass("blocked target");
  }

  private openRelation(title: string, ...content: HTMLElement[]): void {
    this.relationTitle.textContent = title;
    this.relationFields.replaceChildren(...content);
    this.relationPanel.hidden = false;
    this.form.hidden = true;
    this.placeholder.hidden = true;
    this.info.replaceChildren();
    this.setMessage("");
  }

  /** Escape ends connecting, Delete removes the selected line. */
  private onKey(event: KeyboardEvent): void {
    // The listener is on the document, so it also runs on other pages and while this one is loading.
    if (this.busy || event.repeat || this.container.offsetParent === null || this.container.closest("[inert]")) return;
    if (event.key === "Escape" && this.connecting) {
      this.cancelConnect();
    } else if ((event.key === "Delete" || event.key === "Backspace") && this.selectedEdge !== null) {
      if (event.target instanceof HTMLInputElement || event.target instanceof HTMLTextAreaElement) return;
      event.preventDefault();
      void this.removeRelation();
    }
  }

  /** Whether a relation from source to target can be added. An existing one is changed through its line. */
  private canConnect(source: DomainNode, target: DomainNode): boolean {
    const type = relationType(source, target);
    if (!type) return false;
    const exists = (from: DomainNode, to: DomainNode) => this.relations.some((r) => r.sourceId === from.id && r.targetId === to.id);
    return !exists(source, target) && !(type === "associations" && exists(target, source));
  }

  /** Waits for a click on a target; only the allowed ones stay bright. */
  private startConnect(): void {
    const source = this.selected === null ? undefined : this.nodes.get(this.selected);
    if (!source || !this.cy || !this.confirmDiscard()) return;
    // Discarding changes closes the form; this also resets it for a cancel.
    this.openForm(source);
    const targets = this.cy.nodes().filter((n) => this.canConnect(source, this.nodes.get(n.id())!));
    if (targets.empty()) {
      this.setMessage("There is no node that this one can be connected to.", true);
      return;
    }
    this.saved = null;
    this.connecting = true;
    targets.addClass("target");
    this.cy.elements().not(targets).not(this.cy.getElementById(source.id)).addClass("blocked");
    this.openRelation(
      `Connect "${source.name}"`,
      paragraph("Click the target on the canvas. Only the bright nodes can be connected. Escape cancels.", "muted"),
      this.actions(this.button("Cancel", () => this.cancelConnect())),
    );
  }

  private cancelConnect(): void {
    const source = this.selected === null ? undefined : this.nodes.get(this.selected);
    if (source) this.openForm(source);
  }

  /** Connects to the clicked node, after asking for the access or cardinality if the relation has one. */
  private pickTarget(target: DomainNode): void {
    const source = this.selected === null ? undefined : this.nodes.get(this.selected);
    if (this.busy || !source || !this.canConnect(source, target)) return;
    const relation: DomainRelation = { sourceId: source.id, targetId: target.id, type: relationType(source, target)! };
    const detail = DETAILS[relation.type];
    if (!detail) {
      void this.connect(relation);
      return;
    }
    const choices = detail.values.map((value) => this.button(value, () => void this.connect({ ...relation, [detail.key]: value })));
    this.openRelation(
      `Connect "${source.name}"`,
      field("To", this.describe(target.id)),
      element("div", detail.label, "label"),
      this.actions(...choices),
      this.actions(this.button("Cancel", () => this.cancelConnect())),
    );
    choices[0].focus();
  }

  private async connect(relation: DomainRelation): Promise<void> {
    if (!(await this.putRelation(relation))) return;
    this.cy?.add(edgeElement(relationEdge(relation)));
    // Back to the source, ready to connect it to the next node.
    this.cancelConnect();
    this.setMessage("Relation saved.");
    this.changed();
  }

  /** Saves a new or changed relation, and keeps it if that worked. */
  private async putRelation(relation: DomainRelation): Promise<boolean> {
    const done = await this.send(async (token) => {
      await putDomainRelation(token, relation);
      return true;
    });
    if (!done) return false;
    const others = this.relations.filter((r) => r.sourceId !== relation.sourceId || r.targetId !== relation.targetId);
    this.relations = [...others, relation];
    this.edges = edgesOf(this.nodes, this.relations);
    return true;
  }

  private selectEdge(id: string): void {
    const edge = this.edges.find((e) => edgeId(e) === id);
    if (!edge || this.connecting || id === this.selectedEdge || !this.confirmDiscard()) return;
    this.clearSelection();
    this.selectedEdge = id;
    this.showRelation(edge);
    this.syncSelection();
  }

  /** The stored relation of the selected line; undefined for the line of an owner. */
  private selectedRelation(): DomainRelation | undefined {
    return this.relations.find((r) => edgeId(relationEdge(r)) === this.selectedEdge);
  }

  private showRelation(edge: Edge): void {
    const content = [field("From", this.describe(edge.source)), field("Type", edge.type), field("To", this.describe(edge.target))];
    const relation = this.selectedRelation();
    if (!relation) {
      const owned = this.nodes.get(edge.target);
      content.push(paragraph(`To change or remove this line, select "${owned?.name}" and choose another owner or parent.`, "muted"));
      this.openRelation("Relation", ...content);
      return;
    }

    const detail = DETAILS[relation.type];
    if (detail) {
      const input = element("select");
      for (const value of detail.values) input.append(new Option(value, value));
      input.value = relation[detail.key] ?? "";
      input.addEventListener("change", () => void this.changeRelation({ ...relation, [detail.key]: input.value }, edge));
      const label = element("label");
      label.append(element("span", detail.label, "label"), input);
      content.push(label);
    }
    const source = this.nodes.get(edge.source);
    if (source && this.outsideTargets(source).some((n) => n.id === edge.target)) {
      content.push(paragraph("⚠ The target is not in the context of the operation.", "warning"));
    }
    const remove = this.button("Remove", () => void this.removeRelation());
    remove.classList.add("danger");
    content.push(this.actions(remove));
    this.openRelation("Relation", ...content);
  }

  private async changeRelation(relation: DomainRelation, before: Edge): Promise<void> {
    const saved = await this.putRelation(relation);
    const edge = saved ? relationEdge(relation) : before;
    const message = saved ? "Saved." : (this.message.textContent ?? "");
    // Drawn again also after an error, so that the list shows the saved value.
    this.showRelation(edge);
    this.setMessage(message, !saved);
    if (!saved) return;
    this.cy?.getElementById(edgeId(edge)).data("label", edge.label);
    this.changed();
  }

  private async removeRelation(): Promise<void> {
    const relation = this.selectedRelation();
    if (!relation || this.busy) return;
    const { sourceId, targetId } = relation;
    const question = `Remove the relation "${relationLabel(relation)}" from ${this.describe(sourceId)} to ${this.describe(targetId)}?`;
    if (!window.confirm(question)) return;
    const removed = await this.send(async (token) => {
      await deleteDomainRelation(token, sourceId, targetId);
      return true;
    });
    if (!removed) return;

    this.relations = this.relations.filter((r) => r !== relation);
    this.edges = edgesOf(this.nodes, this.relations);
    this.cy?.getElementById(edgeId(relationEdge(relation))).remove();
    this.clearSelection();
    this.changed();
  }

  /** Removes a code link. The form keeps its input, also unsaved changes. */
  private async unlink(link: DomainCodeLink): Promise<void> {
    const question = `Remove the link from ${link.type} "${this.linkTarget(link)}"? The ${link.type} itself stays.`;
    if (this.busy || !window.confirm(question)) return;
    const removed = await this.send(async (token) => {
      await unlinkDomain(token, link);
      return true;
    });
    if (!removed) return;
    this.links = this.links.filter((l) => l !== link);
    this.showInfo(this.nodes.get(link.nodeId) ?? null);
    this.setMessage("Link removed.");
  }

  private linkTarget(link: DomainCodeLink): string {
    return link.type === "unit" ? (this.units.get(link.targetId) ?? link.targetId) : link.targetId;
  }

  private linksOf(node: DomainNode): DomainCodeLink[] {
    return this.links.filter((l) => l.nodeId === node.id);
  }

  /** The targets of an operation that are not in its context. A detached operation has no context to compare with. */
  private outsideTargets(node: DomainNode): DomainNode[] {
    if (node.kind !== "operation" || node.parentId === null) return [];
    const inside = new Set(this.relations.filter((r) => r.type === "contains" && r.sourceId === node.parentId).map((r) => r.targetId));
    return this.relations
      .filter((r) => r.type === "targets" && r.sourceId === node.id && !inside.has(r.targetId))
      .map((r) => this.nodes.get(r.targetId))
      .filter((n) => n !== undefined);
  }

  private labelOf(node: DomainNode): string {
    return (this.outsideTargets(node).length > 0 ? "⚠ " : "") + shorten(node.name);
  }

  private describe(id: string): string {
    const node = this.nodes.get(id);
    return node ? `${node.name} (${KIND_LABELS[node.kind]})` : id;
  }

  private button(text: string, onClick: () => void): HTMLButtonElement {
    const button = element("button", text);
    button.type = "button";
    button.addEventListener("click", onClick);
    return button;
  }

  private actions(...buttons: HTMLElement[]): HTMLElement {
    const row = element("div", undefined, "node-form-actions");
    row.append(...buttons);
    return row;
  }

  private async remove(): Promise<void> {
    const node = this.selected === null ? undefined : this.nodes.get(this.selected);
    if (!node || this.busy || !window.confirm(this.deleteQuestion(node))) return;
    const removed = await this.send(async (token) => {
      await deleteDomainNode(token, node.id);
      return true;
    });
    if (!removed) return;

    this.nodes.delete(node.id);
    this.relations = this.relations.filter((r) => r.sourceId !== node.id && r.targetId !== node.id);
    this.links = this.links.filter((l) => l.nodeId !== node.id);
    for (const owned of this.ownedBy(node)) {
      const detached = { ...owned, parentId: null };
      this.nodes.set(owned.id, detached);
      this.cy?.getElementById(owned.id).classes(nodeClasses(detached));
    }
    this.edges = edgesOf(this.nodes, this.relations);
    // The lines of the node go with it.
    this.cy?.getElementById(node.id).remove();
    this.clearSelection();
    this.changed();
  }

  private ownedBy(node: DomainNode): DomainNode[] {
    return [...this.nodes.values()].filter((n) => n.parentId === node.id);
  }

  private deleteQuestion(node: DomainNode): string {
    const owned = this.ownedBy(node);
    // The lines to owned nodes are named below instead.
    const lost = this.edges.filter((e) => (e.source === node.id || e.target === node.id) && !(e.owner && e.source === node.id));
    const lines = [`Delete ${KIND_LABELS[node.kind].toLowerCase()} "${node.name}"?`, `${count(lost.length, "relation")} will be lost.`];
    if (owned.length > 0) {
      const names = owned.slice(0, 10).map((n) => `${n.name} (${KIND_LABELS[n.kind]})`);
      if (owned.length > names.length) names.push(`and ${owned.length - names.length} more`);
      lines.push(`${count(owned.length, "node")} will stay without an owner: ${names.join(", ")}.`);
    }
    const links = this.linksOf(node).length;
    if (links > 0) lines.push(`${count(links, "code link")} will be lost. The linked units and files stay.`);
    return lines.join("\n\n");
  }

  /** Runs one request with the form locked. Returns undefined if it failed; the error is shown and the input kept. */
  private async send<T>(action: (token: string) => Promise<T>): Promise<T | undefined> {
    const token = this.token();
    if (!token || this.busy) return undefined;
    this.busy = this.fields.disabled = this.relationFields.disabled = true;
    this.setMessage("Saving…");
    try {
      return await action(token);
    } catch (error) {
      if (error instanceof UnauthorizedError) this.onError(error);
      this.setMessage((error as Error).message, true);
      return undefined;
    } finally {
      this.busy = this.fields.disabled = this.relationFields.disabled = false;
    }
  }

  private changed(): void {
    // A change of a node or relation can put targets of other operations in or out of their context.
    for (const node of this.nodes.values()) {
      if (node.kind === "operation") this.cy?.getElementById(node.id).data("label", this.labelOf(node));
    }
    this.empty.hidden = this.nodes.size > 0;
    this.onChange();
  }

  /** Adds or updates one node and the line from its owner, without a new layout. */
  private draw(node: DomainNode): void {
    if (!this.cy) return;
    const existing = this.cy.getElementById(node.id);
    if (existing.empty()) {
      this.place(this.cy.add(nodeElement(node, this.labelOf(node))), node.parentId);
    } else {
      existing.data("label", this.labelOf(node));
      existing.classes(nodeClasses(node));
    }

    const line = this.cy.edges(".owner").filter((e) => e.target().id() === node.id);
    const edge = ownerEdge(node);
    // An unchanged line keeps its route.
    if (edge && line.nonempty() && line.first().data("source") === edge.source) return;
    line.remove();
    if (edge) this.cy.add(edgeElement(edge));
  }

  /** Puts a new node right of its owner, or in the center of the view, at the nearest free height. */
  private place(added: cytoscape.NodeSingular, ownerId: string | null): void {
    const cy = added.cy();
    const view = cy.extent();
    const start = { x: (view.x1 + view.x2) / 2, y: (view.y1 + view.y2) / 2 };
    const { w, h } = added.boundingBox();
    const owner = ownerId ? cy.getElementById(ownerId) : cy.collection();
    if (owner.nonempty()) {
      const box = owner.boundingBox();
      start.x = box.x2 + OWNER_GAP + w / 2;
      start.y = (box.y1 + box.y2) / 2;
    }

    const boxes = cy.nodes().not(added).map((n) => n.boundingBox());
    const isFree = (y: number) =>
      boxes.every(
        (b) =>
          b.x2 + NODE_GAP < start.x - w / 2 || b.x1 - NODE_GAP > start.x + w / 2 || b.y2 + NODE_GAP < y - h / 2 || b.y1 - NODE_GAP > y + h / 2,
      );
    // 0, +1, -1, +2, -2, … steps; every node can block only a few of them, so this ends.
    let y = start.y;
    for (let i = 1; !isFree(y); i++) {
      y = start.y + (i % 2 ? 1 : -1) * Math.ceil(i / 2) * (h / 2 + NODE_GAP);
    }
    added.position({ x: start.x, y });

    const box = added.boundingBox();
    if (box.x1 < view.x1 || box.x2 > view.x2 || box.y1 < view.y1 || box.y2 > view.y2) cy.center(added);
  }

  /** Shows what the form does not: warnings, the relations in both directions, the code links and the id. */
  private showInfo(node: DomainNode | null): void {
    if (!node) {
      this.info.replaceChildren();
      return;
    }
    const outgoing = this.edges.filter((e) => e.source === node.id).map((e) => `→ ${e.label} → ${this.describe(e.target)}`);
    // A relation of the node to itself is already in `outgoing`.
    const incoming = this.edges.filter((e) => e.target === node.id && e.source !== node.id).map((e) => `← ${e.label} ← ${this.describe(e.source)}`);
    const warnings = this.outsideTargets(node).map((n) =>
      paragraph(`⚠ The target ${this.describe(n.id)} is not in the context of this operation.`, "warning"),
    );
    this.info.replaceChildren(
      ...warnings,
      list(`Relations (${outgoing.length + incoming.length})`, [...outgoing, ...incoming]),
      this.linkList(this.linksOf(node)),
      field("Id", node.id),
    );
  }

  private linkList(links: DomainCodeLink[]): HTMLElement {
    const texts = links.map((l) => `${l.type} ${this.linkTarget(l)}, ${l.relation}: ${l.summary}`);
    const wrap = list(`Code links (${links.length})`, texts);
    wrap.querySelectorAll("li").forEach((item, i) => {
      const button = this.button("Remove link", () => void this.unlink(links[i]));
      button.setAttribute("aria-label", `Remove link from ${links[i].type} ${this.linkTarget(links[i])}`);
      item.className = "code-link";
      item.append(button);
    });
    return wrap;
  }

  private setMessage(text: string, isError = false): void {
    this.message.textContent = text;
    this.message.className = isError ? "error" : "muted";
  }
}
