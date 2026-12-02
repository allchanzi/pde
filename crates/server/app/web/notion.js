// notion (notui): places (inbox, pinned, recent, workspace), the items of the
// open place, and the open page's blocks, with the TUI's keys: x toggle, a add,
// - parent, o open, y yank, r refresh; Space g/n/p/, as in the TUI.
import { api, ask, copy, fail, h, List, openWeb, Panes, status } from "./app.js";

let panes, places, items, blocks, state = {}, page = null;
const stack = [];

const cell = (text, cls = "flex") => h("span", { class: `cell ${cls}` }, text);
const enc = encodeURIComponent;

async function loadState() {
  try {
    state = await api("/notion/state");
    places.set([
      { label: "Inbox", open: () => state.inbox ? openRef(state.inbox) : status("No inbox yet: , on a data source sets it.") },
      { label: "Pinned", open: () => show({ title: "Pinned", refs: state.pinned }) },
      { label: "Recent", open: () => show({ title: "Recent", refs: state.recent }) },
      { label: "Workspace", open: () => show({ title: "Workspace", kind: "workspace" }) },
      { label: "Data sources", open: () => show({ title: "Data sources", kind: "data-sources" }) },
    ]);
  } catch (error) {
    fail(error);
  }
}

/** Show a place in [2]: refs from the state, or items the API lists. */
async function show(place, push = true) {
  if (push && items.place) stack.push(items.place);
  items.place = place;
  panes.title(1, place.title);
  if (place.refs) return items.set(place.refs.map((r) => ({ ...r, database: false, url: "" }))), panes.focusOn(1);
  status(`Loading ${place.title}…`);
  try {
    const params = new URLSearchParams({ kind: place.kind });
    if (place.arg) params.set("arg", place.arg);
    const found = await api(`/notion/items?${params}`);
    items.set(found.items);
    panes.focusOn(1);
    status(`${found.items.length} items${found.next ? " (first page)" : ""}`);
  } catch (error) {
    fail(error);
  }
}

async function openRef(ref) {
  if (ref.database) {
    try {
      ref = await api(`/notion/databases/${enc(ref.id)}/data_source`);
    } catch (error) {
      return fail(error);
    }
  }
  if (ref.data_source) return show({ title: ref.title, kind: "data-source", arg: ref.id, data_source: ref.id });
  openPage(ref);
}

async function openPage(ref) {
  page = ref;
  panes.title(2, ref.title || "Page");
  try {
    const found = await api(`/notion/blocks/${enc(ref.id)}/children`);
    blocks.set(found.blocks);
    panes.focusOn(2);
  } catch (error) {
    fail(error);
  }
}

function renderBlock(b) {
  const box = b.checked == null ? "" : b.checked ? "☑ " : "☐ ";
  const fold = b.has_children ? (b.expanded ? "▾ " : "▸ ") : "";
  return [cell(`${"  ".repeat(b.depth)}${fold}${box}${b.text || b.label}`, `flex ${b.link ? "tone-accent" : b.read_only ? "tone-muted" : ""}`)];
}

async function openBlock(b) {
  if (b.link) return openRef({ id: b.link[0], title: b.text, database: b.link[1], data_source: false });
  if (!b.has_children) return;
  const at = blocks.items.indexOf(b);
  const list = [...blocks.items];
  if (b.expanded) {
    let end = at + 1;
    while (end < list.length && list[end].depth > b.depth) end++;
    list.splice(at + 1, end - at - 1);
    b.expanded = false;
  } else {
    try {
      const found = await api(`/notion/blocks/${enc(b.id)}/children`);
      list.splice(at + 1, 0, ...found.blocks.map((c) => ({ ...c, depth: c.depth + b.depth + 1 })));
      b.expanded = true;
    } catch (error) {
      return fail(error);
    }
  }
  blocks.set(list, (x) => x === b);
}

function parent() {
  if (!stack.length) return status("At the top.");
  show(stack.pop(), false);
}

async function toggle() {
  try {
    if (panes.focus === 2) {
      const b = blocks.current;
      if (b?.checked == null || b.read_only) return status("Not a to-do.");
      const now = await api(`/notion/blocks/${enc(b.id)}/toggle`, { method: "POST", body: { checked: !b.checked, last_edited: b.last_edited } });
      Object.assign(b, now);
      blocks.set(blocks.items, (x) => x === b);
    } else {
      const item = items.current;
      const [property, value] = Object.entries(item?.object?.properties ?? {}).find(([, p]) => p.type === "checkbox") ?? [];
      if (!property) return status("No checkbox on this item.");
      await api(`/notion/pages/${enc(item.id)}/toggle`, { method: "POST",
        body: { property, checked: !value.checkbox, last_edited: item.object.last_edited_time } });
      await show(items.place, false);
    }
    status("Toggled.", "good");
  } catch (error) {
    fail(error);
  }
}

