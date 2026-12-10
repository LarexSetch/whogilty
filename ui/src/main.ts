import "./style.css";

import { fetchGraph, UnauthorizedError } from "./api";
import { GraphView } from "./graph";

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

const graphView = new GraphView($("cy"), $("details"));

function showLogin(message = ""): void {
  view.hidden = true;
  filterInput.hidden = refreshButton.hidden = logoutButton.hidden = true;
  projectLabel.textContent = "";
  statusLabel.textContent = "";
  loginError.textContent = message;
  loginForm.hidden = false;
  tokenInput.focus();
}

function showView(): void {
  loginForm.hidden = true;
  view.hidden = false;
  filterInput.hidden = refreshButton.hidden = logoutButton.hidden = false;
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
  } catch (error) {
    if (error instanceof UnauthorizedError) {
      localStorage.removeItem(TOKEN_KEY);
      showLogin("The token was rejected. Enter a valid project token.");
    } else {
      statusLabel.textContent = `Error: ${(error as Error).message}`;
    }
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

refreshButton.addEventListener("click", () => void load());

filterInput.addEventListener("input", () => graphView.highlight(filterInput.value));

void load();
