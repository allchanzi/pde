// PDE web: the TUIs' panes in a browser, over the `pde serve` API.
// Shared pieces live here (API calls, event streams, lists, dialogs, keys);
// each integration is a module with `mount(root)`, `key(event)` and `keys`.
import forge from "./forge.js";
import agents from "./agents.js";
import workspace from "./workspace.js";
import pants from "./pants.js";
import bruno from "./bruno.js";
import sentry from "./sentry.js";
import notion from "./notion.js";

const APPS = { forge, agents, workspace, pants, bruno, sentry, notion };

export function h(tag, attrs = {}, ...children) {
  const el = document.createElement(tag);
  for (const [name, value] of Object.entries(attrs)) {
    if (value == null || value === false) continue;
    if (name.startsWith("on")) el.addEventListener(name.slice(2), value);
    else if (name === "class") el.className = value;
    else el.setAttribute(name, value === true ? "" : value);
  }
  el.append(...children.flat().filter((child) => child != null && child !== false));
  return el;
}

export const token = () => localStorage.getItem("pde-token") || "";

// The chosen project's integrations live under /projects/{slug}; the picker calls the server's own.
let project = "";
/** `path` of the chosen project's API. */
export const chosen = () => project;
export const at = (path) => (project ? `/projects/${encodeURIComponent(project)}${path}` : path);

function headers(json) {
  return { Authorization: `Bearer ${token()}`, ...(json ? { "Content-Type": "application/json" } : {}) };
}

function failure(response, data) {
  const error = data?.error ?? data;
  if (response.status === 401) askToken();
  if (typeof error === "string") return new Error(error);
  if (error?.detail) return new Error(`${error.kind}: ${error.detail}`);
  return new Error(error ? JSON.stringify(error) : `HTTP ${response.status}`);
}

/** JSON from `path`; a write sends `body` as JSON. */
export async function api(path, { method = "GET", body } = {}) {
  const write = method !== "GET";
  const response = await fetch(at(path), {
    method,
    headers: headers(write),
    body: write ? JSON.stringify(body ?? {}) : undefined,
  });
  const text = await response.text();
  let data = null;
  try { data = text ? JSON.parse(text) : null; } catch { data = text; }
  if (!response.ok) throw failure(response, data);
  return data;
}

/** POST `body` to `path` (or GET it without one) and yield its Server-Sent Events as `{name, data}`. */
export async function* events(path, body) {
  const response = await fetch(at(path), body === undefined
    ? { headers: headers(false) }
    : { method: "POST", headers: headers(true), body: JSON.stringify(body) });
  if (!response.ok) throw failure(response, await response.json().catch(() => null));
  const reader = response.body.pipeThrough(new TextDecoderStream()).getReader();
  let buffer = "";
  for (;;) {
    const { value, done } = await reader.read();
    if (done) return;
    buffer += value.replaceAll("\r\n", "\n");
    let end;
    while ((end = buffer.indexOf("\n\n")) >= 0) {
      const block = buffer.slice(0, end);
      buffer = buffer.slice(end + 2);
      let name = "message";
      const data = [];
      for (const line of block.split("\n")) {
        if (line.startsWith("event:")) name = line.slice(6).trim();
        else if (line.startsWith("data:")) data.push(line.slice(5).replace(/^ /, ""));
      }
      if (!data.length) continue;
      const text = data.join("\n");
      let parsed = text;
      try { parsed = JSON.parse(text); } catch { /* plain text event */ }
      yield { name, data: parsed };
    }
  }
}

/** `[[text, tone], …]` spans of a TUI text line as elements. */
export function spans(line) {
  return line.spans.map(([text, tone]) => h("span", { class: `tone-${tone}` }, text));
}

export function status(message, tone = "") {
  const el = document.querySelector("#status .message");
  el.textContent = message;
  el.className = `message ${tone}`;
}

export function fail(error) {
  status(error.message ?? String(error), "bad");
}

