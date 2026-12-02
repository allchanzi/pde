// pants (pantsui): version, goals, targets, output and runs, with the TUI's keys:
// t/r tests under the selection, A all visible, a/T affected, R refresh, v view, Enter on a goal runs it.
import { api, confirm, events, fail, h, List, Panes, setText, status, textPane } from "./app.js";

const VIEWS = {
  all: () => true,
  tests: (t) => t.is_test,
  cached: (t) => t.cache_state === "CachedSuccess",
  "cached failures": (t) => t.cache_state === "CachedFailure",
  running: (t) => running.has(t.spec),
  "needs run": (t) => t.cache_state === "NeedsRun",
};
let panes, version, goals, targets, output, runs, all = [], affected = null, view = "all", shown = null;
const running = new Set();

const cell = (text, cls = "flex") => h("span", { class: `cell ${cls}` }, text);

function mark(t) {
  if (running.has(t.spec)) return cell("…", "tone-warn");
  return { CachedSuccess: cell("✓", "tone-good"), CachedFailure: cell("✗", "tone-bad"), NeedsRun: cell("•", "tone-warn") }[t.cache_state]
    ?? cell(" ", "tone-muted");
}

function showTargets() {
  const visible = (affected ?? all).filter(VIEWS[view]);
  targets.set(visible, (t) => t.spec === targets.current?.spec);
  panes.title(2, `Targets · ${affected ? "affected" : view} (${visible.length})`);
}

async function load(refresh = false) {
  status(refresh ? "Refreshing targets…" : "Loading…");
  try {
    const [v, g, t] = await Promise.all([
      api("/pants/version").catch((e) => e.message),
      api("/pants/goals"),
      refresh ? api("/pants/targets/refresh", { method: "POST" }) : api("/pants/targets"),
    ]);
    setText(version, `pants ${v}`);
    goals.set(g);
    all = t;
    showTargets();
    status(`${t.length} targets · ${g.length} goals`);
  } catch (error) {
    fail(error);
  }
}

function showRun(run) {
  shown = run;
  const tone = run.state === "running" ? "tone-warn" : run.state === "passed" ? "tone-good" : "tone-bad";
  setText(output, h("span", { class: tone }, `${run.title} · ${run.state}\n\n`),
    run.lines.map((l) => h("span", { class: l.err ? "tone-bad" : "" }, `${l.text}\n`)));
  output.scrollTop = output.scrollHeight;
}

/** Stream one run into the Runs list; the output pane follows the run shown. */
async function start(title, path, body, specs = []) {
  const run = { title, state: "running", lines: [] };
  runs.set([run, ...runs.items]);
  specs.forEach((s) => running.add(s));
  showRun(run);
  try {
    for await (const { name, data } of events(path, body)) {
      if (name === "stdout" || name === "stderr") run.lines.push({ text: data.line, err: name === "stderr" });
      else if (name === "done") run.state = data.success ? "passed" : `failed (exit ${data.exit_code ?? "?"})`;
      else if (name === "error") throw new Error(data.message);
      if (shown === run) showRun(run);
    }
  } catch (error) {
    run.state = "error";
    run.lines.push({ text: error.message, err: true });
    fail(error);
  }
  specs.forEach((s) => running.delete(s));
  runs.set(runs.items, (r) => r === runs.current);
  if (shown === run) showRun(run);
  status(`${title}: ${run.state}`, run.state === "passed" ? "good" : "bad");
  await load();
}

const test = (spec) => start(`test ${spec}`, "/pants/targets/test", { spec }, [spec]);

function runSelected() {
  const spec = targets.current?.spec;
  if (!spec) return status("Select a target.");
  test(spec);
}

async function runAll(list = targets.items) {
  if (!list.length) return status("No targets.");
  if (list.length > 1 && !await confirm("Run targets", `Run ${list.length} targets?`, "Run")) return;
  list.forEach((t) => test(t.spec));
}

async function runGoal() {
  const goal = goals.current;
  if (!goal) return status("Select a goal.");
  const spec = targets.current?.spec ?? "::";
  if (!await confirm(`pants ${goal.name}`, `Run pants ${goal.name} ${spec}? ${goal.description}`, "Run")) return;
  start(`${goal.name} ${spec}`, "/pants/goals/run", { goal: goal.name, specs: [spec], confirm: true }, [spec]);
}

async function loadAffected() {
  const spec = targets.current?.spec ?? "::";
  status(`Finding tests affected by ${spec}…`);
  try {
    affected = await api(`/pants/targets/affected?spec=${encodeURIComponent(spec)}`);
    showTargets();
    status(`${affected.length} affected tests · v shows all again`);
  } catch (error) {
    fail(error);
  }
}

async function runAffected() {
  if (!affected) await loadAffected();
  if (affected) runAll(affected);
}

function cycleView() {
  const names = Object.keys(VIEWS);
  if (affected) affected = null;
  else view = names[(names.indexOf(view) + 1) % names.length];
  showTargets();
  status(`Targets view: ${view}`);
}

export default {
  keys: [
    ["1-5", "version / goals / targets / output / runs"], ["Tab h/l", "move between panes"], ["j/k", "move"],
    ["t r", "tests under the selection"], ["A", "all visible targets"], ["a", "load affected tests"], ["T", "run affected tests"],
    ["R", "refresh targets"], ["v", "cycle target view"], ["Enter", "run goal / show run"], ["/ n N", "find"],
  ],

  leader: () => [
    { key: "f", label: "Filter targets", run: () => targets.find() }, { key: "v", label: "Cycle target view", run: cycleView },
    { key: "R", label: "Refresh targets", run: () => load(true) }, { key: "t", label: "Tests under selection", run: runSelected },
    { key: "r", label: "Run", children: [
      { key: "t", label: "Tests under selection", run: runSelected },
      { key: "a", label: "All visible targets", run: () => runAll() },
      { key: "g", label: "Selected goal", run: runGoal },
    ] },
    { key: "a", label: "Affected", children: [
      { key: "l", label: "Load affected tests", run: loadAffected },
      { key: "r", label: "Run affected tests", run: runAffected },
    ] },
  ],

  mount(element) {
    version = textPane();
    output = textPane();
    goals = new List({ label: "goals", render: (g) => [cell(g.name, "tone-accent"), cell(g.description, "flex tone-muted")], open: runGoal, find: true });
    targets = new List({ label: "targets", render: (t) => [mark(t), cell(t.spec)], open: runSelected, find: true });
    runs = new List({ label: "runs", render: (r) => [cell(r.state, r.state === "passed" ? "tone-good" : "tone-warn"), cell(r.title)], open: showRun });
    panes = new Panes([
      { title: "Version", body: version }, { title: "Goals", list: goals }, { title: "Targets", list: targets },
      { title: "Output", body: output }, { title: "Runs", list: runs },
    ], "pants");
    element.replaceChildren(h("div", { class: "app single" }, panes.el));
    panes.focusOn(2);
    load();
  },

  key(event) {
    if (panes.key(event)) return true;
    switch (event.key) {
      case "o": if (runs.current) showRun(runs.current); return true;
      case "t": case "r": runSelected(); return true;
      case "A": runAll(); return true;
      case "a": loadAffected(); return true;
      case "T": runAffected(); return true;
      case "R": load(true); return true;
      case "v": cycleView(); return true;
      default: return false;
    }
  },
};
