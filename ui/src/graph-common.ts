import cytoscape from "cytoscape";
import elk from "cytoscape-elk";

cytoscape.use(elk);

// Shared by the pages that draw a graph (graph.ts, domain.ts): layout, common styles, canvas and DOM helpers.

export interface StyleRule {
  selector: string;
  style: Record<string, unknown>;
}

/** Layered layout; ELK minimizes edge crossings between layers. */
export const ELK_OPTIONS = {
  algorithm: "layered",
  "elk.direction": "RIGHT",
  "elk.edgeRouting": "POLYLINE",
  "elk.layered.crossingMinimization.strategy": "LAYER_SWEEP",
  "elk.layered.crossingMinimization.greedySwitch.type": "TWO_SIDED",
  "elk.layered.nodePlacement.strategy": "NETWORK_SIMPLEX",
  "elk.spacing.nodeNode": 20,
  "elk.layered.spacing.nodeNodeBetweenLayers": 70,
  "elk.separateConnectedComponents": true,
};

export const LAYOUT = {
  name: "elk",
  fit: true,
  padding: 30,
  nodeDimensionsIncludeLabels: true,
  elk: ELK_OPTIONS,
};

/** Nodes and edges of any kind. Comes first, so that a view can override it. */
export const BASE_STYLE: StyleRule[] = [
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
  {
    selector: "edge",
    style: { width: 1.2, "curve-style": "bezier", "target-arrow-shape": "triangle", "arrow-scale": 0.8 },
  },
];

/** Filter and selection. Comes last, so that it wins over the styles of a view. */
export const FOCUS_STYLE: StyleRule[] = [
  { selector: ".dim", style: { opacity: 0.15 } },
  { selector: "node.match", style: { "border-width": 3, "border-color": "#d1242f" } },
  { selector: "node:selected", style: { "border-width": 3, "border-color": "#0969da" } },
  { selector: "edge.focus", style: { width: 2.5, label: "data(label)", "font-size": 10, "text-rotation": "autorotate", "text-background-color": "#ffffff", "text-background-opacity": 1 } },
];

/** Draws the elements; `select` gets the id of a tapped node, `clear` is called for a tap on the background. */
export function createCanvas(
  container: HTMLElement,
  elements: cytoscape.ElementDefinition[],
  style: StyleRule[],
  layout: object,
  on: { select: (key: string) => void; clear: () => void },
): cytoscape.Core {
  const cy = cytoscape({
    container,
    elements,
    layout: layout as cytoscape.LayoutOptions,
    minZoom: 0.05,
    maxZoom: 3,
    autoungrabify: false,
    boxSelectionEnabled: false,
    style: style as unknown as cytoscape.CytoscapeOptions["style"],
  });
  cy.on("tap", "node", (event) => on.select(event.target.id()));
  cy.on("tap", (event) => {
    if (event.target === cy) on.clear();
  });
  return cy;
}

/** Marks the nodes whose search text (lower case) contains `text` and dims the rest. */
export function highlightNodes(cy: cytoscape.Core, text: string, searchText: (key: string) => string): void {
  const needle = text.trim().toLowerCase();
  cy.elements().removeClass("dim match");
  if (!needle) return;
  const matches = cy.nodes().filter((node) => searchText(node.id()).includes(needle));
  cy.elements().not(matches).not(matches.connectedEdges()).addClass("dim");
  matches.addClass("match");
}

/** Emphasizes the edges of one node only. */
export function focusEdges(cy: cytoscape.Core, key: string): void {
  cy.edges().removeClass("focus");
  cy.getElementById(key).connectedEdges().addClass("focus");
}

export const shorten = (text: string, max = 48) => (text.length > max ? `${text.slice(0, max - 1)}…` : text);

// Small DOM helpers. Text is always set through textContent, never parsed as HTML.
export function element<K extends keyof HTMLElementTagNameMap>(tag: K, text?: string, className?: string): HTMLElementTagNameMap[K] {
  const el = document.createElement(tag);
  if (text !== undefined) el.textContent = text;
  if (className) el.className = className;
  return el;
}

export function paragraph(text: string, className?: string): HTMLElement {
  return element("p", text, className);
}

export function heading(text: string): HTMLElement {
  return element("h2", text);
}

export function field(label: string, value: string): HTMLElement {
  const wrap = element("div", undefined, "field");
  wrap.append(element("div", label, "label"), element("div", value || "—", value ? "value" : "value muted"));
  return wrap;
}

export function list(label: string, items: string[]): HTMLElement {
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
