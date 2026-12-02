// forge (gtui): the six work views as a list with a detail pane, the actions
// menu with its forms and live log, filters, pages and the repository.
import { api, copy, events, fail, h, List, menu, modal, spans, status } from "./app.js";

const VIEWS = ["overview", "requests", "issues", "branches", "cicd", "registry"];
const s = { view: "overview", repo: "", page: 1, filters: {}, more: false, path: [], detail: null, focus: "list" };
let root, list, detailList, panes, search;

function query(extra = {}) {
  const params = new URLSearchParams();
  if (s.repo) params.set("repo", s.repo);
  if (Object.keys(s.filters).length) params.set("filters", JSON.stringify(s.filters));
  for (const [key, value] of Object.entries(extra)) {
    if (value != null) params.set(key, typeof value === "string" || typeof value === "number" ? value : JSON.stringify(value));
  }
  const text = params.toString();
  return text ? `?${text}` : "";
}

const base = () => `/forge/work/${s.view}`;

function cells(row) {
  return row.cells.map((cell) => {
    const fixed = typeof cell.width === "object" ? cell.width.fixed : null;
    return h("span", {
      class: `cell tone-${cell.tone} p${cell.priority} ${fixed ? "" : "flex"}`,
      style: fixed ? `width:${fixed}ch` : null,
    }, cell.text);
  });
}

function setFocus(focus) {
  s.focus = focus === "detail" && s.detail ? "detail" : "list";
  panes.list.classList.toggle("focused", s.focus === "list");
  panes.detail.classList.toggle("focused", s.focus === "detail");
  (s.focus === "detail" ? detailList?.el ?? panes.detail : list.el).focus();
}

async function loadList(keep) {
  status(`Loading ${s.view}…`);
  try {
    const page = await api(`${base()}${query({ page: s.page })}`);
    s.more = page.more;
    s.rows = page.rows;
    applySearch(keep);
    status(`${page.rows.length} rows · page ${s.page}${page.more ? " · n next page" : ""}`);
  } catch (error) {
    list.set([]);
    fail(error);
  }
}

function applySearch(keep) {
  const needle = search.value.toLowerCase();
  const rows = needle ? s.rows.filter((row) => row.cells.some((c) => c.text.toLowerCase().includes(needle))) : s.rows;
  list.set(rows, keep && ((row) => row.key === keep));
}

async function openPath(path) {
  status("Opening…");
  try {
    s.detail = await api(`${base()}/detail${query({ path })}`);
    s.path = path;
    drawDetail();
    setFocus("detail");
    status(s.detail.title);
  } catch (error) {
    // Overview rows open the view they name instead of a detail.
    const view = path.length === 1 && path[0].startsWith("overview:") && path[0].slice(9);
    if (VIEWS.includes(view)) return switchView(view);
    fail(error);
  }
}

function drawDetail() {
  const d = s.detail;
  const body = [];
  detailList = null;
  if (!d) {
    panes.detail.replaceChildren(h("h2", {}, "detail"), h("p", { class: "empty" }, "Enter opens the selected row."));
    return;
  }
  if (d.sections.length) {
    const last = s.path.at(-1);
    body.push(h("div", { class: "sections" }, d.sections.map((section, i) =>
      h("button", { "aria-current": String(section.name === last), onclick: () => openSection(section.name) },
        `${i + 1} ${section.name}`))));
  }
  if (d.notice) body.push(h("div", { class: "notice" }, d.notice));
  if (d.body.text) {
    const pre = h("pre", { class: `text ${d.body.text.wrap ? "" : "nowrap"}`, tabindex: "0" },
      d.body.text.lines.map((line) => [...spans(line), "\n"]));
    body.push(h("div", { class: "scroll" }, pre));
    if (d.log) queueMicrotask(() => { pre.parentElement.scrollTop = pre.parentElement.scrollHeight; });
  } else {
    const { header, rows, footer } = d.body.list;
    detailList = new List({ label: "detail rows", render: cells, open: (row) => openPath([...s.path, row.key]) });
    detailList.set(rows);
    body.push(...header.map((line) => h("div", {}, spans(line))), detailList.el, ...footer.map((line) => h("div", {}, spans(line))));
  }
  panes.detail.replaceChildren(h("h2", {}, d.title), ...body);
}

function openSection(name) {
  const names = s.detail.sections.map((section) => section.name);
  const path = names.includes(s.path.at(-1)) ? [...s.path.slice(0, -1), name] : [...s.path, name];
  openPath(path);
}

function back() {
  if (s.focus === "detail" && s.path.length > 1) return openPath(s.path.slice(0, -1));
  s.detail = null;
  s.path = [];
  drawDetail();
  setFocus("list");
}

/** Path of what the actions act on: the open detail, or the selected row. */
function target() {
  if (s.focus === "detail") return detailList?.current ? [...s.path, detailList.current.key] : s.path;
  return list.current ? [list.current.key] : [];
}

