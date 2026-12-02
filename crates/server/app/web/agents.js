// agents (fleetui): recorded sessions, a live terminal attached to a running
// one (the same supervisor the TUI attaches to), and the design workflow.
import { api, at, fail, h, List, modal, status, token } from "./app.js";
import * as flow from "./workflow.js";

const s = { tab: "sessions", attached: null };
let root, list, pane, term, fit, socket, resizing;

function ago(seconds) {
  const age = Date.now() / 1000 - seconds;
  if (age < 90) return "now";
  if (age < 5400) return `${Math.round(age / 60)}m`;
  if (age < 129600) return `${Math.round(age / 3600)}h`;
  return `${Math.round(age / 86400)}d`;
}

function row(session) {
  const where = session.cwd.split("/").filter(Boolean).slice(-2).join("/");
  return [
    h("span", { class: `cell ${session.running ? "tone-good" : "tone-muted"}`, style: "width:2ch" }, session.running ? "●" : "○"),
    h("span", { class: "cell tone-accent", style: "width:7ch" }, session.provider),
    h("span", { class: "cell flex" }, where),
    h("span", { class: "cell tone-muted p2", style: "width:12ch" }, session.state),
    h("span", { class: "cell tone-muted", style: "width:5ch" }, ago(session.updated)),
  ];
}

async function load() {
  try {
    const sessions = await api("/agents/sessions");
    list.set(sessions, (session) => session.id === s.attached);
    status(`${sessions.filter((x) => x.running).length} running · ${sessions.length} recorded`);
  } catch (error) {
    fail(error);
  }
}

function detach() {
  socket?.close();
  term?.dispose();
  socket = term = fit = null;
  s.attached = null;
  pane.replaceChildren(h("h2", {}, "terminal"), h("p", { class: "empty" }, "Enter attaches to a running session."));
}

function sendSize() {
  if (socket?.readyState === WebSocket.OPEN) socket.send(JSON.stringify({ Resize: [term.rows, term.cols] }));
}

function attach(session) {
  if (!session.running) return status("Not running: resume it from fleetui.", "bad");
  detach();
  s.attached = session.id;
  const box = h("div", { class: "terminal" });
  pane.replaceChildren(h("h2", {}, `${session.provider} · ${session.cwd}`), box);
  term = new Terminal({
    cursorBlink: true,
    fontFamily: getComputedStyle(document.body).fontFamily,
    fontSize: 14,
    theme: { background: "#181825", foreground: "#cdd6f4" },
  });
  fit = new FitAddon.FitAddon();
  term.loadAddon(fit);
  term.open(box);
  fit.fit();
  // Ctrl+] leaves the terminal like telnet; everything else goes to the agent.
  term.attachCustomKeyEventHandler((event) => {
    if (event.type === "keydown" && event.ctrlKey && event.key === "]") {
      list.el.focus();
      status("Left the terminal; Enter or t goes back.");
      return false;
    }
    return true;
  });
  const scheme = location.protocol === "https:" ? "wss" : "ws";
  socket = new WebSocket(`${scheme}://${location.host}${at(`/agents/sessions/${session.id}/attach`)}?token=${encodeURIComponent(token())}`);
  socket.binaryType = "arraybuffer";
  const ws = socket;
  socket.onopen = () => { sendSize(); term.focus(); status("Attached · Ctrl+] leaves the terminal · d detaches"); };
  socket.onmessage = ({ data }) => {
    if (ws !== socket) return;
    if (data instanceof ArrayBuffer) return term.write(new Uint8Array(data));
    const event = JSON.parse(data);
    const [name, value] = typeof event === "string" ? [event, null] : Object.entries(event)[0];
    if (name === "Snapshot") {
      term.reset();
      term.write(Uint8Array.from(value.screen));
    } else if (name === "Size") {
      const [rows, cols] = value;
      if (rows !== term.rows || cols !== term.cols) term.resize(cols, rows);
    } else if (name === "Clients") {
      status(`Attached · ${value} client${value === 1 ? "" : "s"} · Ctrl+] leaves the terminal`);
    } else if (name === "End") {
      const ended = `Session ended${value.code != null ? ` (exit ${value.code})` : ""}${value.error ? `: ${value.error}` : ""}`;
      load().then(() => status(ended));
    } else if (name === "Error") {
      status(value, "bad");
    }
  };
  socket.onclose = () => { if (ws === socket) status("Detached."); };
  term.onData((text) => socket?.readyState === WebSocket.OPEN && socket.send(new TextEncoder().encode(text)));
  term.onBinary((text) => socket?.readyState === WebSocket.OPEN && socket.send(Uint8Array.from(text, (c) => c.charCodeAt(0))));
}

