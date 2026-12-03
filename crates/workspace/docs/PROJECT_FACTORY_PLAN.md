# Project factory (plan)

Plan only. Two parts with one split of responsibility:

- **pde** stays what it is: projects, worktrees, sessions and the tools a
  project session opens, grouped by role: **terminal, ide, forge, factory,
  api, package-manager, observation**. pde also registers a project's
  accounts and sources, because it owns the project registry.
- **FleetUI becomes the factory** and is renamed `factory` (binary, crate
  name, state dir, `.fleetui/` → `.factory/`; the old paths are still read):
  the one place where features and bugs are
  taken in, specified, planned, reviewed and turned into code. Its stages and
  rules are modelled on a software-factory service (stages, gates, required
  actions, duty, tasks). The factory does not talk to such a service; the
  state is its own.

Nothing is hard-wired to one company: where features, bugs, errors and logs
come from, and which accounts read them, is chosen when a project is
registered.

## 1. pde: tools by role

The `full-development` preset and the session tabs are named by role; the
tool behind a role can change without renaming the tab.

| Role              | Tool today                    | Notes                                        |
|-------------------|-------------------------------|----------------------------------------------|
| `terminal`        | shell                         |                                              |
| `ide`             | nvim (+ AI pane)              |                                              |
| `forge`           | gtui, lazygit                 | MRs, CI, review comments                     |
| `factory`         | factory (was fleetui)         | section 4                                    |
| `api`             | rtui (bruno)                  |                                              |
| `package-manager` | pantsui                       | later: cargo / uv / npm per project          |
| `observation`     | sentui, lazydocker, logs      | errors, containers, logs from `sources.logs` |

`ntui` (Notion) leaves the default tabs: Notion becomes a source the factory
reads (section 3), still installable as a tool.

The `full-dev-workflow` preset goes away: its `pde workflow` script (agent →
MR → review → supervised fixes) is what the factory's `dev` and `review`
stages do. The old preset name stays an alias of `full-development`, so saved
projects keep working.

## 2. Where config lives

- `<repo>/.pde/project.yaml`: shared, committed. Providers, hosts, sources,
  key, roles, gates. **No accounts, no secrets.** pde writes it, the
  factory reads it.
- `~/.config/pde/projects.json` (existing registry): adds `profiles` per
  project: which local account to use for each auth step.
- `~/.config/pde/profiles/<name>/`: one named profile per account
  (`work-gitlab`, `personal-github`, `notion-team-a`), reusable by many
  projects. Tokens go to the OS keyring (`secret-tool`), fallback a `0600`
  file. Never into the registry or the repo.
