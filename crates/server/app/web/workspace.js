// workspace (pde TUI): projects, their workspaces (main checkout and worktrees),
// and tmux/zellij sessions, with the TUI's keys: o open, a add, b branches,
// d delete, r refresh, u update, v details. Opening a project shows its tabs in
// the web UI; a worktree or a session opens in a live terminal on the page.
import { api, ask, choose, chosen, confirm, fail, h, List, modal, Panes, runLog, status, terminal } from "./app.js";

let root, live, panes, projects, rows, projectSessions, globalSessions, detail;

const cell = (text, cls = "flex") => h("span", { class: `cell ${cls}` }, text);
const slug = () => projects.current?.slug;
const enc = encodeURIComponent;

async function load() {
  try {
    const [found, sessions] = await Promise.all([api("/workspace/projects"), api("/workspace/sessions")]);
    const keep = slug() ?? chosen();
    projects.set(found, (p) => p.slug === keep);
    globalSessions.set(sessions);
    await inspect();
    status(`${found.length} projects · ${sessions.length} sessions`);
  } catch (error) {
    fail(error);
  }
}

async function inspect() {
  detail = null;
  if (!slug()) return rows.set([]), projectSessions.set([]);
  try {
    detail = await api(`/workspace/projects/${enc(slug())}`);
    rows.set(detail.rows);
    const { tmux = [], zellij = [] } = detail.sessions ?? {};
    const mine = (name) => detail.rows.some((r) => r.session_name === name || r.zellij_session_name === name);
    projectSessions.set([
      ...tmux.filter(mine).map((session) => ({ backend: "tmux", session })),
      ...zellij.filter(mine).map((session) => ({ backend: "zellij", session })),
    ]);
  } catch (error) {
    fail(error);
  }
}

/** A project opens as its tabs in the web UI; a worktree or a session in a terminal on the page. */
function open() {
  const pane = panes.focus;
  if (pane >= 2) {
    const target = sessionOf();
    return target ? openTerminal(target.session, { session: target.session }) : status("Select a session.");
  }
  if (!slug()) return status("Select a project.");
  const branch = pane === 1 ? rows.current?.branch : null;
  if (!branch) return choose(slug());
  openTerminal(`${slug()} · ${branch}`, { project: slug(), branch });
}

function openTerminal(title, query) {
  const box = h("div", { class: "terminal" });
  root.replaceChildren(h("section", { class: "pane focused" }, h("h2", {}, `${title} · Ctrl+] goes back`), box));
  live = terminal(box, `/workspace/terminal?${new URLSearchParams(query)}`, {
    onText: (event) => "End" in event && back("The terminal ended."),
    onLeave: () => back("Back; the session keeps running."),
  });
  status(`${title} · Ctrl+] goes back, the session keeps running`);
}

function back(message) {
  live?.term.blur();
  live?.close();
  live = null;
  root.replaceChildren(panes.el);
  panes.focusOn(panes.focus);
  load().then(() => status(message));
}

async function openBranch(branch, newBranch) {
  const done = await runLog(`Open ${branch}`, `/workspace/projects/${enc(slug())}/worktrees`, { branch, new_branch: newBranch || null });
  if (done) await inspect();
}

async function branches() {
  if (!slug()) return status("Select a project.");
  try {
    const found = await api(`/workspace/projects/${enc(slug())}/branches`);
    const values = await ask(`Worktree · ${slug()}`, [
      { name: "branch", label: "Branch", type: "select", options: found, value: detail?.project.base_branch },
      { name: "new_branch", label: "New branch from it (optional)" },
    ], "Open");
    if (values) await openBranch(values.branch, values.new_branch.trim());
  } catch (error) {
    fail(error);
  }
}

async function add() {
  if (panes.focus === 1) return branches();
  try {
    const presets = await api("/workspace/presets");
    const values = await ask("Add project", [
      { name: "name", label: "Name", required: true },
      { name: "path", label: "Path", note: "Empty: a new folder under the workspace root." },
      { name: "base_branch", label: "Base branch", value: "main" },
      { name: "multiplexer", label: "Multiplexer", type: "select", options: ["zellij", "tmux"] },
      { name: "preset", label: "Layout", type: "select", options: presets },
    ], "Create");
    if (!values) return;
    const body = { ...values, path: values.path || null, base_branch: values.base_branch || null };
    if (await runLog(`Create ${values.name}`, "/workspace/projects", body)) await load();
  } catch (error) {
    fail(error);
  }
}

