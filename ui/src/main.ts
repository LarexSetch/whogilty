import "./style.css";

import { fetchGraph, UnauthorizedError } from "./api";
import { GraphView } from "./graph";
import { SkillsView } from "./skills";
import { TasksView } from "./tasks";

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
const pageButtons = [...pageNav.querySelectorAll<HTMLButtonElement>("button")];

type Page = "graph" | "skills" | "tasks";
const pages: Record<Page, HTMLElement> = { graph: $("graph-page"), skills: $("skills-page"), tasks: $("tasks-page") };
let page: Page = "graph";

const graphView = new GraphView($("cy"), $("details"));
const skillsView = new SkillsView(() => localStorage.getItem(TOKEN_KEY), handleError);
const tasksView = new TasksView(() => localStorage.getItem(TOKEN_KEY), handleError);

function handleError(error: unknown): void {
  if (error instanceof UnauthorizedError) {
    localStorage.removeItem(TOKEN_KEY);
    showLogin("The token was rejected. Enter a valid project token.");
  } else {
    statusLabel.textContent = `Error: ${(error as Error).message}`;
  }
}

function showLogin(message = ""): void {
  tasksView.reset();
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

/** Loads the graph, which also checks the token, and then the current page if it is another one. */
async function load(): Promise<void> {
  const token = localStorage.getItem(TOKEN_KEY);
  if (!token) {
    showLogin();
    return;
  }
  statusLabel.textContent = "Loading…";
  try {
    const graph = await fetchGraph(token);
    showView();
    projectLabel.textContent = `— ${graph.project}`;
    const fileCount = graph.units.reduce((n, u) => n + u.files.length, 0) + graph.files.length + graph.unlinkedFiles.length;
    statusLabel.textContent = `${graph.units.length} units · ${fileCount} file links · ${graph.fileRelations.length} relations`;
    graphView.render(graph);
    graphView.highlight(filterInput.value);
    if (page !== "graph") await loadPage();
  } catch (error) {
    handleError(error);
  }
}

loginForm.addEventListener("submit", (event) => {
  event.preventDefault();
  const token = tokenInput.value.trim();
  if (!token) return;
  localStorage.setItem(TOKEN_KEY, token);
  tokenInput.value = "";
  void load();
});

logoutButton.addEventListener("click", () => {
  localStorage.removeItem(TOKEN_KEY);
  showLogin();
});

refreshButton.addEventListener("click", () => void loadPage());

for (const button of pageButtons) {
  button.addEventListener("click", () => {
    showPage(button.dataset.page as Page);
    void loadPage();
  });
}

filterInput.addEventListener("input", () => graphView.highlight(filterInput.value));

void load();
