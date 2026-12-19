import "./style.css";

import { fetchGraph } from "./api";
import { GraphView } from "./graph";
import { SkillsView } from "./skills";
import { TasksView } from "./tasks";

const $ = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;

const view = $<HTMLDivElement>("view");
const statusLabel = $<HTMLSpanElement>("status");
const filterInput = $<HTMLInputElement>("filter");
const refreshButton = $<HTMLButtonElement>("refresh");
const pageNav = $<HTMLElement>("pages");
const pageButtons = [...pageNav.querySelectorAll<HTMLButtonElement>("button")];

type Page = "graph" | "skills" | "tasks";
const pages: Record<Page, HTMLElement> = { graph: $("graph-page"), skills: $("skills-page"), tasks: $("tasks-page") };
let page: Page = "graph";

const graphView = new GraphView($("cy"), $("details"));
const skillsView = new SkillsView(handleError);
const tasksView = new TasksView(handleError);

function handleError(error: unknown): void {
  statusLabel.textContent = `Error: ${(error as Error).message}`;
}

function showView(): void {
  view.hidden = pageNav.hidden = false;
  showPage(page);
}

/** Shows one page and marks its button. The filter only applies to the graph. */
function showPage(next: Page): void {
  page = next;
  for (const [name, element] of Object.entries(pages)) element.hidden = name !== page;
  for (const button of pageButtons) {
    if (button.dataset.page === page) button.setAttribute("aria-current", "page");
    else button.removeAttribute("aria-current");
  }
  filterInput.hidden = page !== "graph";
}

async function loadSkills(): Promise<void> {
  statusLabel.textContent = "Loading…";
  await skillsView.load();
  if (statusLabel.textContent === "Loading…") {
    statusLabel.textContent = `${skillsView.count} skills`;
  }
}

async function loadTasks(): Promise<void> {
  statusLabel.textContent = "Loading…";
  await tasksView.load();
  // The columns show the counts.
  if (statusLabel.textContent === "Loading…") statusLabel.textContent = "";
}

/** Loads the data of the current page. */
async function loadPage(): Promise<void> {
  if (page === "graph") await load();
  else if (page === "skills") await loadSkills();
  else await loadTasks();
}

/** Loads the graph, and then the current page if it is another one. */
async function load(): Promise<void> {
  statusLabel.textContent = "Loading…";
  try {
    const graph = await fetchGraph();
    showView();
    const fileCount = graph.units.reduce((n, u) => n + u.files.length, 0) + graph.files.length + graph.unlinkedFiles.length;
    statusLabel.textContent = `${graph.units.length} units · ${fileCount} file links · ${graph.fileRelations.length} relations`;
    graphView.render(graph);
    graphView.highlight(filterInput.value);
    if (page !== "graph") await loadPage();
  } catch (error) {
    handleError(error);
  }
}

refreshButton.addEventListener("click", () => void (view.hidden ? load() : loadPage()));

for (const button of pageButtons) {
  button.addEventListener("click", () => {
    showPage(button.dataset.page as Page);
    void loadPage();
  });
}

filterInput.addEventListener("input", () => graphView.highlight(filterInput.value));

void load();