export function copy(text) {
  if (!text) return status("Nothing to copy.");
  navigator.clipboard.writeText(text).then(() => status("Copied.", "good"), fail);
}

export function openWeb(link) {
  if (link) open(link, "_blank", "noopener");
  else status("Nothing to open.");
}

/** Line of an SSE progress event: its message, line or text. */
const line = ({ data }) => data?.message ?? data?.line ?? data?.text ?? (typeof data === "string" ? data : JSON.stringify(data));

/** Stream `path` into a modal log; resolves with the `done` data, or null after an error. */
export async function runLog(title, path, body, show = line) {
  const log = h("pre", { class: "log", "aria-live": "polite" });
  const closed = modal(title, log);
  let done = null;
  try {
    for await (const event of events(path, body)) {
      if (event.name === "done") done = event.data ?? {};
      else if (event.name === "error") throw new Error(event.data?.message ?? event.data?.error ?? JSON.stringify(event.data));
      else log.append(`${show(event)}\n`);
      log.scrollTop = log.scrollHeight;
    }
    const ok = done && done.success !== false;
    log.append(h("span", { class: ok ? "tone-good" : "tone-bad" }, ok ? "\nDone.\n" : "\nFailed.\n"));
    status(ok ? `${title}: done.` : `${title}: failed.`, ok ? "good" : "bad");
  } catch (error) {
    done = null;
    log.append(h("span", { class: "tone-bad" }, `\n${error.message}\n`));
    fail(error);
  }
  await closed;
  return done;
}

/**
 * A form in a modal; resolves with `{name: value}` (checkboxes as booleans) or null on cancel.
 * Fields: `{name, label, type: text|password|textarea|select|checkbox, value, options, required, note}`.
 */
export async function ask(title, fields, commit = "OK") {
  const form = h("div", {}, fields.map((f) => {
    if (f.type === "note") return h("p", { class: "note" }, f.label);
    if (f.type === "checkbox") return h("label", { class: "inline" }, h("input", { type: "checkbox", name: f.name, checked: f.value }), f.label);
    const control = f.type === "select"
      ? h("select", { name: f.name }, f.options.map((o) => h("option", { selected: o === f.value }, o)))
      : f.type === "textarea"
        ? h("textarea", { name: f.name, required: f.required }, f.value ?? "")
        : h("input", { name: f.name, value: f.value ?? "", required: f.required, type: f.type ?? "text", autocomplete: "off" });
    return h("label", {}, `${f.label}${f.required ? " *" : ""}`, control, f.note ? h("span", { class: "note" }, f.note) : null);
  }));
  if (await modal(title, form, [{ label: "Cancel", value: "" }, { label: commit, value: "ok", primary: true }]) !== "ok") return null;
  return Object.fromEntries([...form.querySelectorAll("[name]")].map((el) => [el.name, el.type === "checkbox" ? el.checked : el.value]));
}

/** Yes/no in a modal. */
export async function confirm(title, text, commit = "OK") {
  return await modal(title, h("p", {}, text), [{ label: "Cancel", value: "" }, { label: commit, value: "ok", primary: true }]) === "ok";
}

/** A keyboard list: j/k or arrows move, Home/G jump, Enter opens, with `find` also / and n/N; mouse works too. */
export class List {
  constructor({ label, render, open, select, find = false }) {
    this.findable = find;
    this.items = [];
    this.index = 0;
    this.render = render;
    this.onOpen = open;
    this.onSelect = select;
    this.el = h("ul", { class: "list", role: "listbox", tabindex: "0", "aria-label": label });
  }

  set(items, keepKey) {
    this.items = items;
    const kept = keepKey ? items.findIndex((item) => keepKey(item)) : -1;
    this.index = kept >= 0 ? kept : Math.min(this.index, Math.max(items.length - 1, 0));
    this.el.replaceChildren(
      ...items.map((item, i) =>
        h("li", {
          role: "option",
          id: `${this.el.getAttribute("aria-label")}-${i}`.replace(/\W/g, "-"),
          "aria-selected": String(i === this.index),
          onclick: () => this.move(i),
          ondblclick: () => this.open(),
        }, this.render(item)),
      ),
    );
    if (!items.length) this.el.append(h("li", { class: "empty" }, "Nothing here."));
    this.mark();
  }

