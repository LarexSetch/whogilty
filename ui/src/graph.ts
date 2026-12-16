import type cytoscape from "cytoscape";

import type { DocInfo, FileInfo, Graph, UnitView } from "./api";
import { BASE_STYLE, createCanvas, field, focusEdges, FOCUS_STYLE, heading, highlightNodes, LAYOUT, list, paragraph, shorten } from "./graph-common";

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

const STYLE = [
  ...BASE_STYLE,
  { selector: "node.unit", style: { shape: "round-rectangle", "background-color": "#dbe7ff", "border-color": "#3d6fd8", "font-weight": "bold" } },
  { selector: "node.file", style: { shape: "rectangle", "background-color": "#e3f4e8", "border-color": "#2f8f4e" } },
  { selector: "node.file.related", style: { "background-color": "#fff4d6", "border-color": "#c08a00" } },
  { selector: "node.doc", style: { shape: "tag", "background-color": "#f1e6fb", "border-color": "#8250df" } },
  { selector: "node.unlinked", style: { "background-color": "#f0f0f0", "border-color": "#8c959f", "border-style": "dashed" } },
  { selector: "edge.contains", style: { "line-color": "#9db6ea", "target-arrow-color": "#9db6ea", "line-style": "dashed" } },
  { selector: "edge.relates", style: { "line-color": "#6e7781", "target-arrow-color": "#6e7781" } },
  { selector: "edge.involve", style: { width: 2.5, "line-color": "#3d6fd8", "target-arrow-color": "#3d6fd8", label: "data(label)", "font-size": 9, color: "#3d6fd8", "text-rotation": "autorotate", "text-background-color": "#ffffff", "text-background-opacity": 1 } },
  ...FOCUS_STYLE,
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

    this.cy = createCanvas(this.container, elements, STYLE, LAYOUT, {
      select: (key) => this.select(key),
      clear: () => this.clearSelection(),
    });
    this.clearSelection();
  }

  /** Dims everything that does not match `text` (path, description, responsibility, summary). */
  highlight(text: string): void {
    if (this.cy) highlightNodes(this.cy, text, (key) => this.searchText(key));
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
    focusEdges(cy, key);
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
      out.push(...noContext(unit));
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
      out.push(...noContext(file));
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

/** A note on a unit or file without code links; nothing for the others. */
function noContext(item: UnitView | FileInfo): HTMLElement[] {
  return item.no_context ? [field("Domain", "Not linked to the domain (no_context)")] : [];
}

function stateLabel(state: State): string {
  return { contained: "in a unit", related: "reached by relation", unlinked: "unlinked" }[state];
}
