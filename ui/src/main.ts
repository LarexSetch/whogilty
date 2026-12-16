import "./style.css";

import { fetchDomainGraph, fetchGraph, UnauthorizedError } from "./api";
import { DomainView } from "./domain";
import { GraphView } from "./graph";
import { SkillsView } from "./skills";

const TOKEN_KEY = "whogilty.token";

const $ = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;

const loginForm = $<HTMLFormElement>("login");
const tokenInput = $<HTMLInputElement>("token");
const loginError = $<HTMLParagraphElement>("login-error");
const view = $<HTMLDivElement>("view");
const projectLabel = $<HTMLSpanElement>("project");
const statusLabel = $<HTMLSpanElement>("status");
const filterInput = $<HTMLInputElement>("filter");
const refreshButton = $<HTMLButtonElement>("refresh");
const logoutButton = $<HTMLButtonElement>("logout");
const pageNav = $<HTMLElement>("pages");
const pageButtons = [...pageNav.querySelectorAll<HTMLButtonElement>("button[data-page]")];

type Page = "graph" | "skills" | "domain";
const pages: Record<Page, HTMLElement> = {
  graph: $("graph-page"),
  skills: $("skills-page"),
  domain: $("domain-page"),
};
let page: Page = "graph";
/** Counts loads, so that an answer that arrives after the page or token changed is dropped. */
let loadId = 0;

const graphView = new GraphView($("cy"), $("details"));
const domainView = new DomainView(() => localStorage.getItem(TOKEN_KEY), handleError, () => {
  showDomainStatus();
  applyFilter();
});
const skillsView = new SkillsView(() => localStorage.getItem(TOKEN_KEY), handleError);

function handleError(error: unknown): void {
  if (error instanceof UnauthorizedError) {
    localStorage.removeItem(TOKEN_KEY);
    showLogin("The token was rejected. Enter a valid project token.");
  } else {
    statusLabel.textContent = `Error: ${(error as Error).message}`;
  }
}

function showLogin(message = ""): void {
  loadId++;
  view.hidden = true;
  filterInput.hidden = refreshButton.hidden = logoutButton.hidden = pageNav.hidden = true;
  projectLabel.textContent = "";
  statusLabel.textContent = "";
  loginError.textContent = message;
  loginForm.hidden = false;
  tokenInput.focus();
}

function showView(): void {
  loginForm.hidden = true;
  view.hidden = false;
  refreshButton.hidden = logoutButton.hidden = pageNav.hidden = false;
  showPage(page);
}

/** Shows one page and marks its button. The filter applies to the pages with a graph. */
function showPage(next: Page): void {
  page = next;
  for (const [name, element] of Object.entries(pages)) element.hidden = name !== page;
  for (const button of pageButtons) {
    if (button.dataset.page === page) button.setAttribute("aria-current", "page");
    else button.removeAttribute("aria-current");
  }
  filterInput.hidden = page === "skills";
}

/** Highlights the filter text on the current page. */
function applyFilter(): void {
  if (page === "graph") graphView.highlight(filterInput.value);
  if (page === "domain") domainView.highlight(filterInput.value);
}

async function loadGraph(token: string, current: () => boolean): Promise<void> {
  const graph = await fetchGraph(token);
  if (!current()) return;
  projectLabel.textContent = `— ${graph.project}`;
  const fileCount = graph.units.reduce((n, u) => n + u.files.length, 0) + graph.files.length + graph.unlinkedFiles.length;
  statusLabel.textContent = `${graph.units.length} units · ${fileCount} file links · ${graph.fileRelations.length} relations`;
  graphView.render(graph);
  applyFilter();
}

function showDomainStatus(): void {
  const { nodes, relations } = domainView.counts;
  statusLabel.textContent = `${nodes} nodes · ${relations} relations`;
}

/** Whether the current page may be left or reloaded; asks if that loses unsaved changes. */
function mayLeave(): boolean {
  // The Skills page keeps its form on both.
  return page !== "domain" || domainView.confirmDiscard();
}

async function loadDomain(token: string, current: () => boolean): Promise<void> {
  // Until the answer is drawn, the page shows an old graph, maybe of another project: nobody may edit it.
  pages.domain.inert = true;
  const graph = await fetchDomainGraph(token);
  if (!current()) return;
  domainView.render(graph);
  pages.domain.inert = false;
  showDomainStatus();
  applyFilter();
}

async function loadSkills(current: () => boolean): Promise<void> {
  await skillsView.load();
  if (current() && statusLabel.textContent === "Loading…") {
    statusLabel.textContent = `${skillsView.count} skills`;
  }
}

/** Loads the data of the current page only. */
async function load(): Promise<void> {
  const token = localStorage.getItem(TOKEN_KEY);
  if (!token) {
    showLogin();
    return;
  }
  const id = ++loadId;
  const current = () => id === loadId;
  showView();
  statusLabel.textContent = "Loading…";
  try {
    if (page === "graph") await loadGraph(token, current);
    else if (page === "domain") await loadDomain(token, current);
    else await loadSkills(current);
  } catch (error) {
    if (current()) handleError(error);
  }
}

loginForm.addEventListener("submit", (event) => {
  event.preventDefault();
  const token = tokenInput.value.trim();
  if (!token) return;
  localStorage.setItem(TOKEN_KEY, token);
  tokenInput.value = "";
  // Only the graph answer names the project, so a new token starts there.
  page = "graph";
  void load();
});

logoutButton.addEventListener("click", () => {
  if (!mayLeave()) return;
  localStorage.removeItem(TOKEN_KEY);
  showLogin();
});

refreshButton.addEventListener("click", () => {
  if (mayLeave()) void load();
});

for (const button of pageButtons) {
  button.addEventListener("click", () => {
    const next = button.dataset.page as Page;
    if (next === page || !mayLeave()) return;
    showPage(next);
    void load();
  });
}

filterInput.addEventListener("input", applyFilter);

window.addEventListener("beforeunload", (event) => {
  if (page === "domain" && domainView.isDirty()) event.preventDefault();
});

void load();