  get current() { return this.items[this.index]; }

  mark() {
    const li = this.el.children[this.index];
    if (!li || !this.items.length) return;
    this.el.setAttribute("aria-activedescendant", li.id);
    li.scrollIntoView({ block: "nearest" });
  }

  move(index) {
    if (!this.items.length) return;
    this.el.children[this.index]?.setAttribute("aria-selected", "false");
    this.index = Math.max(0, Math.min(index, this.items.length - 1));
    this.el.children[this.index].setAttribute("aria-selected", "true");
    this.mark();
    this.onSelect?.(this.current);
  }

  open() { if (this.current) this.onOpen?.(this.current); }

  /** Jump to the next row (or previous with `back`) containing the find text. */
  next(back = false, here = false) {
    const n = this.items.length;
    if (!this.needle || !n) return;
    for (let step = here ? 0 : 1; step <= n; step++) {
      const i = (((this.index + (back ? -step : step)) % n) + n) % n;
      if (this.el.children[i].textContent.toLowerCase().includes(this.needle)) return this.move(i);
    }
    status(`No match for ${this.needle}.`);
  }

  async find() {
    const values = await ask("Find", [{ name: "text", label: "Text", value: this.needle ?? "" }], "Find");
    this.el.focus();
    if (!values) return;
    this.needle = values.text.toLowerCase();
    this.next(false, true);
  }

  /** Handle a navigation key; true when it was one. */
  key(event) {
    const page = Math.max(1, Math.floor(this.el.clientHeight / 20) - 1);
    switch (event.key) {
      case "j": case "ArrowDown": this.move(this.index + 1); return true;
      case "k": case "ArrowUp": this.move(this.index - 1); return true;
      case "PageDown": this.move(this.index + page); return true;
      case "PageUp": this.move(this.index - page); return true;
      case "Home": this.move(0); return true;
      case "G": case "End": this.move(this.items.length - 1); return true;
      case "Enter": case "l": this.open(); return true;
      case "/": if (!this.findable) return false; this.find(); return true;
      case "n": if (!this.findable) return false; this.next(); return true;
      case "N": if (!this.findable) return false; this.next(true); return true;
      default: return false;
    }
  }
}

/** Show a modal; resolves with the value of the button that closed it, or "" on Esc. */
export function modal(title, body, buttons = [{ label: "Close", value: "close", primary: true }]) {
  const dialog = document.getElementById("dialog");
  const form = h("form", { method: "dialog" },
    h("h2", {}, title),
    body,
    h("div", { class: "buttons" },
      // Only the primary button submits, so Enter in a field commits instead of the first (Cancel) button.
      buttons.map((b) => b.primary
        ? h("button", { value: b.value, class: "primary", type: "submit" }, b.label)
        : h("button", { type: "button", onclick: () => dialog.close(b.value) }, b.label))),
  );
  dialog.replaceChildren(form);
  dialog.returnValue = "";
  dialog.showModal();
  form.querySelector("input, select, textarea, .menu button:not(:disabled), .buttons .primary")?.focus();
  return new Promise((resolve) => dialog.addEventListener("close", () => resolve(dialog.returnValue), { once: true }));
}

/** A list of choices as a modal menu; resolves with the chosen value or "". */
export function menu(title, choices) {
  const body = h("div", { class: "menu" },
    choices.map((c) => h("button", { value: c.value, type: "submit", disabled: Boolean(c.blocked), title: c.blocked || "" },
      c.label, c.blocked ? h("span", { class: "note" }, ` — ${c.blocked}`) : null)));
  return modal(title, body, [{ label: "Cancel", value: "" }]);
}

