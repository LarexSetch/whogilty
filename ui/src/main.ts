import "./style.css";

import { fetchGraph, UnauthorizedError } from "./api";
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
const switchButton = $<HTMLButtonElement>("switch-page");
const graphPage = $<HTMLElement>("graph-page");
const skillsPage = $<HTMLElement>("skills-page");

type Page = "graph" | "skills";
let page: Page = "graph";

const graphView = new GraphView($("cy"), $("details"));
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
  view.hidden = true;
  filterInput.hidden = refreshButton.hidden = logoutButton.hidden = switchButton.hidden = true;
  projectLabel.textContent = "";
  statusLabel.textContent = "";
  loginError.textContent = message;
  loginForm.hidden = false;
  tokenInput.focus();
}

function showView(): void {
  loginForm.hidden = true;
  view.hidden = false;
  refreshButton.hidden = logoutButton.hidden = switchButton.hidden = false;
  showPage(page);
}

/** Shows one page; the switch button names the other one. The filter only applies to the graph. */
function showPage(next: Page): void {
  page = next;
  graphPage.hidden = page !== "graph";
  skillsPage.hidden = page !== "skills";
  filterInput.hidden = page !== "graph";
  switchButton.textContent = page === "graph" ? "Skills" : "Graph";
}

async function loadSkills(): Promise<void> {
  statusLabel.textContent = "Loading…";
  await skillsView.load();
  if (statusLabel.textContent === "Loading…") {
    statusLabel.textContent = `${skillsView.count} skills`;
  }
}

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
    if (page === "skills") await loadSkills();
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

refreshButton.addEventListener("click", () => void (page === "graph" ? load() : loadSkills()));

switchButton.addEventListener("click", () => {
  if (page === "graph") {
    showPage("skills");
    void loadSkills();
  } else {
    showPage("graph");
    void load();
  }
});

filterInput.addEventListener("input", () => graphView.highlight(filterInput.value));

void load();
