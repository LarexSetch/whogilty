import cytoscape from "cytoscape";
import elk from "cytoscape-elk";

import type { DocInfo, FileInfo, Graph, UnitView } from "./api";

cytoscape.use(elk);

type Kind = "unit" | "file" | "doc";
/** contained: in a unit; related: reaches a unit through relations; unlinked: reaches no unit. */
type State = "contained" | "related" | "unlinked";

interface NodeInfo {
  kind: Kind;
  state: State;
  unit?: UnitView;
  file?: FileInfo;
  doc?: DocInfo;
}

const nodeId = (kind: Kind, id: string) => `${kind}:${id}`;

const basename = (path: string) => path.split("/").pop() || path;

const shorten = (text: string, max = 48) => (text.length > max ? `${text.slice(0, max - 1)}…` : text);

/** Layered layout; ELK minimizes edge crossings between layers. */
const LAYOUT = {
  name: "elk",
  fit: true,
  padding: 30,
  nodeDimensionsIncludeLabels: true,
  elk: {
    algorithm: "layered",
    "elk.direction": "RIGHT",
    "elk.edgeRouting": "POLYLINE",
    "elk.layered.crossingMinimization.strategy": "LAYER_SWEEP",
    "elk.layered.crossingMinimization.greedySwitch.type": "TWO_SIDED",
    "elk.layered.nodePlacement.strategy": "NETWORK_SIMPLEX",
    "elk.spacing.nodeNode": 20,
    "elk.layered.spacing.nodeNodeBetweenLayers": 70,
    "elk.separateConnectedComponents": true,
  },
} as unknown as cytoscape.LayoutOptions;

const STYLE = [
  {
    selector: "node",
    style: {
      label: "data(label)",
      "font-size": 11,
      "text-valign": "center",
      "text-halign": "center",
      "text-wrap": "wrap",
      "text-max-width": "140px",
      width: "label",
      height: "label",
      "padding-left": "8px",
      "padding-right": "8px",
      "padding-top": "5px",
      "padding-bottom": "5px",
      "border-width": 1,
      color: "#1f2328",
    },
  },
  { selector: "node.unit", style: { shape: "round-rectangle", "background-color": "#dbe7ff", "border-color": "#3d6fd8", "font-weight": "bold" } },
  { selector: "node.file", style: { shape: "rectangle", "background-color": "#e3f4e8", "border-color": "#2f8f4e" } },
  { selector: "node.file.related", style: { "background-color": "#fff4d6", "border-color": "#c08a00" } },
  { selector: "node.doc", style: { shape: "tag", "background-color": "#f1e6fb", "border-color": "#8250df" } },
  { selector: "node.unlinked", style: { "background-color": "#f0f0f0", "border-color": "#8c959f", "border-style": "dashed" } },
  {
    selector: "edge",
    style: { width: 1.2, "curve-style": "bezier", "target-arrow-shape": "triangle", "arrow-scale": 0.8 },
  },
  { selector: "edge.contains", style: { "line-color": "#9db6ea", "target-arrow-color": "#9db6ea", "line-style": "dashed" } },
  { selector: "edge.relates", style: { "line-color": "#6e7781", "target-arrow-color": "#6e7781" } },
  { selector: "edge.involve", style: { width: 2.5, "line-color": "#3d6fd8", "target-arrow-color": "#3d6fd8", label: "data(label)", "font-size": 9, color: "#3d6fd8", "text-rotation": "autorotate", "text-background-color": "#ffffff", "text-background-opacity": 1 } },
  { selector: ".dim", style: { opacity: 0.15 } },
  { selector: "node.match", style: { "border-width": 3, "border-color": "#d1242f" } },
  { selector: "node:selected", style: { "border-width": 3, "border-color": "#0969da" } },
  { selector: "edge.focus", style: { width: 2.5, label: "data(label)", "font-size": 10, "text-rotation": "autorotate", "text-background-color": "#ffffff", "text-background-opacity": 1 } },
];

export class GraphView {
  private cy: cytoscape.Core | null = null;
  private info = new Map<string, NodeInfo>();
  private graph: Graph | null = null;

  constructor(
    private readonly container: HTMLElement,
    private readonly details: HTMLElement,
  ) {}

  render(graph: Graph): void {
    this.graph = graph;
    this.info.clear();
    this.cy?.destroy();

    const elements: cytoscape.ElementDefinition[] = [];
    const addNode = (kind: Kind, id: string, label: string, info: NodeInfo) => {
      const key = nodeId(kind, id);
      if (this.info.has(key)) return;
      this.info.set(key, info);
      elements.push({ group: "nodes", data: { id: key, label }, classes: `${kind} ${info.state}` });
    };
    const addEdge = (source: string, target: string, kind: "contains" | "relates" | "involve", label = "") => {
      elements.push({
        group: "edges",
        data: { id: `${kind}:${source}->${target}`, source, target, label },
        classes: kind,
      });
    };

    for (const unit of graph.units) {
      addNode("unit", unit.id, shorten(unit.description), { kind: "unit", state: "contained", unit });
      for (const file of unit.files) {
        addNode("file", file.id, basename(file.id), { kind: "file", state: "contained", file });
        addEdge(nodeId("unit", unit.id), nodeId("file", file.id), "contains");
      }
      for (const doc of unit.docs) {
        addNode("doc", doc.id, basename(doc.id), { kind: "doc", state: "contained", doc });
        addEdge(nodeId("unit", unit.id), nodeId("doc", doc.id), "contains");
      }
    }
    for (const file of graph.files) {
      addNode("file", file.id, basename(file.id), { kind: "file", state: "related", file });
    }
    for (const file of graph.unlinkedFiles) {
      addNode("file", file.id, basename(file.id), { kind: "file", state: "unlinked", file });
    }
    for (const doc of graph.unlinkedDocs) {
      addNode("doc", doc.id, basename(doc.id), { kind: "doc", state: "unlinked", doc });
    }
    for (const rel of graph.fileRelations) {
      addEdge(nodeId("file", rel.sourceFileId), nodeId("file", rel.targetFileId), "relates", rel.summary);
    }
    // Unit hierarchy: a line Unit -involve-> child unit (no nested blocks).
    for (const unit of graph.units) {
      if (unit.parentId && this.info.has(nodeId("unit", unit.parentId))) {
        addEdge(nodeId("unit", unit.parentId), nodeId("unit", unit.id), "involve", "involve");
      }
    }

    this.cy = cytoscape({
      container: this.container,
      elements,
      layout: LAYOUT,
      minZoom: 0.05,
      maxZoom: 3,
      autoungrabify: false,
      boxSelectionEnabled: false,
      style: STYLE as unknown as cytoscape.CytoscapeOptions["style"],
    });

    this.cy.on("tap", "node", (event) => this.select(event.target.id()));
    this.cy.on("tap", (event) => {
      if (event.target === this.cy) this.clearSelection();
    });
    this.clearSelection();
  }