async function stop() {
  if (!s.attached) return status("Attach to the session first.");
  const body = h("p", {}, "Stop the agent? Closing the page or detaching keeps it running; this ends it.");
  if (await modal("Stop session", body, [{ label: "Cancel", value: "" }, { label: "Stop", value: "stop", primary: true }]) === "stop") {
    socket.send(JSON.stringify("Stop"));
  }
}

function drawTabs() {
  root.querySelector(".tabs").replaceChildren(
    ...["sessions", "workflow"].map((tab, i) =>
      h("button", { "aria-current": String(tab === s.tab), onclick: () => showTab(tab) }, `${i + 1} ${tab}`)),
  );
}

function showTab(tab) {
  s.tab = tab;
  drawTabs();
  detach();
  const panes = root.querySelector(".panes");
  if (tab === "workflow") {
    panes.style.gridTemplateColumns = "1fr";
    panes.replaceChildren(flow.mount());
  } else {
    panes.style.gridTemplateColumns = "";
    panes.replaceChildren(list.el.parentElement, pane);
    list.el.focus();
    load();
  }
}

const SESSION_KEYS = [
  ["1-2", "sessions / workflow"], ["j/k", "move"], ["Enter", "attach"], ["t", "back to the terminal"],
  ["Ctrl+]", "leave the terminal"], ["d", "detach (the agent keeps running)"], ["S", "stop the agent"], ["r", "refresh"],
];

export default {
  get keys() {
    return s.tab === "workflow" ? [["Space w / g", "workflow / sessions"], ["Space Space", "workflow actions"], ...flow.keys] : SESSION_KEYS;
  },

  leader: () => [
    { key: "g", label: "Agents", run: () => showTab("sessions") },
    { key: "w", label: "Design workflow", run: () => showTab("workflow") },
    { key: "r", label: "Back to terminal", run: () => term ? term.focus() : status("Attach to a session first.") },
    ...(s.tab === "workflow" ? [{ key: " ", label: "Workflow actions", children: flow.leader() }] : []),
  ],

  mount(element) {
    root = h("div", { class: "app" }, h("nav", { class: "tabs", "aria-label": "Agents views" }), h("div", { class: "panes wide" }));
    list = new List({ label: "sessions", render: row, open: attach });
    pane = h("section", { class: "pane" });
    root.querySelector(".panes").append(h("section", { class: "pane focused" }, h("h2", {}, "sessions"), list.el), pane);
    element.replaceChildren(root);
    resizing = new ResizeObserver(() => {
      clearTimeout(resizing.timer);
      resizing.timer = setTimeout(() => { if (fit) { fit.fit(); sendSize(); } }, 120);
    });
    resizing.observe(pane);
    showTab(s.tab);
  },

  unmount() {
    detach();
    resizing?.disconnect();
  },

  key(event) {
    if (s.tab === "workflow") return flow.key(event);
    if (event.key === "1" || event.key === "2") return showTab(event.key === "1" ? "sessions" : "workflow"), true;
    if (s.tab === "sessions" && list.key(event)) return true;
    switch (event.key) {
      case "t": term?.focus(); return Boolean(term);
      case "d": if (s.attached) { detach(); load(); } return true;
      case "S": stop(); return true;
      case "r": load(); return true;
      default: return false;
    }
  },
};