async function actions() {
  const path = target();
  try {
    const found = await api(`${base()}/actions${query({ path })}`);
    if (!found.length) return status("No actions here.");
    const name = await menu("Actions", found.map((a) => ({ label: a.name, value: a.name, blocked: a.blocked })));
    if (name) await runAction(path, name);
  } catch (error) {
    fail(error);
  }
}

function field(f) {
  const [kind, value] = Object.entries(f.kind)[0];
  const label = `${f.label}${f.required ? " *" : ""}`;
  const disabled = Boolean(f.unsupported);
  const note = f.unsupported ? h("span", { class: "note" }, f.unsupported) : null;
  switch (kind) {
    case "info":
      return h("p", { class: "note" }, `${f.label}: ${value}`);
    case "toggle":
      return h("label", { class: "inline" }, h("input", { type: "checkbox", name: f.key, checked: value, disabled }), label, note);
    case "choice":
      return h("label", {}, label, h("select", { name: f.key, disabled },
        value.options.map((option, i) => h("option", { selected: i === value.selected }, option))), note);
    case "multi":
      return h("fieldset", { "data-multi": f.key, disabled }, h("legend", {}, label),
        value.options.map((option, i) => h("label", { class: "inline" },
          h("input", { type: "checkbox", value: option, checked: value.chosen[i] }), option)), note);
    case "multiline":
      return h("label", {}, label, h("textarea", { name: f.key, required: f.required, disabled }, value), note);
    default:
      return h("label", {}, label, h("input", {
        name: f.key, value, required: f.required, disabled, type: f.sensitive ? "password" : "text", autocomplete: "off",
      }), note);
  }
}

/** Field values as the core reads them: strings, "true"/"false", comma lists. */
function values(form) {
  const out = {};
  for (const el of form.querySelectorAll("[name]")) {
    if (el.name === "typed") continue;
    out[el.name] = el.type === "checkbox" ? String(el.checked) : el.value;
  }
  for (const set of form.querySelectorAll("[data-multi]")) {
    out[set.dataset.multi] = [...set.querySelectorAll("input:checked")].map((el) => el.value).join(",");
  }
  return out;
}

async function runAction(path, name) {
  const url = `${base()}/actions/${encodeURIComponent(name)}${query({ path })}`;
  const spec = await api(url);
  const form = h("div", {},
    spec.target.length ? h("p", { class: "note" }, spec.target.join(" · ")) : null,
    spec.summary.map((line) => h("div", {}, spans(line))),
    spec.fields.map(field),
    spec.typed ? h("label", {}, `Type ${spec.typed} to confirm`, h("input", { name: "typed", required: true, pattern: spec.typed.replace(/[.*+?^${}()|[\]\\]/g, "\\$&") })) : null,
  );
  const choice = await modal(spec.title, form, [{ label: "Cancel", value: "" }, { label: spec.commit, value: "commit", primary: true }]);
  if (choice !== "commit") return status("Cancelled.");
  const log = h("pre", { class: "log", "aria-live": "polite" });
  const done = modal(spec.activity || spec.title, log);
  let outcome = null;
  try {
    for await (const event of events(url, values(form))) {
      if (event.name === "done") outcome = event.data;
      else if (event.name === "error") throw new Error(event.data?.detail ?? JSON.stringify(event.data));
      else log.append(`${event.data?.text ?? JSON.stringify(event.data)}\n`);
      log.scrollTop = log.scrollHeight;
    }
    log.append(h("span", { class: outcome?.state === "failed" ? "tone-bad" : "tone-good" }, `\n${outcome?.message ?? "Done."}\n`));
    status(outcome?.message ?? "Done.", outcome?.state === "failed" ? "bad" : "good");
  } catch (error) {
    log.append(h("span", { class: "tone-bad" }, `\n${error.message}\n`));
    fail(error);
  }
  await done;
  if (["list", "both", "repos"].includes(spec.refresh)) await loadList(list.current?.key);
  if (["detail", "both"].includes(spec.refresh) && s.detail) await openPath(s.path);
}

async function filters() {
  try {
    const { fields } = await api(`${base()}/filters${query()}`);
    const form = h("div", {}, fields.map((f) => {
      const [kind, value] = Object.entries(f.kind)[0];
      const current = s.filters[f.key];
      if (kind === "choice") {
        return h("label", {}, f.label, h("select", { name: f.key, disabled: Boolean(f.unsupported) },
          value.options.map((option, i) => h("option", { selected: current ? option === current : i === value.selected }, option))));
      }
      return h("label", {}, f.label, h("input", { name: f.key, value: current ?? value, disabled: Boolean(f.unsupported) }));
    }));
    if (await modal(`Filters · ${s.view}`, form, [{ label: "Cancel", value: "" }, { label: "Apply", value: "apply", primary: true }]) !== "apply") return;
    s.filters = Object.fromEntries(Object.entries(values(form)).filter(([, value]) => value !== ""));
    s.page = 1;
    await loadList();
  } catch (error) {
    fail(error);
  }
}

