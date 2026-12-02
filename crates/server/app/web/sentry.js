// sentry (sentui): organisations and projects, issues, and the open issue's
// event with its sections, with the TUI's keys: s resolve, o open, y yank,
// J/K step events, F filters, r refresh, Space d for detail sections.
import { api, ask, copy, events, fail, h, List, openWeb, Panes, setText, status, textPane } from "./app.js";

const SECTIONS = { s: "Stack trace", b: "Breadcrumbs", t: "Tags", c: "Context", e: "Events" };
const s = { org: null, project: null, filters: { query: "is:unresolved", environment: "", period: "24h", sort: "date" },
  issue: null, event: null, ids: [], section: "Stack trace", next: null };
let panes, context, issues, detail;

const cell = (text, cls = "flex") => h("span", { class: `cell ${cls}` }, text);
const enc = encodeURIComponent;
const LEVEL = { fatal: "tone-bad", error: "tone-bad", warning: "tone-warn", info: "tone-accent" };

async function loadContext() {
  try {
    const orgs = await api("/sentry/orgs");
    const all = (await Promise.all(orgs.map(async (o) =>
      (await api(`/sentry/orgs/${enc(o.slug)}/projects`)).map((p) => ({ org: o.slug, project: p.slug }))))).flat();
    const last = JSON.parse(localStorage.getItem("pde-sentry") ?? "null");
    context.set(all, (x) => x.org === last?.org && x.project === last?.project);
    status(`${all.length} projects · Enter opens one`);
    if (last && all.some((x) => x.org === last.org && x.project === last.project)) chooseProject(last);
  } catch (error) {
    fail(error);
  }
}

function chooseProject(x) {
  s.org = x.org;
  s.project = x.project;
  localStorage.setItem("pde-sentry", JSON.stringify(x));
  panes.title(1, `Issues · ${x.project}`);
  loadIssues();
  panes.focusOn(1);
}

async function loadIssues(more = false) {
  if (!s.project) return status("Choose a project in [1].");
  const params = new URLSearchParams(Object.entries(s.filters).filter(([, v]) => v));
  if (more && s.next) params.set("cursor", s.next);
  status("Loading issues…");
  try {
    const page = await api(`/sentry/orgs/${enc(s.org)}/projects/${enc(s.project)}/issues?${params}`);
    s.next = page.next;
    issues.set(more ? [...issues.items, ...page.issues] : page.issues, (i) => i.id === s.issue?.id);
    status(`${issues.items.length} issues · ${s.filters.query} · ${s.filters.period}${s.next ? " · ] more" : ""}`);
  } catch (error) {
    fail(error);
  }
}

async function openIssue(issue) {
  s.issue = issue;
  s.event = null;
  s.ids = [];
  setText(detail, h("span", { class: "tone-muted" }, "Loading…"));
  panes.focusOn(2);
  try {
    for await (const { name, data } of events(`/sentry/orgs/${enc(s.org)}/issues/${enc(issue.id)}/open`)) {
      if (name === "event") s.event = data;
      else if (name === "event_ids") s.ids = data;
      else if (name === "error") throw new Error(data.error);
      drawDetail();
    }
  } catch (error) {
    fail(error);
  }
}

async function stepEvent(delta) {
  if (!s.event || !s.ids.length) return;
  const i = s.ids.findIndex(([id]) => id === s.event.id) + delta;
  if (i < 0 || i >= s.ids.length) return status(delta > 0 ? "Oldest event." : "Newest event.");
  try {
    s.event = await api(`/sentry/orgs/${enc(s.org)}/projects/${enc(s.project)}/events/${enc(s.ids[i][0])}`);
    drawDetail();
    status(`Event ${i + 1} of ${s.ids.length}`);
  } catch (error) {
    fail(error);
  }
}

function drawDetail() {
  const e = s.event;
  if (!e) return;
  const pairs = (list) => list.map(([k, v]) => [h("span", { class: "tone-accent" }, k), `: ${v}\n`]);
  const body = {
    "Stack trace": () => e.frames.map((f) => [
      h("span", { class: f.in_app ? "tone-heading" : "tone-muted" }, `${f.file}:${f.line ?? "?"}`), ` in ${f.function}\n`,
      f.in_app ? f.context.map(([n, text]) => h("span", { class: n === f.line ? "tone-warn" : "tone-muted" }, `  ${String(n).padStart(5)} ${text}\n`)) : [],
    ]),
    Breadcrumbs: () => e.breadcrumbs.map((b) => `${b}\n`),
    Tags: () => pairs(e.tags),
    Context: () => pairs(e.context),
    Events: () => s.ids.map(([id, when]) => h("span", { class: id === e.id ? "tone-accent" : "" }, `${id === e.id ? "▸" : " "} ${when}  ${id}\n`)),
  }[s.section]();
  const tabs = Object.entries(SECTIONS).map(([k, name]) => h("span", { class: name === s.section ? "tone-accent" : "tone-muted" }, `[${k}] ${name}  `));
  setText(detail, h("span", { class: "tone-heading" }, `${e.title}\n`), h("span", { class: "tone-muted" }, `${e.meta}\n`), tabs, "\n\n", body);
}