const ANSI = ["black", "red", "green", "yellow", "blue", "magenta", "cyan", "white"];
const GHOSTTY = {
  background: "background", foreground: "foreground", "cursor-color": "cursor", "cursor-text": "cursorAccent",
  "selection-background": "selectionBackground", "selection-foreground": "selectionForeground",
};

/** An xterm theme from ghostty `key = value` lines (`palette = 3=#f9e2af`); unknown keys are ignored. */
export function ghostty(text) {
  const theme = {};
  const color = (value) => (value.startsWith("#") ? value : `#${value}`);
  for (const line of text.split("\n")) {
    const [key, value] = line.split("=", 2).map((part) => part?.trim());
    if (!value) continue;
    if (key === "palette") {
      const [index, hex] = line.slice(line.indexOf("=") + 1).split("=").map((part) => part.trim());
      const n = Number(index);
      if (hex && n >= 0 && n < 16) theme[n < 8 ? ANSI[n] : `bright${ANSI[n - 8][0].toUpperCase()}${ANSI[n - 8].slice(1)}`] = color(hex);
    } else if (GHOSTTY[key]) {
      theme[GHOSTTY[key]] = color(value);
    }
  }
  return theme;
}

/**
 * An xterm in `box` bridged to the WebSocket at `path` of the chosen project: output and keys as
 * binary frames, `{"Resize":[rows,cols]}` sent on open and when `box` resizes. Text frames (JSON)
 * go to `onText`; Ctrl+] calls `onLeave`, like telnet. `close()` ends both.
 */
export function terminal(box, path, { onText, onLeave }) {
  const term = new Terminal({
    cursorBlink: true,
    // The ghostty/alacritty font; it must be installed where the browser runs.
    fontFamily: `"Terminess Nerd Font", "Symbols Nerd Font Mono", ${getComputedStyle(document.body).fontFamily}`,
    fontSize: 15,
    theme: { background: "#1e1e2e", foreground: "#cdd6f4" },
  });
  fetch("/ui/terminal-theme").then((r) => r.text()).then((text) => {
    const theme = ghostty(text);
    if (Object.keys(theme).length) term.options.theme = { ...term.options.theme, ...theme };
  }).catch(() => {});
  const fit = new FitAddon.FitAddon();
  term.loadAddon(fit);
  term.open(box);
  fit.fit();
  term.attachCustomKeyEventHandler((event) => {
    if (event.type === "keydown" && event.ctrlKey && event.key === "]") return onLeave(), false;
    return true;
  });
  const scheme = location.protocol === "https:" ? "wss" : "ws";
  const join = path.includes("?") ? "&" : "?";
  const socket = new WebSocket(`${scheme}://${location.host}${at(path)}${join}token=${encodeURIComponent(token())}`);
  socket.binaryType = "arraybuffer";
  const open = () => socket.readyState === WebSocket.OPEN;
  const sendSize = () => open() && socket.send(JSON.stringify({ Resize: [term.rows, term.cols] }));
  socket.addEventListener("open", () => { sendSize(); term.focus(); });
  socket.onmessage = ({ data }) => (data instanceof ArrayBuffer ? term.write(new Uint8Array(data)) : onText?.(JSON.parse(data)));
  term.onData((text) => open() && socket.send(new TextEncoder().encode(text)));
  term.onBinary((text) => open() && socket.send(Uint8Array.from(text, (c) => c.charCodeAt(0))));
  let timer;
  const resizing = new ResizeObserver(() => {
    clearTimeout(timer);
    timer = setTimeout(() => { fit.fit(); sendSize(); }, 120);
  });
  resizing.observe(box);
  return {
    term, socket,
    close() { resizing.disconnect(); socket.close(); term.dispose(); },
  };
}

/**
 * Numbered panes like the TUIs: 1-9 or Tab/Shift+Tab focus one, h/l move left/right.
 * Each spec is `{title, list}` or `{title, body}` (a scrollable element).
 */
