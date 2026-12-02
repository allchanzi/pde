// bruno (rtui): environments, collections and their requests, the request and
// its response, with the TUI's keys: s send, c curl, S secrets, v variables,
// H headers, y/Y copy, Enter activates an environment or opens a request.
import { api, ask, confirm, copy, events, fail, h, List, menu, modal, Panes, setText, status, textPane } from "./app.js";

const s = { collection: null, env: null, request: null, response: null, headers: false };
let panes, envs, tree, request, response;

const cell = (text, cls = "flex") => h("span", { class: `cell ${cls}` }, text);
const enc = encodeURIComponent;
const base = () => `/bruno/collections/${enc(s.collection.name)}`;
const target = () => `request=${enc(s.request?.id ?? "")}${s.env ? `&env=${enc(s.env.name)}` : ""}`;
const TUI_ONLY = "Mappings and secret mapping are edited in the TUI.";

async function loadCollections() {
  try {
    const found = await api("/bruno/collections");
    s.collection = null;
    tree.set(found.map((c) => ({ kind: "collection", ...c })));
    panes.title(1, "Collections");
    envs.set([]);
    status(`${found.length} collections`);
  } catch (error) {
    fail(error);
  }
}

async function openCollection(collection) {
  s.collection = collection;
  try {
    const [requests, environments] = await Promise.all([api(`${base()}/requests`), api(`${base()}/environments`)]);
    tree.set(requests.map((r) => ({ kind: "request", ...r })));
    envs.set(environments, (e) => e.name === s.env?.name);
    if (s.env && !environments.some((e) => e.name === s.env.name)) s.env = null;
    panes.title(1, `Collections · ${collection.name}`);
    status(`${requests.length} requests · h goes back`);
  } catch (error) {
    fail(error);
  }
}

async function openRequest(info) {
  s.request = info;
  try {
    const r = await api(`${base()}/request?${target()}`);
    const entries = (title, list) => list.length
      ? [h("span", { class: "tone-heading" }, `\n${title}\n`), list.map((e) => h("span", { class: e.enabled ? "" : "tone-muted" }, `  ${e.name}: ${e.value}\n`))]
      : [];
    setText(request, h("span", { class: "tone-accent" }, `${r.method} `), `${r.url}\n`,
      entries("Headers", r.headers), entries("Query", r.query_params), entries("Path", r.path_params),
      r.body ? [h("span", { class: "tone-heading" }, "\nBody\n"), r.body] : []);
    panes.title(2, `Request · ${r.name}`);
  } catch (error) {
    fail(error);
  }
}

function activate(env) {
  s.env = env;
  envs.set(envs.items, (e) => e === env);
  status(`Environment: ${env.name}${env.danger ? " (danger)" : ""}`, env.danger ? "bad" : "good");
  if (s.request) openRequest(s.request);
}

function drawResponse() {
  const r = s.response;
  if (!r) return setText(response, "");
  let body = r.body;
  try { body = JSON.stringify(JSON.parse(r.body), null, 2); } catch { /* not JSON */ }
  const tone = r.status < 300 ? "tone-good" : r.status < 400 ? "tone-warn" : "tone-bad";
  setText(response, h("span", { class: tone }, `${r.status} ${r.status_text}`), h("span", { class: "tone-muted" }, ` · ${r.time_ms} ms · ${r.size} B\n`),
    s.headers ? r.headers.map(([k, v]) => h("span", { class: "tone-muted" }, `${k}: ${v}\n`)) : [], "\n", body);
}

async function send() {
  if (!s.request) return status("Open a request first.");
  try {
    const vars = {};
    const missing = (await api(`${base()}/variables?${target()}`)).filter((v) => v.source === "unresolved" || v.source === "prompt");
    if (missing.length) {
      const values = await ask("Variables", missing.map((v) => ({ name: v.name, label: v.name, type: v.secret ? "password" : "text" })), "Send");
      if (!values) return;
      Object.assign(vars, values);
    }
    let sure = false;
    if (s.env?.danger) {
      if (!await confirm("Danger environment", `Send ${s.request.name} to ${s.env.name}?`, "Send")) return;
      sure = true;
    }
    s.response = null;
    setText(response, h("span", { class: "tone-warn" }, "Sending…"));
    for await (const { name, data } of events(`${base()}/send`, { request: s.request.id, env: s.env?.name ?? null, vars, confirm: sure })) {
      if (name === "started") status(data.message);
      else if (name === "response") { s.response = data; drawResponse(); }
      else if (name === "error") throw new Error(data.message);
    }
    if (s.response) status(`${s.response.status} ${s.response.status_text}`, s.response.status < 400 ? "good" : "bad");
  } catch (error) {
    setText(response, h("span", { class: "tone-bad" }, error.message));
    fail(error);
  }
}

