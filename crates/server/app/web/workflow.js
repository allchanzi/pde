// The agents design workflow (fleetui's workflow view): the document, findings
// and tasks, with fleetui's keys: W write, R review, A approve, I implement;
// on a finding a/d/u/r accept/defer/undecide/reject, c comment, x include, e resolution, f filter;
// on a task p/r/s/m/d plan/run/stop/merge/discard.
import { api, ask, confirm, fail, h, List, modal, Panes, runLog, setText, status, textPane } from "./app.js";

const RESOLUTIONS = ["needs_changes", "needs_verification", "resolved"];
const FILTERS = { all: () => true, open: (f) => f.decision === "undecided", accepted: (f) => f.decision === "accepted" };
const ALLOWANCE = "This starts provider jobs that use your allowance.";
let panes, findings, tasks, doc, wf = null, filter = "all";

const cell = (text, cls = "flex") => h("span", { class: `cell ${cls}` }, text);
const SEVERITY = { critical: "tone-bad", high: "tone-bad", medium: "tone-warn", low: "tone-muted" };

export async function load() {
  try {
    const shown = await api("/agents/workflow");
    wf = shown.workflow;
    if (shown.load_error) status(shown.load_error, "bad");
    findings.set((wf?.findings ?? []).filter(FILTERS[filter]), (f) => f.id === findings.current?.id);
    tasks.set(wf?.split?.tasks ?? [], (t) => t.number === tasks.current?.number);
    panes.title(0, `Findings · ${filter}`);
    draw();
    if (!wf) status("No design workflow yet: Space Space b starts one from a brief.");
    else status(`${wf.title} · ${wf.findings.length} findings${shown.active ? " · a job is running" : ""}`);
  } catch (error) {
    setText(doc, h("span", { class: "notice" }, error.message));
    fail(error);
  }
}

function draw() {
  if (!wf) return setText(doc, h("span", { class: "tone-muted" }, "No workflow."));
  const f = panes.focus === 0 ? findings.current : null;
  const t = panes.focus === 1 ? tasks.current : null;
  if (f) {
    return setText(doc, h("span", { class: "tone-heading" }, `${f.id} · ${f.title}\n`),
      h("span", { class: "tone-muted" }, `${f.severity} · ${f.perspective} · ${f.decision} · ${f.resolution}${f.include === false ? " · excluded" : ""}\n\n`),
      `${f.explanation}\n\n`, h("span", { class: "tone-accent" }, "Recommendation\n"), `${f.recommendation}\n`,
      f.evidence.length ? [h("span", { class: "tone-accent" }, "\nEvidence\n"), f.evidence.map((e) => `• ${e}\n`)] : [],
      f.reason ? `\nReason: ${f.reason}\n` : "", f.comment ? `\nComment: ${f.comment}\n` : "");
  }
  if (t) {
    return setText(doc, h("span", { class: "tone-heading" }, `#${t.number} ${t.title}\n`),
      h("span", { class: "tone-muted" }, `${JSON.stringify(t.state)} · ${t.branch || "no branch"}\n\n`),
      `${t.instructions}\n`, t.error ? h("span", { class: "tone-bad" }, `\n${t.error}\n`) : "", t.summary ? `\n${t.summary}\n` : "",
      t.log ? [h("span", { class: "tone-accent" }, "\nLog\n"), t.log] : []);
  }
  const questions = wf.exchanges.at(-1);
  setText(doc, h("span", { class: "tone-heading" }, `${wf.title}\n`),
    questions && !questions.sent ? [h("span", { class: "tone-warn" }, "\nQuestions (Space q answers)\n"), questions.questions.map((q) => `• ${q}\n`)] : [],
    "\n", wf.document || wf.brief);
}

/** A job action: confirm the allowance, then stream its job events. */
async function job(title, path, body = {}) {
  if (!await confirm(title, ALLOWANCE, "Start")) return;
  await runLog(title, `/agents/workflow/${path}`, { ...body, confirm: true });
  load();
}

async function post(path, body = {}, done = "Done.") {
  try {
    await api(`/agents/workflow/${path}`, { method: "POST", body });
    status(done, "good");
    load();
  } catch (error) {
    fail(error);
  }
}

async function brief() {
  const v = await ask("New workflow from a brief", [
    { name: "brief", label: "Brief", type: "textarea", required: true },
    { name: "document", label: "Existing document (optional)", type: "textarea" },
    { name: "evidence", label: "Evidence (optional)", type: "textarea" },
  ], "Start");
  if (v) post("brief", { ...v, confirm: true }, "Workflow started.");
}

async function importDoc() {
  const v = await ask("Import a document", [
    { name: "document", label: "Document", type: "textarea", required: true },
    { name: "evidence", label: "Evidence (optional)", type: "textarea" },
  ], "Import");
  if (v) post("import", v, "Imported.");
}

async function answers() {
  const pending = wf?.exchanges.at(-1);
  if (!pending || pending.sent) return status("No open questions.");
  const v = await ask("Answers", pending.questions.map((q, i) => ({ name: `a${i}`, label: q, type: "textarea" })), "Send");
  if (v) job("Answers", "answers", { answers: pending.questions.map((_, i) => v[`a${i}`]) });
}

async function request(title, path) {
  const v = await ask(title, [{ name: "request", label: "Request", type: "textarea", value: wf?.request_draft ?? "" }], "OK");
  if (!v) return;
  if (path === "revise") job(title, path, v);
  else post(path, { ...v, confirm: true }, "Exported.");
}

async function retry() {
  const attempts = wf?.attempts ?? [];
  if (!attempts.length) return status("No review attempt to retry.");
  const v = await ask("Retry review", [{ name: "attempt", label: "Attempt", type: "select", options: attempts.map((a) => a.id), value: attempts.at(-1).id }], "Retry");
  if (v) job("Retry", "retry", v);
}