export class Panes {
  constructor(specs, className = "") {
    this.focus = 0;
    this.specs = specs.map((spec, i) => {
      spec.title_el = h("h2", {}, `${i + 1} ${spec.title}`);
      spec.el = h("section", { class: "pane", onclick: () => this.focusOn(i) }, spec.title_el, spec.list?.el ?? spec.body);
      return spec;
    });
    this.el = h("div", { class: `panes ${className}` }, this.specs.map((spec) => spec.el));
    if (!className) this.el.style.gridTemplateColumns = `repeat(${specs.length}, minmax(0, 1fr))`;
  }

  get current() { return this.specs[this.focus]; }

  title(i, text) { this.specs[i].title_el.textContent = `${i + 1} ${text}`; }

  focusOn(i) {
    this.focus = Math.max(0, Math.min(i, this.specs.length - 1));
    this.specs.forEach((spec, j) => spec.el.classList.toggle("focused", j === this.focus));
    const target = this.current.list?.el ?? this.current.body;
    if (target && !target.contains(document.activeElement)) {
      target.tabIndex = target.tabIndex < 0 ? 0 : target.tabIndex;
      target.focus();
    }
  }

  /** Focus keys, then the focused list's keys (j/k, Enter, /, n/N); true when handled. */
  key(event, { arrows = true } = {}) {
    const k = event.key;
    const n = this.specs.length;
    if (/^[1-9]$/.test(k) && Number(k) <= n) return this.focusOn(Number(k) - 1), true;
    if (k === "Tab") return this.focusOn((this.focus + (event.shiftKey ? n - 1 : 1)) % n), true;
    if (arrows && (k === "l" || k === "ArrowRight")) return this.focusOn(this.focus + 1), true;
    if (arrows && (k === "h" || k === "ArrowLeft")) return this.focusOn(this.focus - 1), true;
    const list = this.current.list;
    if (list) return list.key(event);
    const body = this.current.body;
    if (k === "j" || k === "k") return body.scrollBy(0, k === "j" ? 40 : -40), true;
    if (k === "G") return body.scrollTo(0, body.scrollHeight), true;
    return false;
  }
}

/** A text body pane: a scrollable `<pre>`. */
export function textPane() {
  return h("div", { class: "scroll" }, h("pre", { class: "text" }));
}

export function setText(pane, ...children) {
  pane.firstChild.replaceChildren(...children.flat());
}

function askToken() {
  const dialog = document.getElementById("dialog");
  if (dialog.open) return;
  const input = h("input", { type: "password", autocomplete: "off", "aria-label": "API token", required: true });
  modal("API token", h("div", {},
    h("p", { class: "note" }, "Paste the token from ~/.local/state/pde/api-token. It stays in this browser."),
    input), [{ label: "Save", value: "save", primary: true }]).then((value) => {
    if (value === "save" && input.value.trim()) {
      localStorage.setItem("pde-token", input.value.trim());
      location.reload();
    }
  });
}

function whichkey(title, entries) {
  const el = document.getElementById("whichkey");
  el.replaceChildren(h("h3", {}, title), h("dl", {}, entries.flatMap(([key, label]) => [h("dt", {}, key), h("dd", {}, label)])));
  el.hidden = false;
}

// --- the shell ---------------------------------------------------------------

let names = [];
let tabs = {};
let goKeys = {};
let current = null;
let pending = null;

const GLOBAL_KEYS = [["g", "go to a tab (g P: projects)"], ["Space", "actions (as in the TUI)"], ["?", "this help"], ["Esc", "close"]];

/** Show a which-key level: `[{key, label, run} | {key, label, children}]`. */
function openLevel(title, entries) {
  pending = entries;
  whichkey(title, entries.map((e) => [e.key === " " ? "Space" : e.key, e.children ? `+${e.label}` : e.label]));
}