async function curl() {
  if (!s.request) return status("Open a request first.");
  try {
    const c = await api(`${base()}/curl?${target()}`);
    const notes = [c.uses_env && "Uses $RTUI_* secrets: run it inside `rtui env`.", c.missing && `${c.missing} variables left as {{placeholders}}.`].filter(Boolean);
    const body = h("div", {}, notes.map((n) => h("p", { class: "note" }, n)), h("pre", { class: "log" }, c.command));
    if (await modal("curl", body, [{ label: "Close", value: "" }, { label: "Copy", value: "copy", primary: true }]) === "copy") copy(c.command);
  } catch (error) {
    fail(error);
  }
}

async function table(title, path, row) {
  if (!s.collection) return status("Open a collection first.");
  try {
    const found = await api(path);
    modal(title, h("pre", { class: "log" }, found.length ? found.map(row).join("\n") : "None."));
  } catch (error) {
    fail(error);
  }
}

const secrets = () => table("Secrets", `${base()}/secrets?${target()}`, (x) => `${x.name}  ${x.status}  ${x.reference ?? ".env"}`);
const variables = () => s.request
  ? table("Variables", `${base()}/variables?${target()}`, (v) => `${v.name} = ${v.secret ? "••••" : v.value}  (${v.source})`)
  : status("Open a request first.");

async function copyValue() {
  let json;
  try { json = JSON.parse(s.response?.body ?? ""); } catch { return status("The response is not JSON."); }
  if (typeof json !== "object" || json === null) return copy(String(json));
  const key = await menu("Copy JSON value", Object.entries(json).map(([k, v]) => ({ label: `${k}: ${JSON.stringify(v).slice(0, 60)}`, value: k })));
  if (key) copy(typeof json[key] === "string" ? json[key] : JSON.stringify(json[key], null, 2));
}

function toggleHeaders() {
  s.headers = !s.headers;
  drawResponse();
}

function back() {
  if (s.collection) loadCollections();
}

export default {
  keys: [
    ["1-4", "environments / collections / request / response"], ["Tab h/l", "move between panes"],
    ["Enter", "activate environment / open"], ["h Backspace", "back to collections"], ["s", "send"], ["c", "curl"],
    ["S", "secrets"], ["v", "variables"], ["H", "response headers"], ["y / Y", "copy JSON value / body"], ["/ n N", "find"],
  ],

  leader: () => [
    { key: "s", label: "Send request", run: send }, { key: "c", label: "Curl", run: curl },
    { key: "f", label: "Find", run: () => panes.current.list?.find() },
    { key: "e", label: "Edit", children: [
      { key: "r", label: "Request fields", run: () => status("Editing a request is only in the TUI.") },
      { key: "m", label: "Response mappings", run: () => status(TUI_ONLY) },
      { key: "M", label: "Collection mappings", run: () => status(TUI_ONLY) },
      { key: "v", label: "Variables", run: variables }, { key: "s", label: "Secrets", run: secrets },
      { key: "x", label: "Secret mapping", run: () => status(TUI_ONLY) },
    ] },
    { key: "r", label: "Response", children: [
      { key: "h", label: "Toggle headers", run: toggleHeaders }, { key: "y", label: "Copy JSON value", run: copyValue },
      { key: "Y", label: "Copy whole body", run: () => copy(s.response?.body) },
      { key: "u", label: "Capture as secret", run: () => status(TUI_ONLY) },
    ] },
  ],

  mount(element) {
    envs = new List({ label: "environments", render: (e) => [
      cell(e.name === s.env?.name ? "●" : " ", "tone-good"), cell(e.name), cell(e.danger ? "danger" : e.badge, e.danger ? "tone-bad" : "tone-muted"),
    ], open: activate, find: true });
    tree = new List({ label: "collections", render: (x) => x.kind === "collection"
      ? [cell(x.name), cell(`${x.requests}`, "tone-muted")]
      : [cell(x.method.toUpperCase(), "tone-accent"), cell([...x.folder, x.name].join(" / "))],
    open: (x) => (x.kind === "collection" ? openCollection(x) : openRequest(x)), find: true });
    request = textPane();
    response = textPane();
    panes = new Panes([
      { title: "Environments", list: envs }, { title: "Collections", list: tree },
      { title: "Request", body: request }, { title: "Response", body: response },
    ]);
    element.replaceChildren(h("div", { class: "app single" }, panes.el));
    panes.focusOn(1);
    loadCollections();
  },

  key(event) {
    const k = event.key;
    // In the collections pane h/l go up and down the tree, as in the TUI.
    if (panes.focus === 1 && ["h", "Backspace", "Escape", "ArrowLeft"].includes(k)) return back(), true;
    if (panes.focus === 1 && (k === "l" || k === "ArrowRight")) return tree.open(), true;
    if (panes.key(event)) return true;
    switch (k) {
      case "s": send(); return true;
      case "c": curl(); return true;
      case "S": secrets(); return true;
      case "v": variables(); return true;
      case "H": toggleHeaders(); return true;
      case "y": copyValue(); return true;
      case "Y": copy(s.response?.body); return true;
      case "r": if (panes.focus === 0) secrets(); return panes.focus === 0;
      case "m": case "M": case "U": case "e": status(TUI_ONLY); return true;
      default: return false;
    }
  },
};