/** A new page in `dataSource` (the inbox when null), with a field per writable property. */
async function add(dataSource) {
  const id = dataSource ?? state.inbox?.id;
  if (!id) return status(dataSource === undefined ? "Open a data source first." : "No inbox yet.");
  try {
    const { props, skipped, schema } = await api(`/notion/data_sources/${enc(id)}/capture`);
    const fields = props.map(([name, type]) => {
      const options = schema[name]?.[type]?.options?.map((o) => o.name);
      return options && type !== "multi_select"
        ? { name, label: name, type: "select", options: ["", ...options] }
        : { name, label: name, note: type === "title" ? "" : type, required: type === "title" };
    });
    if (skipped.length) fields.push({ type: "note", label: `Not editable here: ${skipped.join(", ")}` });
    fields.push({ name: "body", label: "Body", type: "textarea" });
    const values = await ask("New item", fields, "Create");
    if (!values) return;
    const { body, ...rest } = values;
    await api("/notion/pages", { method: "POST", body: { data_source_id: id, body, values: Object.fromEntries(Object.entries(rest).filter(([, v]) => v)) } });
    status("Created.", "good");
    if (items.place?.data_source === id) show(items.place, false);
  } catch (error) {
    fail(error);
  }
}

const selected = () => (panes.focus === 2 ? page : items.current);

async function pin() {
  const target = selected();
  if (!target?.id) return status("Select a page.");
  try {
    const { pinned } = await api("/notion/pins", { method: "POST", body: { id: target.id, data_source: Boolean(target.data_source) } });
    status(pinned ? "Pinned." : "Unpinned.", "good");
    loadState();
  } catch (error) {
    fail(error);
  }
}

async function setInbox() {
  const target = items.current;
  if (!target?.data_source) return status("Select a data source.");
  try {
    state = await api("/notion/inbox", { method: "POST", body: { id: target.id } });
    status(`Inbox: ${state.inbox.title}`, "good");
  } catch (error) {
    fail(error);
  }
}

async function search() {
  const values = await ask("Search workspace", [{ name: "q", label: "Text" }], "Search");
  if (values) show({ title: `Search · ${values.q}`, kind: "search", arg: values.q });
}

function children() {
  if (!page) return status("Open a page first.");
  show({ title: `Children · ${page.title}`, kind: "children", arg: page.id });
}

const url = () => (panes.focus === 2 ? blocks.current?.url ?? page?.url : items.current?.url);
const NO_FILTERS = "Filters are only in the TUI.";

export default {
  keys: [
    ["1-3", "places / items / page"], ["Tab h/l", "move between panes"], ["j/k", "move"], ["Enter", "open / expand"],
    ["-", "parent"], ["x", "toggle to-do / checkbox"], ["a", "add item here"], ["o", "open in Notion"], ["y", "yank URL"],
    ["r", "refresh"], ["/ n N", "find"],
  ],

  leader: () => [
    { key: " ", label: "Actions", run: () => status("Use the keys under Space.") },
    { key: "s", label: "Search workspace", run: search },
    { key: "g", label: "Go", children: [
      { key: "i", label: "Inbox", run: () => places.items[0].open() }, { key: "p", label: "Pinned", run: () => places.items[1].open() },
      { key: "r", label: "Recent", run: () => places.items[2].open() }, { key: "u", label: "Parent", run: parent },
      { key: "c", label: "Child pages in [2]", run: children },
    ] },
    { key: "n", label: "New", children: [
      { key: "i", label: "Inbox item", run: () => add(null) }, { key: "a", label: "Item in this data source", run: () => add(items.place?.data_source) },
    ] },
    { key: "x", label: "Toggle to-do / checkbox", run: toggle }, { key: "p", label: "Pin / unpin page", run: pin },
    { key: "r", label: "Refresh", run: () => show(items.place, false) }, { key: "f", label: "Find", run: () => panes.current.list?.find() },
    { key: "F", label: "Filters", run: () => status(NO_FILTERS) }, { key: ",", label: "Use this data source as Inbox", run: setInbox },
    { key: "o", label: "Open web", run: () => openWeb(url()) }, { key: "y", label: "Yank URL", run: () => copy(url()) },
  ],

  mount(element) {
    places = new List({ label: "places", render: (p) => [cell(p.label)], open: (p) => p.open(), find: true });
    items = new List({ label: "items", render: (i) => [
      cell(i.data_source ? "▤" : i.database ? "▦" : "▢", "tone-muted"), cell(i.title || "Untitled"),
    ], open: openRef, find: true });
    blocks = new List({ label: "blocks", render: renderBlock, open: openBlock, find: true });
    panes = new Panes([{ title: "Places", list: places }, { title: "Items", list: items }, { title: "Page", list: blocks }], "notion");
    element.replaceChildren(h("div", { class: "app single" }, panes.el));
    panes.focusOn(0);
    loadState();
  },

  key(event) {
    if (panes.key(event)) return true;
    switch (event.key) {
      case "-": parent(); return true;
      case "x": toggle(); return true;
      case "a": add(items.place?.data_source); return true;
      case "o": openWeb(url()); return true;
      case "y": copy(url()); return true;
      case "r": if (items.place) show(items.place, false); else loadState(); return true;
      case "F": status(NO_FILTERS); return true;
      default: return false;
    }
  },
};