function section(key) {
  s.section = SECTIONS[key];
  drawDetail();
}

async function resolve() {
  const issue = issues.current;
  if (!issue) return;
  const next = issue.status === "resolved" ? "unresolved" : "resolved";
  try {
    const { status: now } = await api(`/sentry/orgs/${enc(s.org)}/issues/${enc(issue.id)}/status`, { method: "POST", body: { status: next } });
    issue.status = now;
    issues.set(issues.items, (i) => i === issue);
    status(`${issue.shortId}: ${now}`, "good");
  } catch (error) {
    fail(error);
  }
}

async function filters() {
  if (!s.project) return status("Choose a project in [1].");
  try {
    const envs = (await api(`/sentry/orgs/${enc(s.org)}/projects/${enc(s.project)}/environments`)).map((e) => e.name);
    const values = await ask("Filters", [
      { name: "query", label: "Query", value: s.filters.query },
      { name: "environment", label: "Environment", type: "select", options: ["", ...envs], value: s.filters.environment },
      { name: "period", label: "Period", type: "select", options: ["1h", "24h", "7d", "14d", "30d", "90d"], value: s.filters.period },
      { name: "sort", label: "Sort", type: "select", options: ["date", "new", "freq", "user"], value: s.filters.sort },
    ], "Apply");
    if (!values) return;
    s.filters = values;
    loadIssues();
  } catch (error) {
    fail(error);
  }
}

const issue = () => (panes.focus === 2 ? s.issue : issues.current);

function editor() {
  const frame = s.event?.frames.filter((f) => f.in_app).at(-1);
  if (!frame) return status("No frame of this app.");
  copy(`${frame.local ?? frame.file}:${frame.line ?? 1}`);
  status(`Copied ${frame.local ?? frame.file}:${frame.line}; a browser cannot start your editor.`);
}

function refresh() {
  if (panes.focus === 0 || !s.project) return loadContext();
  loadIssues();
  if (panes.focus === 2 && s.issue) openIssue(s.issue);
}

export default {
  keys: [
    ["1-3", "projects / issues / detail"], ["Tab h/l", "move between panes"], ["j/k", "move"], ["Enter", "open"],
    ["s", "resolve / unresolve"], ["o", "open in Sentry"], ["y", "yank link"], ["e", "copy frame path"],
    ["J/K", "next / previous event"], ["F", "filters"], ["]", "more issues"], ["r", "refresh"], ["/ n N", "find"],
  ],

  leader: () => [
    { key: "v", label: "Views", children: [{ key: "i", label: "Issues", run: () => panes.focusOn(1) }] },
    { key: "d", label: "Details sections", children: Object.entries(SECTIONS).map(([key, label]) => ({ key, label, run: () => section(key) })) },
    { key: "i", label: "Issue", children: [
      { key: "s", label: "Resolve / Unresolve", run: resolve },
      { key: "o", label: "Open web", run: () => openWeb(issue()?.permalink) },
      { key: "e", label: "Open frame in editor", run: editor },
    ] },
    { key: "r", label: "Refresh", run: refresh }, { key: "f", label: "Find", run: () => panes.current.list?.find() },
    { key: "F", label: "Filters", run: filters }, { key: "y", label: "Yank", run: () => copy(issue()?.permalink) },
  ],

  mount(element) {
    context = new List({ label: "projects", render: (x) => [cell(x.org, "tone-muted"), cell(x.project)], open: chooseProject, find: true });
    issues = new List({ label: "issues", render: (i) => [
      cell(i.shortId, LEVEL[i.level] ?? "tone-muted"), cell(i.title), cell(`${i.count}`, "tone-muted"),
      cell(i.status === "resolved" ? "✓" : "", "tone-good"),
    ], open: openIssue, find: true });
    detail = textPane();
    panes = new Panes([{ title: "Projects", list: context }, { title: "Issues", list: issues }, { title: "Detail", body: detail }], "sentry");
    element.replaceChildren(h("div", { class: "app single" }, panes.el));
    panes.focusOn(0);
    loadContext();
  },

  key(event) {
    if (panes.key(event)) return true;
    switch (event.key) {
      case "s": resolve(); return true;
      case "o": openWeb(issue()?.permalink); return true;
      case "y": copy(issue()?.permalink); return true;
      case "e": editor(); return true;
      case "J": stepEvent(1); return true;
      case "K": stepEvent(-1); return true;
      case "F": filters(); return true;
      case "r": refresh(); return true;
      case "]": if (s.next) loadIssues(true); return true;
      case "Escape": panes.focusOn(Math.max(0, panes.focus - 1)); return true;
      default: return false;
    }
  },
};
