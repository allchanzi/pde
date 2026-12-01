// PDE web: the TUIs' panes in a browser, over the `pde serve` API.
// Shared pieces live here (API calls, event streams, lists, dialogs, keys);
// each integration is a module with `mount(root)`, `key(event)` and `keys`.
import forge from "./forge.js";
import agents from "./agents.js";

const APPS = { forge, agents };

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
  const response = await fetch(path, {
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

/** POST `body` to `path` and yield its Server-Sent Events as `{name, data}`. */
export async function* events(path, body) {
  const response = await fetch(path, { method: "POST", headers: headers(true), body: JSON.stringify(body ?? {}) });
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

/** A keyboard list: j/k or arrows move, Home/G jump, Enter opens; mouse works too. */
export class List {
  constructor({ label, render, open, select }) {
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
      buttons.map((b) => h("button", { value: b.value, class: b.primary ? "primary" : "", type: "submit" }, b.label))),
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
let current = null;
let leader = false;

const GLOBAL_KEYS = [["g", "go to an integration"], ["?", "this help"], ["Esc", "close"]];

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
  if (!names.includes(name)) name = names.find((n) => APPS[n]) ?? names[0];
  current?.unmount?.();
  current = APPS[name] ?? placeholder(name);
  for (const button of document.querySelectorAll("#bar button")) {
    button.toggleAttribute("aria-current", button.dataset.app === name);
    if (button.dataset.app === name) button.setAttribute("aria-current", "page");
  }
  document.querySelector("#status .where").textContent = name;
  status("");
  if (location.hash !== `#${name}`) history.replaceState(null, "", `#${name}`);
  current.mount(document.getElementById("main"));
}

function onKey(event) {
  const help = document.getElementById("whichkey");
  if (document.getElementById("dialog").open) return;
  const typing = event.target.closest("input, textarea, select, .xterm");
  if (typing || event.ctrlKey || event.metaKey || event.altKey) {
    if (!typing) current?.key(event);
    return;
  }
  if (leader) {
    leader = false;
    help.hidden = true;
    const name = names.find((n) => n[0] === event.key);
    if (name) show(name);
    event.preventDefault();
    return;
  }
  if (!help.hidden) {
    help.hidden = true;
    if (event.key === "Escape") return;
  }
  if (event.key === "g") {
    leader = true;
    whichkey("go to", names.map((n) => [n[0], n]));
    event.preventDefault();
  } else if (event.key === "?") {
    whichkey("keys", [...GLOBAL_KEYS, ...(current?.keys ?? [])]);
  } else if (current?.key(event)) {
    event.preventDefault();
  }
}

async function start() {
  document.getElementById("status").append(
    h("span", { class: "mode" }, "PDE"), h("span", { class: "where" }), h("span", { class: "message" }),
    h("span", { class: "hint" }, "g go · ? keys"));
  if (!token()) return askToken();
  try {
    names = await api("/integrations");
  } catch (error) {
    return fail(error);
  }
  document.getElementById("bar").append(
    h("span", { class: "brand" }, "PDE"),
    ...names.map((name) => h("button", { "data-app": name, onclick: () => show(name) }, name)),
  );
  document.addEventListener("keydown", onKey);
  addEventListener("hashchange", () => show(location.hash.slice(1)));
  show(location.hash.slice(1));
}

start();