async function chooseRepo() {
  const input = h("input", { value: s.repo, placeholder: "https://github.com/owner/repo", "aria-label": "Repository URL" });
  const body = h("div", {}, h("p", { class: "note" }, "Empty: the checkout pde serve started in."), input);
  if (await modal("Repository", body, [{ label: "Cancel", value: "" }, { label: "Open", value: "open", primary: true }]) !== "open") return;
  s.repo = input.value.trim();
  drawTabs();
  switchView(s.view);
}

function switchView(view) {
  s.view = view;
  s.page = 1;
  s.filters = {};
  s.detail = null;
  s.path = [];
  search.value = "";
  drawTabs();
  drawDetail();
  setFocus("list");
  loadList();
}

function drawTabs() {
  root.querySelector(".tabs").replaceChildren(
    ...VIEWS.map((view, i) => h("button", { "aria-current": String(view === s.view), onclick: () => switchView(view) }, `${i + 1} ${view}`)),
    h("span", { class: "extra" }, s.repo || "this checkout"),
  );
  panes.list.querySelector("h2").textContent = s.view;
}

function url() {
  return s.focus === "detail" ? detailList?.current?.url ?? s.detail?.url : list.current?.url;
}

export default {
  keys: [
    ["1-6", "views"], ["j/k", "move"], ["Enter", "open"], ["Esc", "back"], ["Tab", "list / detail"],
    ["Alt+1-9", "detail section"], ["a", "actions"], ["f", "filters"], ["/", "search"], ["n/p", "next / previous page"],
    ["o", "open in browser"], ["r", "refresh"], ["R", "repository"],
  ],

  // gtui's Space tree; creating repositories, requests and issues stays in the TUI.
  leader: () => [
    { key: " ", label: "Actions", run: actions },
    { key: "v", label: "Views", children: [["o", "Overview"], ["r", "Requests"], ["i", "Issues"], ["b", "Branches"], ["c", "CI/CD"], ["g", "Container Registry"]]
      .map(([key, label], i) => ({ key, label, run: () => switchView(VIEWS[i]) })) },
    { key: "r", label: "Refresh", run: () => { loadList(list.current?.key); if (s.detail) openPath(s.path); } },
    { key: "f", label: "Find", run: () => { search.hidden = false; search.focus(); } },
    { key: "F", label: "Filters", run: filters },
    { key: "y", label: "Yank URL", run: () => copy(url()) },
  ],

  mount(element) {
    root = h("div", { class: "app" }, h("nav", { class: "tabs", "aria-label": "Views" }), h("div", { class: "panes" }));
    search = h("input", { class: "search", placeholder: "/ search", "aria-label": "Search rows", hidden: true,
      oninput: () => applySearch(),
      onkeydown: (event) => {
        if (event.key === "Enter" || event.key === "Escape") {
          if (event.key === "Escape") { search.value = ""; applySearch(); }
          search.hidden = !search.value;
          list.el.focus();
          event.preventDefault();
        }
      } });
    list = new List({ label: "rows", render: cells, open: (row) => row.data !== "message" && openPath([row.key]) });
    panes = {
      list: h("section", { class: "pane focused", onclick: () => setFocus("list") }, h("h2", {}), search, list.el),
      detail: h("section", { class: "pane", onclick: (event) => event.target.closest(".list, pre") && setFocus("detail") }),
    };
    root.querySelector(".panes").append(panes.list, panes.detail);
    element.replaceChildren(root);
    drawTabs();
    drawDetail();
    list.el.focus();
    loadList();
  },

  key(event) {
    const k = event.key;
    if (event.altKey && /^[1-9]$/.test(k)) {
      const section = s.detail?.sections[Number(k) - 1];
      if (section) openSection(section.name);
      return Boolean(section);
    }
    if (/^[1-6]$/.test(k)) return switchView(VIEWS[Number(k) - 1]), true;
    const focused = s.focus === "detail" ? detailList : list;
    if (focused?.key(event)) return true;
    switch (k) {
      case "Escape": case "Backspace": case "h": back(); return true;
      case "Tab": setFocus(s.focus === "list" ? "detail" : "list"); return true;
      case "a": actions(); return true;
      case "f": filters(); return true;
      case "/": search.hidden = false; search.focus(); return true;
      case "n": if (s.more) { s.page += 1; loadList(); } return true;
      case "p": if (s.page > 1) { s.page -= 1; loadList(); } return true;
      case "r": loadList(list.current?.key); if (s.detail) openPath(s.path); return true;
      case "R": chooseRepo(); return true;
      case "o": { const link = url(); if (link) open(link, "_blank", "noopener"); else status("Nothing to open."); return true; }
      default: return false;
    }
  },
};