const sessionOf = () => (panes.focus === 2 ? projectSessions : globalSessions).current;

async function remove() {
  const pane = panes.focus;
  if (pane >= 2) {
    const target = sessionOf();
    if (!target || !await confirm("Kill session", `Kill ${target.backend} session ${target.session}?`, "Kill")) return;
    if (await runLog(`Kill ${target.session}`, "/workspace/sessions/kill", { session: target.session })) await load();
  } else if (pane === 1 && rows.current?.branch) {
    const { branch } = rows.current;
    if (!await confirm("Delete worktree", `Delete the worktree of ${branch} in ${slug()}?`, "Delete")) return;
    if (await runLog(`Delete ${branch}`, `/workspace/projects/${enc(slug())}/worktrees/delete`, { branch })) await inspect();
  } else if (slug()) {
    if (!await confirm("Delete project", `Remove the registration of ${slug()}? Its files stay.`, "Delete")) return;
    if (await runLog(`Delete ${slug()}`, `/workspace/projects/${enc(slug())}/delete`, {})) await load();
  }
}

async function update() {
  if (await confirm("Update", "Run the PDE update script?", "Update")) await runLog("Update", "/workspace/update", {});
}

function details() {
  if (!detail) return status("Select a project.");
  modal(`Details · ${detail.project.name}`, h("pre", { class: "log" }, JSON.stringify(detail, null, 2)));
}

const edit = () => status("Editing a project's layout is only in the TUI.");

export default {
  keys: [
    ["1-4", "projects / workspaces / project sessions / global sessions"], ["Tab h/l", "move between panes"],
    ["j/k", "move"], ["Enter/o", "open: a project in the web UI, a worktree or session in a terminal (Ctrl+] back)"], ["a", "add project / worktree"], ["b", "branch → worktree"],
    ["d", "delete / kill"], ["e", "edit (TUI only)"], ["r", "refresh"], ["u", "update"], ["v", "details"],
    ["/ n N", "find"],
  ],

  leader: () => [
    { key: "o", label: "Open", run: open }, { key: "a", label: "Add", run: add }, { key: "e", label: "Edit project", run: edit },
    { key: "b", label: "Branches", run: branches }, { key: "d", label: "Delete", run: remove },
    { key: "r", label: "Refresh", run: load }, { key: "u", label: "Update", run: update },
    { key: "v", label: "Details", run: details }, { key: "f", label: "Find", run: () => panes.current.list?.find() },
  ],

  mount(element) {
    const list = (label, render, extra = {}) => new List({ label, render, open, find: true, ...extra });
    projects = list("projects", (p) => [cell(p.name), cell(p.base_branch ?? "", "tone-muted")], { select: inspect });
    rows = list("workspaces", (r) => [
      cell(r.label), cell(r.branch ?? r.kind, "tone-accent"),
      cell(r.tmux_active || r.zellij_active ? "●" : "○", r.tmux_active || r.zellij_active ? "tone-good" : "tone-muted"),
    ]);
    const session = (s) => [cell(s.label ?? s.session), cell(s.backend, "tone-muted")];
    projectSessions = list("project sessions", session);
    globalSessions = list("global sessions", session);
    panes = new Panes([
      { title: "Projects", list: projects }, { title: "Workspaces", list: rows },
      { title: "Project sessions", list: projectSessions }, { title: "Global sessions", list: globalSessions },
    ]);
    root = h("div", { class: "app single" }, panes.el);
    element.replaceChildren(root);
    panes.focusOn(0);
    load();
  },

  unmount() {
    live?.close();
    live = null;
  },

  key(event) {
    if (panes.key(event)) return true;
    switch (event.key) {
      case "o": open(); return true;
      case "a": add(); return true;
      case "b": branches(); return true;
      case "d": remove(); return true;
      case "e": edit(); return true;
      case "r": load(); return true;
      case "u": update(); return true;
      case "v": details(); return true;
      default: return false;
    }
  },
};