- factory state (today FleetUI's `<state>/workflows/<project-key>/`): grows from one
  active workflow per project to one per feature (section 4).

## 3. Registration (pde)

`projects register` and the TUI Create project form run the same steps.
Step 1 is auth; each later step uses the accounts chosen there.

1. **Accounts**: run every `auth` step from `project.yaml` (below).
2. **Sources**: for each of `features`, `bugs`, `monitoring`, `logs` pick a
   provider and what to read (database, project, label, query, Sentry
   project, log query). Lists come from the accounts of step 1. Each source
   can be left empty.
3. **Key, roles, gates**: key prefix, role → people / forge groups, gates
   (default template, section 4).
4. **Check**: run each step's `validate` again, fetch one item from every
   source as a preview, show a summary, save.

Re-running `projects auth <slug>` repeats step 1 only (expired token, switch
account); `projects sources <slug>` repeats step 2.

### Auth steps

Each step: detect what is already logged in → offer **use \<account\>** /
**log in another** / **pick an existing profile** → validate → save the
profile name for this project.

```yaml
# .pde/project.yaml
key: ABC
auth:
  - id: git
    provider: git-identity
  - id: forge
    provider: gitlab           # or github
    host: gitlab.example.com
  - id: notion
    provider: notion
  - id: sentry
    provider: sentry
    url: https://sentry.example.com
  - id: tracker                # anything without a built-in provider
    provider: custom
    env: TRACKER_TOKEN         # what the tools read
    kind: token                # token | cli
    validate: GET https://tracker.example.com/api/me   # 2xx = ok
sources:
  features:
    - { auth: notion, kind: notion-database, ref: "<picked in step 2>",
        title: Name, description: page }      # field mapping
    - { auth: forge, kind: issues, ref: "group/project", labels: [feature] }
  bugs:
    - { auth: forge, kind: issues, ref: "group/project", labels: [bug] }
    - { auth: tracker, kind: custom, list: "tracker-cli bugs --json" }
  monitoring:
    - { auth: sentry, kind: sentry, org: acme, projects: [api, web] }
  logs:
    - { kind: command, run: "kubectl logs -n abc deploy/api --since={since}" }
    - { kind: loki, url: https://loki.example.com, query: '{app="api"}' }
publish: { auth: forge, kind: wiki, ref: "group/project" }
```

Built-in providers (detect / login / validate / runtime env):

| Provider       | Detect existing                                  | Log in new                                  | Validate                 | Session gets                          |
|----------------|--------------------------------------------------|---------------------------------------------|--------------------------|---------------------------------------|
| `git-identity` | global `user.name/email`, `includeIf` files, identities used in other projects | form: name, email, optional signing key and SSH key | email non-empty | `git config --local user.*`, `core.sshCommand` |
| `github`       | `gh auth status --hostname` (all accounts)       | `gh auth login --hostname` (forge `login_command`) | `gh api user`      | `GH_CONFIG_DIR` of the profile        |
| `gitlab`       | `glab auth status --hostname`                    | `glab auth login --hostname`                | `glab api user`          | `GLAB_CONFIG_DIR` of the profile      |
| `notion`       | `NOTION_TOKEN`, existing notion profiles         | paste integration token                     | `GET /v1/users/me`       | `NOTION_TOKEN`                        |
| `sentry`       | `SENTRY_AUTH_TOKEN`, `~/.sentryclirc` (sentry core `auth()`) | `sentry-cli login` or paste token | `orgs()`            | `SENTRY_AUTH_TOKEN`, `SENTRY_URL`, `SENTRY_ORG` |
| `custom`       | `env` var if set                                 | paste token / run given `login` command     | `validate`               | `env`                                 |

Two accounts on one host (work and personal GitLab) work because each profile
has its own `GLAB_CONFIG_DIR` / `GH_CONFIG_DIR`; glab keeps one account per
host per config dir.

### Source kinds

Every source kind answers the same three calls, so neither the factory nor the
observation tools care where an item lives:

| Call     | Returns                                                      |
|----------|--------------------------------------------------------------|
| `list`   | items: id, title, status, url (features and bugs), or issues / log lines (monitoring, logs) |
| `get`    | one item with its description as Markdown (the spec / bug report) |
| `link`   | attach a branch / MR to the item (comment or field), where the source allows it |

| Kind              | features / bugs | monitoring | logs | Built on                     |
|-------------------|-----------------|------------|------|------------------------------|
| `notion-database` | yes             |            |      | Notion API (notion core)     |
| `issues`          | yes             |            |      | `gh` / `glab` (forge core)   |
| `sentry`          |                 | yes        |      | sentry core                  |
| `loki`            |                 |            | yes  | HTTP query API               |
| `command`         | yes (JSON)      | yes (JSON) | yes  | any CLI; `{since}`, `{query}` placeholders |
| `custom`          | yes             |            |      | `command` + auth env         |

The sources live in a shared crate (`crates/sources`), used by the factory
(features, bugs) and the observation tools (monitoring, logs). The item's
source id becomes the feature key when it has one (`ABC-123`, `#42`);
otherwise the factory assigns `ABC-<n>`.

### Runtime

Opening a project session exports the profile env (table above) into the
tmux/Zellij session, so every tab acts as the project's accounts with no
per-tool setup.

## 4. The factory (today FleetUI)

FleetUI today: agent sessions, communication map, and one **design
workflow** per project (brief → draft → reviews → findings → revise →
approve → plan → tasks run in git worktrees). The factory keeps all of it and
puts it inside a feature lifecycle.

### Feature, task, worktree

- **Feature**: one item from `sources.features` (or a bug from `sources.bugs`
  accepted as a `fix`). `kind` = `feature` | `fix` | `request`, key
  `ABC-123`, an owner, one `stage`. The description stays in the source;
  the factory reads it as the brief.
- **Design workflow**: one per feature (today: one per project).
- **Task**: one planned MR, from `factory plan`: repo, brief, assignee, MR.
  A feature can have tasks in several repos (several pde projects with the
  same `key`).
- **Worktree**: one per task, branch `ABC-123-<task-slug>` (today's task
  worktrees, named after the feature).
- **Several repos**: each pde project keeps its own **copy** of the feature
  (same key and source item, its own stage, tasks only for its repo).
  **Copy to project** copies the feature with its approved design revision
  and plan; after that the copies are independent.

### Stages and gates

Nine stages; at each stage only the legal move(s) can be approved. The
"FleetUI today" column is what already exists for that stage.

| Stage         | Legal move (gate)                | Goes to            | Required actions                     | FleetUI today                 |
|---------------|----------------------------------|--------------------|--------------------------------------|-------------------------------|
| `spec`        | `open_brainstorm`                | `brainstorm`       | description present in the source    | `brief` / `import`            |
| `brainstorm`  | `spec_ready`                     | `planning`         | no open findings / questions         | `draft`, `answer`, `review`, `finding`, `revise`, `approve` |
| `planning`    | `submit_plan`                    | `plan_review`      | ≥1 task with repo, brief, assignee   | `plan`                        |
| `plan_review` | `plan_review` / `plan_send_back` | `dev` / `planning` | —                                    | (new: plan reviewer)          |
| `dev`         | `mr_approved`                    | `review`           | every task has an open MR            | `task run` (+ push, open MR: new) |
| `review`      | `mr_merged`                      | `testing`          | every task's MR merged               | (from `pde workflow`: review, supervised fixes) |
| `testing`     | `qa_signoff`                     | `release`          | tests passed; no open bugs on it     | (new)                         |
| `release`     | `release`                        | (stays) → deployed | no open bugs; deployments done       | (new)                         |
| `release`     | `open_bugfixes` (once deployed)  | `bugfixes`         | no open bugs                         | (new)                         |

`fix` skips `brainstorm` and `plan_review` (`spec` → `planning` → `dev`).
`stages:` in `project.yaml` can drop stages a project does not use (e.g.
`testing`, `release`); their gates go with them.

Rules:

- **Humans decide every gate.** Reviewer and planner agents only advise:
  their output is findings and drafts, never approvals (as the design
  workflow already works: `approve` is the user's).
- **Required actions**: each legal move lists its checks with ticks. A move is
  enabled when every action is ticked by the system or **waived** by a person
  (only authored content: `spec.*`, `plan.*`, `task.mr.*`). Tests and open
  bugs cannot be waived.
- **Duty**: every open action has a person (owner for feature-level rows,
  task assignee for task rows). A row with no person blocks the move and
  cannot be waived. **Working now** = the people on open rows.
- **Separation of duties** (optional): author and earlier approver cannot
  approve. Off when roles collapse to one person.
- **Passage**: the history of stages, replayed from gate decisions (who moved
  it, when, how long it stayed).
- **Open bugs**: a bug from `sources.bugs` can name zero or more origin
  features; while open it blocks `qa_signoff`, `release` and `open_bugfixes`
  on every origin. Accepting it starts one `fix`.
- **Solo projects**: every role is "me" by default, so the stages work
  without the ceremony.

### State

Extends the existing workflow store:

```
<state>/workflows/<project-key>/
  features/<ABC-123>/feature.json     # kind, source, stage, owner, tasks, decisions, waivers, bugs
  features/<ABC-123>/workflow.json    # today's design workflow, one per feature
  features/<ABC-123>/<workflow-id>/   # revisions, reviews, jobs (as today)
```

Passage is replayed from `decisions`; the stage is the result of the last one.
A project's existing single `workflow.json` is migrated to a feature `ABC-1`.

### Factory screens

| Screen        | Shows                                                                    |
|---------------|--------------------------------------------------------------------------|
| Board         | features by stage (from the state + new items in `sources.features`), open bugs |
| Feature       | stage, passage, **Next move** (required actions, duty, approve / waive), the design workflow, tasks |
| Intake        | new items from `sources.features` / `sources.bugs` → start a lifecycle    |
| Agents        | today's agent sessions and communication map                             |

pde's Workspaces pane shows a task worktree with its feature
(`ABC-123 · dev · 2/3 · you`); New worktree stays as it is.

### Gates config

```yaml
# .pde/project.yaml
kinds: [feature, fix, request]
stages: [spec, brainstorm, planning, plan_review, dev, review, testing, release, bugfixes]
roles:
  reviewer: { forge_group: group/reviewers }
gates:
  plan_review: { roles: [tech_lead], min: 1, ai: { mode: advise, actors: [plan-reviewer] } }
  mr_approved: { roles: [reviewer], min: 1, checks: [mr_linked] }
```

### Later: other processes

| Process    | Trigger                                  | Flow                                              |
|------------|------------------------------------------|---------------------------------------------------|
| `bug`      | item in `sources.bugs`, new Sentry issue | link origins → accept (starts a `fix`) or reject  |
| `release`  | features in `release`                    | deployments marked done → deployed                |
| `drift`    | nightly                                  | compare `roles` with forge approver groups        |

## 5. Build order

0. Rename FleetUI → `factory` (crate, binary, install, state dir,
   `.factory/` with fallback to `.fleetui/`); `fleetui` stays a symlink for
   one release.
1. pde: tabs and preset named by role (section 1); `full-dev-workflow` becomes
   an alias of `full-development`; `ntui` out of the default tabs.
2. pde: profiles + keyring store + `git-identity`, `github`, `gitlab`
   providers; Accounts field in Create/Edit project; session env export.
   (`forge` core already has account detection and `login_command`.)
3. `crates/sources`: `list` / `get` / `link`; `issues` and `command` kinds;
   Sources field with preview in pde; `project.yaml` schema validation.
4. Factory: features in the store (one design workflow per feature, migration
   of the existing one); Intake and Board; stage + passage; brief from the
   source item.
5. Factory: gates, required actions, duty, waivers; `plan_review`; tasks
   named after the feature.
6. Factory: `dev` and `review` take over `pde workflow` (push, MR via forge
   core, review, supervised fixes); `link` the MR back to the source item.
   Remove `pde workflow`.
7. `notion-database`, `sentry`, `loki` kinds; observation reads
   `sources.monitoring` / `sources.logs`.
8. `testing`, `release`, bugs from monitoring, drift.

## Open questions

- `project.yaml` committed in the repo, or local only for repos you do not
  own? (Proposed: repo first, fallback `~/.config/pde/projects/<slug>.yaml`.)
- Keyring only, or also `pass` / 1Password CLI as profile stores? (Proposed:
  keyring + `0600` file for now.)
- Lifecycle state is local per machine. Should it also be written back to the
  source item (status field / label per stage), so a team sees it?