function placeholder(name) {
  return {
    mount(root) {
      root.replaceChildren(h("div", { class: "pane" }, h("h2", {}, name),
        h("p", {}, `${name} is not in the web UI yet. Its API is in `,
          h("a", { href: `/docs?token=${encodeURIComponent(token())}`, class: "tone-accent" }, "/docs"), ".")));
    },
    key: () => false,
    keys: [],
  };
}

function show(name) {
  if (!names.includes(name)) name = names.find((n) => !tabs[n].terminal) ?? names[0];
  current?.unmount?.();
  current = tabs[name];
  for (const button of document.querySelectorAll("#bar button")) {
    button.toggleAttribute("aria-current", button.dataset.app === name);
    if (button.dataset.app === name) button.setAttribute("aria-current", "page");
  }
  document.querySelector("#status .where").textContent = name;
  status("");
  if (location.hash !== `#${project}/${name}`) history.replaceState(null, "", `#${project}/${name}`);
  current.mount(document.getElementById("main"));
}

function onKey(event) {
  const help = document.getElementById("whichkey");
  // A key that closed the dialog still bubbles here: it belonged to the dialog.
  if (document.getElementById("dialog").open || event.target.closest("dialog")) return;
  const typing = event.target.closest("input, textarea, select, .xterm");
  if (typing || event.ctrlKey || event.metaKey || event.altKey) {
    if (!typing) current?.key(event);
    return;
  }
  if (pending) {
    if (event.key === "Shift") return;
    const entry = pending.find((e) => e.key === event.key);
    pending = null;
    help.hidden = true;
    event.preventDefault();
    if (entry?.children) openLevel(entry.label, entry.children);
    else entry?.run();
    return;
  }
  if (!help.hidden) {
    help.hidden = true;
    if (event.key === "Escape") return;
  }
  if (event.key === "g") {
    openLevel("go to", [...names.map((n) => ({ key: goKeys[n], label: n, run: () => show(n) })),
      { key: "P", label: "projects", run: () => choose("") }]);
    event.preventDefault();
  } else if (event.key === " " && current?.leader) {
    openLevel("Space", current.leader());
    event.preventDefault();
  } else if (event.key === "?") {
    whichkey("keys", [...GLOBAL_KEYS, ...(current?.keys ?? [])]);
  } else if (current?.key(event)) {
    event.preventDefault();
  }
}

/** The hash is `#<project slug>/<tab>`; another project starts the page afresh. */
export function choose(slug) {
  history.replaceState(null, "", slug ? `#${slug}/` : location.pathname);
  location.reload();
}

/** The first screen: the registered projects; Enter opens one's integrations. */
const picker = {
  mount(root) {
    const list = new List({ label: "projects", render: (p) => [
      h("span", { class: "cell flex" }, p.name), h("span", { class: "cell flex tone-muted" }, p.path),
    ], open: (p) => choose(p.slug), find: true });
    this.panes = new Panes([{ title: "Choose a project", list }]);
    root.replaceChildren(h("div", { class: "app single" }, this.panes.el));
    this.panes.focusOn(0);
    api("/workspace/projects").then((found) => {
      list.set(found);
      status(`${found.length} projects · Enter opens one`);
    }, fail);
  },
  key(event) { return this.panes.key(event); },
  keys: [["j/k", "move"], ["Enter", "open the project"], ["/ n N", "find"]],
};

/** The TUIs that have a web UI here, by the command their layout tab runs. */
const WEB_UI = { fleetui: "agents", gtui: "forge", rtui: "bruno", pantsui: "pants", sentui: "sentry", ntui: "notion" };

/**
 * A layout tab without a web UI (a shell, nvim, lazygit): its command in a terminal on the page,
 * in the project's directory. It keeps running while you switch tabs; Ctrl+] leaves it.
 */