async function sure(title, text, path, done) {
  if (await confirm(title, text, title)) post(path, { confirm: true }, done);
}

// --- findings ----------------------------------------------------------------

async function change(body) {
  const f = findings.current;
  if (!f) return status("Select a finding.");
  try {
    await api(`/agents/workflow/findings/${encodeURIComponent(f.id)}`, { method: "POST", body });
    load();
  } catch (error) {
    fail(error);
  }
}

async function reject() {
  const v = await ask("Reject finding", [{ name: "reason", label: "Reason", type: "textarea", required: true }], "Reject");
  if (v) change({ decision: "rejected", reason: v.reason });
}

async function comment() {
  const v = await ask("Comment", [{ name: "comment", label: "Comment", type: "textarea", value: findings.current?.comment }], "Save");
  if (v) change(v);
}

function cycleFilter() {
  const names = Object.keys(FILTERS);
  filter = names[(names.indexOf(filter) + 1) % names.length];
  load();
}

// --- tasks -------------------------------------------------------------------

async function taskAction(action) {
  const t = tasks.current;
  if (action === "plan") return job("Plan tasks", "plan");
  if (!t) return status("Select a task.");
  if (action === "stop") return post(`tasks/${t.number}/stop`, {}, "Stopping.");
  const text = { run: "Run an agent and the task's checks in a worktree?", merge: "Merge the task into your checkout?",
    discard: "Delete the task's worktree and branch?" }[action];
  if (!await confirm(`${action} #${t.number}`, text, action)) return;
  await runLog(`${action} #${t.number}`, `/agents/workflow/tasks/${t.number}/${action}`, { confirm: true });
  load();
}

async function revision() {
  const n = wf?.revisions.at(-1)?.number;
  if (n == null) return status("No revision yet.");
  try {
    const { text } = await api(`/agents/workflow/revisions/${n}`);
    modal(`Revision ${n}`, h("pre", { class: "log" }, text));
  } catch (error) {
    fail(error);
  }
}

export const keys = [
  ["1-3", "findings / tasks / document"], ["W R A I", "write / review / approve / implement"],
  ["a d u r", "accept / defer / undecide / reject a finding"], ["c x e f", "comment / include / resolution / filter"],
  ["p r s m d", "plan / run / stop / merge / discard a task"], ["b", "the brief and document"],
];

export const leader = () => [
  { key: "b", label: "New from a brief", run: brief }, { key: "i", label: "Import a document", run: importDoc },
  { key: "D", label: "Draft (author)", run: () => job("Draft", "draft") }, { key: "q", label: "Answer questions", run: answers },
  { key: "R", label: "Review", run: () => job("Review", "review") }, { key: "t", label: "Retry review", run: retry },
  { key: "v", label: "Revise", run: () => request("Revise", "revise") },
  { key: "e", label: "Export feedback", run: () => request("Export feedback", "feedback/export") },
  { key: "W", label: "Write the document", run: () => sure("Write", "Write the document into the project?", "write", "Written.") },
  { key: "k", label: "Accept risks", run: () => sure("Accept risks", "Accept the open findings' risks?", "accept-risks", "Risks accepted.") },
  { key: "A", label: "Approve", run: () => sure("Approve", "Approve this revision?", "approve", "Approved.") },
  { key: "I", label: "Implement (plan tasks)", run: () => taskAction("plan") },
  { key: "n", label: "Latest revision", run: revision }, { key: "S", label: "Stop the running job", run: () => post("stop", {}, "Stopping.") },
];

export function mount() {
  findings = new List({ label: "findings", render: (f) => [
    cell(f.id, SEVERITY[f.severity] ?? "tone-muted"), cell(f.title), cell(f.decision, "tone-muted"),
  ], select: draw, open: () => panes.focusOn(2), find: true });
  tasks = new List({ label: "tasks", render: (t) => [cell(`#${t.number}`, "tone-accent"), cell(t.title), cell(JSON.stringify(t.state), "tone-muted")],
    select: draw, open: () => panes.focusOn(2), find: true });
  doc = textPane();
  panes = new Panes([{ title: "Findings", list: findings }, { title: "Tasks", list: tasks }, { title: "Document", body: doc }], "workflow");
  panes.focusOn(0);
  load();
  return panes.el;
}

export function key(event) {
  const k = event.key;
  const before = panes.focus;
  if (panes.key(event)) {
    if (panes.focus !== before) draw();
    return true;
  }
  switch (k) {
    case "W": sure("Write", "Write the document into the project?", "write", "Written."); return true;
    case "R": job("Review", "review"); return true;
    case "A": sure("Approve", "Approve this revision?", "approve", "Approved."); return true;
    case "I": taskAction("plan"); return true;
    case "b": panes.focusOn(2); setText(doc, wf?.document || wf?.brief || "No workflow."); return true;
  }
  if (panes.focus === 0) {
    switch (k) {
      case "a": change({ decision: "accepted" }); return true;
      case "d": change({ decision: "deferred" }); return true;
      case "u": change({ decision: "undecided" }); return true;
      case "x": change({ include: findings.current?.include === false }); return true;
      case "e": change({ resolution: RESOLUTIONS[(RESOLUTIONS.indexOf(findings.current?.resolution) + 1) % 3] }); return true;
      case "c": comment(); return true;
      case "f": cycleFilter(); return true;
      case "r": reject(); return true;
    }
  }
  if (panes.focus === 1) {
    const action = { p: "plan", r: "run", s: "stop", m: "merge", d: "discard" }[k];
    if (action) return taskAction(action), true;
  }
  if (k === "r") return load(), true;
  return false;
}