  /** Dims everything that does not match `text` (path, description, responsibility, summary). */
  highlight(text: string): void {
    const cy = this.cy;
    if (!cy) return;
    const needle = text.trim().toLowerCase();
    cy.elements().removeClass("dim match");
    if (!needle) return;
    const matches = cy.nodes().filter((node) => this.searchText(node.id()).includes(needle));
    cy.elements().not(matches).not(matches.connectedEdges()).addClass("dim");
    matches.addClass("match");
  }

  private searchText(key: string): string {
    const info = this.info.get(key);
    if (!info) return "";
    const parts = [
      info.unit?.description,
      info.unit?.bound,
      info.file?.id,
      info.file?.responsibility,
      info.file?.bound,
      info.doc?.id,
      info.doc?.summary,
    ];
    return parts.filter(Boolean).join("\n").toLowerCase();
  }

  private select(key: string): void {
    const cy = this.cy;
    const info = this.info.get(key);
    if (!cy || !info) return;
    cy.edges().removeClass("focus");
    cy.getElementById(key).connectedEdges().addClass("focus");
    this.showDetails(info);
  }

  private clearSelection(): void {
    this.cy?.edges().removeClass("focus");
    this.details.replaceChildren(paragraph("Select a node to see its details.", "muted"));
  }

  private showDetails(info: NodeInfo): void {
    const graph = this.graph;
    const out: HTMLElement[] = [];
    if (info.unit) {
      const unit = info.unit;
      out.push(heading("Unit"), field("Description", unit.description), field("Bound", unit.bound), field("Id", unit.id));
      if (graph) {
        const parent = graph.units.find((u) => u.id === unit.parentId);
        const childs = graph.units.filter((u) => u.parentId === unit.id).map((u) => u.description);
        out.push(field("Parent", parent?.description ?? ""), list(`Childs (${childs.length})`, childs));
      }
      out.push(list(`Files (${unit.files.length})`, unit.files.map((f) => f.id)));
      out.push(list(`Docs (${unit.docs.length})`, unit.docs.map((d) => d.id)));
    }
    if (info.file && graph) {
      const file = info.file;
      const units = graph.units.filter((u) => u.files.some((f) => f.id === file.id)).map((u) => u.description);
      const outgoing = graph.fileRelations
        .filter((r) => r.sourceFileId === file.id)
        .map((r) => `→ ${r.targetFileId}: ${r.summary}`);
      const incoming = graph.fileRelations
        .filter((r) => r.targetFileId === file.id)
        .map((r) => `← ${r.sourceFileId}: ${r.summary}`);
      out.push(heading(`File (${stateLabel(info.state)})`), field("Path", file.id));
      out.push(field("Responsibility", file.responsibility), field("Bound", file.bound));
      out.push(list("Units", units), list("Relations", [...outgoing, ...incoming]));
    }
    if (info.doc && graph) {
      const doc = info.doc;
      const units = graph.units.filter((u) => u.docs.some((d) => d.id === doc.id)).map((u) => u.description);
      out.push(heading(`Doc (${stateLabel(info.state)})`), field("Path", doc.id), field("Summary", doc.summary));
      out.push(list("Units", units));
    }
    this.details.replaceChildren(...out);
  }
}

function stateLabel(state: State): string {
  return { contained: "in a unit", related: "reached by relation", unlinked: "unlinked" }[state];
}

// Small DOM helpers. Text is always set through textContent, never parsed as HTML.
function element<K extends keyof HTMLElementTagNameMap>(tag: K, text?: string, className?: string): HTMLElementTagNameMap[K] {
  const el = document.createElement(tag);
  if (text !== undefined) el.textContent = text;
  if (className) el.className = className;
  return el;
}

function paragraph(text: string, className?: string): HTMLElement {
  return element("p", text, className);
}

function heading(text: string): HTMLElement {
  return element("h2", text);
}

function field(label: string, value: string): HTMLElement {
  const wrap = element("div", undefined, "field");
  wrap.append(element("div", label, "label"), element("div", value || "—", value ? "value" : "value muted"));
  return wrap;
}

function list(label: string, items: string[]): HTMLElement {
  const wrap = element("div", undefined, "field");
  wrap.append(element("div", label, "label"));
  if (items.length === 0) {
    wrap.append(element("div", "—", "value muted"));
  } else {
    const ul = element("ul");
    for (const item of items) ul.append(element("li", item));
    wrap.append(ul);
  }
  return wrap;
}