function terminalTab(name) {
  const view = h("section", { class: "pane focused" });
  let live = null;
  const begin = () => {
    const box = h("div", { class: "terminal" });
    view.replaceChildren(h("h2", {}, `${name} · Ctrl+] leaves the terminal`), box);
    live = terminal(box, `/workspace/terminal?${new URLSearchParams({ project, tab: name })}`, {
      onText: (event) => {
        if (!("End" in event)) return;
        live.close();
        live = null;
        view.replaceChildren(h("h2", {}, name), h("p", { class: "empty" }, "It ended. Enter starts it again."));
      },
      onLeave: () => {
        live.term.blur();
        status("Left the terminal: g switches tabs, Enter goes back in.");
      },
    });
  };
  return {
    terminal: true,
    mount(root) {
      root.replaceChildren(h("div", { class: "app single" }, view));
      if (live) {
        live.term.refresh(0, live.term.rows - 1);
        live.term.focus();
      } else if (!view.childElementCount) {
        begin();
      }
    },
    key(event) {
      if (event.key !== "Enter" && event.key !== "i") return false;
      if (live) live.term.focus();
      else begin();
      return true;
    },
    keys: [["Ctrl+]", "leave the terminal"], ["Enter / i", "back into it (or start it again)"]],
  };
}

/** The project's tabs as its zellij layout has them, then the integrations no tab runs. */
async function projectTabs(slug, integrations) {
  const layout = await api(`/workspace/projects/${encodeURIComponent(slug)}/tabs`).catch(() => []);
  const shown = new Set();
  const found = {};
  for (const tab of layout) {
    const run = `${tab.name} ${(tab.argv ?? []).join(" ")}`;
    const tool = Object.keys(WEB_UI).find((t) => new RegExp(`\\b${t}\\b`).test(run));
    const app = tool && integrations.includes(WEB_UI[tool]) ? WEB_UI[tool] : null;
    found[tab.name] = app ? APPS[app] : terminalTab(tab.name);
    if (app) shown.add(app);
  }
  for (const n of integrations) if (!shown.has(n) && !found[n]) found[n] = APPS[n] ?? placeholder(n);
  return found;
}

/** A distinct `g` key per tab: the first letter of its name not taken yet. */
function letters(list) {
  const taken = new Set(["P"]);
  return Object.fromEntries(list.map((n) => {
    const key = [...n, ..."abcdefghijklmnopqrstuvwxyz"].find((c) => /\w/.test(c) && !taken.has(c));
    taken.add(key);
    return [n, key];
  }));
}

async function start() {
  document.getElementById("status").append(
    h("span", { class: "mode" }, "PDE"), h("span", { class: "where" }), h("span", { class: "message" }),
    h("span", { class: "hint" }, "g go · ? keys"));
  if (!token()) return askToken();
  const [slug, name] = decodeURIComponent(location.hash.slice(1)).split("/");
  document.addEventListener("keydown", onKey);
  addEventListener("hashchange", () => {
    const [next, app] = decodeURIComponent(location.hash.slice(1)).split("/");
    if (next !== project) location.reload();
    else show(app);
  });
  const bar = document.getElementById("bar");
  const pick = () => {
    bar.replaceChildren(h("span", { class: "brand" }, "PDE"));
    document.querySelector("#status .where").textContent = "projects";
    current = picker;
    picker.mount(document.getElementById("main"));
  };
  if (!slug) return pick();
  project = slug;
  status(`Starting the integrations in ${slug}…`);
  try {
    tabs = await projectTabs(slug, await api("/integrations"));
    names = Object.keys(tabs);
    goKeys = letters(names);
  } catch (error) {
    // An unknown project (or an old #integration link) falls back to the picker.
    project = "";
    history.replaceState(null, "", location.pathname);
    pick();
    return fail(error);
  }
  bar.append(
    h("button", { class: "brand", title: "Other project (g P)", onclick: () => choose("") }, slug),
    ...names.map((n) => h("button", { "data-app": n, title: tabs[n].terminal ? "terminal" : "web UI", onclick: () => show(n) }, n)),
  );
  show(name);
}

start();
