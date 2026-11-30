# gtui

Spoločná TUI aplikácia na správu GitHub a GitLab repozitárov cez `gh` a `glab`, s klávesovým ovládaním v štýle Vim.

Pracovné pohľady: repozitáre, PR/MR, issues, CI/CD a Container Registry (GHCR a GitLab Container Registry).

[UX špecifikácia a wireframy](docs/UX_DESIGN.md) pokrývajú obrazovky, klávesy, režimy, workflow, rozdiely providerov a integráciu s externými nástrojmi.

## Spustenie

```sh
cargo run -- .                                        # git checkout v aktuálnom adresári
cargo run -- --repo https://github.com/team/payments  # konkrétny repozitár
cargo run -- --help
```

Prihlásenie zostáva v `gh auth login` / `glab auth login`. V gtui ho spustíš cez `Space Space → Authenticate`; gtui pri tom odovzdá terminál CLI. Lokálny stav (pinned, recent, zvolený remote pre checkout, priradenie providera neznámemu hostu) je v `$XDG_STATE_HOME/gtui/state.json`.

## Externý review nástroj

Akcia `Review in editor` je dostupná po nastavení `GTUI_REVIEW_COMMAND` na spustiteľný súbor integračného nástroja. Hodnota je názov príkazu alebo cesta k nemu, bez shellových argumentov. gtui mu odovzdá argumenty `workflow review --repository URL --provider github|gitlab --request NUMBER` a počas jeho behu uvoľní terminál. Bez nastavenia je akcia zablokovaná s vysvetlením.

Integračný nástroj môže cez `gtui --workflow-snapshot --repository URL --provider github|gitlab --request NUMBER` načítať JSON review vo formáte `gtui.review/v1`. Inline komentár odošle cez `gtui --workflow-comment --snapshot FILE --file INDEX --line INDEX --body-file FILE`; indexy začínajú od nuly a gtui pred odoslaním opäť overí revíziu requestu. Konzumenti starších snapshotov musia načítať nový snapshot a používať nový identifikátor formátu.

Build nevyžaduje susedné checkouty. Zdieľané závislosti sú pripnuté na publikovaný commit; terminálové helpery vrátane výberu textu sú súčasťou `vendor/tuikit`.

## Stav implementácie

Implementovaná je etapa **M0 — čítanie** zo [sekcie 12](docs/UX_DESIGN.md#12-etapy-dodania):

- štyri číslované panely, rozloženia 120 × 32 / 80 × 24 / 40 × 10 a stav „Enlarge terminal“; pri zmene veľkosti sa zachová fokus, kurzor aj otvorený detail
- kontext (hosty a účty z konfigurácie gh/glab, pinned, recent, current directory s výberom remote), repozitáre so stránkovaním a čiastočnými chybami hostov
- Requests (PR/MR) s detailom, konverzáciou, checks a read-only diffom; Issues s konverzáciou a doloženými related requests
- CI/CD: runs/pipelines, workflows, jobs (GitLab stages ako nadpisy), logy s FOLLOW, environments a história deploymentov
- Container Registry: GHCR packages/verzie (Linked/Owner scope, `UNLINKED`) a GitLab registry/tagy, digest a kopírovanie image/digest/pull reference
- `/` hľadanie (smartcase, `n/N`, Wrapped, nulové zhody blokujú Enter), filtre `F` s explicitným `[Apply]`, `Load more`, refresh so stabilným ID
- Space which-key, vyhľadateľná paleta, kontextová pomoc a footer generované z jednej deklarácie akcií; Activity, Settings (len na čítanie), web/clipboard (OSC 52 cez SSH a tmux)

Implementovaná je aj etapa **M1 — denné ovládanie**:

- repozitáre: New repository (create a voliteľný clone sú dve sledované fázy, pri zlyhaní klonu sa ponúkne `Retry clone`), Clone do neexistujúcej alebo prázdnej cesty, Edit settings (opis, website, visibility, default branch; zapisujú sa len zmenené polia)
- PR/MR: Comment, Edit, Review (GitHub) / Approve a Revoke approval (GitLab), Close/Reopen, Checkout (pri zmenenom pracovnom strome sa zablokuje), New pull/merge request; Merge s režimom now/auto, metódou a voliteľným zmazaním source branch, viazaný na skontrolovaný head SHA (nový commit vráti na review; Merged, Auto-merge enabled a Queued sú odlíšené)
- issues: Comment, Edit (existujúce labels cez picker so Space, milestone, assignees), Close s dôvodom, Reopen, New issue (na GitLabe aj confidential)
- CI/CD: Run pipeline/dispatch (prijatý dispatch sa nezamieňa so spusteným behom), Rerun run / failed jobs / job, GitLab Retry job a Retry failed jobs, Cancel, Run manual job („Deploy to …“), Download artifact
- Registry: Pull image cez Docker/Podman so skutočným endpointom enginu (pri neznámom je pull zablokovaný), referenciou digest/tag a platformou; overenie v image store; Login to registry; Delete version (GHCR, pri viacerých tagoch treba zadať meno image) a Delete tag (GitLab) s opätovnou kontrolou digestu
- spoločné: Review pred zápisom, potvrdenia s Cancel ako prvým fokusom, oneskorené odomknutie commit tlačidla a zahodenie nahromadených klávesov, lokálne drafty (Keep editing / Save draft / Discard), Edit externally (`E`, cez `$VISUAL`/`$EDITOR`), Activity so živým výstupom a zrušením lokálneho procesu, ochrana pri quit počas zápisu, nedokončené zápisy po násilnom ukončení sa pri ďalšom štarte označia ako UNKNOWN

Panel `[3]` má záložky **Pull/Merge requests | Issues | Branches | CI/CD | Registry**; prepínajú sa klávesmi `[` a `]` (Overview ostáva v `Space v o`). Branches ukazujú default/protected/merged stav a posledný commit (GitLab triedi podľa poslednej zmeny, GitHub v poradí API).

**Agent task (review threads → AI agent).** Detail PR/MR má sekciu `Details: Review threads` (GitHub GraphQL `reviewThreads`, GitLab resolvable discussions) s diff kontextom. Akcia `Prepare agent task` (Space Space) vyberie nevyriešené thready, overí, že head sa od Review nezmenil, stiahne `refs/pull/N/head` / `refs/merge-requests/N/head` a vytvorí samostatný worktree `<checkout>-pr-N` (detached na head SHA) vedľa lokálneho checkoutu. Tvoj checkout sa nemení; existujúci worktree so zmenami sa nikdy neprepíše. Do worktree zapíše agent-agnostické zadanie `.gtui/task.md` a `.gtui/task.json` (formát `gtui.review-task/v1`; `.gtui/` je v `info/exclude`) a skopíruje prompt. Agent spustený v tom worktree má zapísať `.gtui/result.json`. gtui nič necommituje, nepushuje ani neresolvuje.

Timeout zápisu sa hlási ako `Outcome unknown`, draft sa zachová a nič sa automaticky neopakuje. M2 a integrácia s externým správcom pracovných prostredí zatiaľ nie sú implementované.

Lokálne overenie:

```sh
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
```

Testy pokrývajú aj priložené terminálové helpery. Nenahrádzajú manuálne overenie SSH, tmux/Zellij, rôznych terminálov, enterprise hostov ani vzdialených zápisových operácií.

## Štruktúra

Cargo workspace s tromi balíkmi v `crates/`:

```
crates/forge/core/   knižnica bez UI: features/<slice> (context, repositories, requests, issues,
                    branches, cicd, registry) volajú gh/glab; shared/ (identity, CLI runner,
                    zmluva riadkov a detailov doc.rs, action specs, filtre, lokálny stav);
                    work.rs skladá slices pre všetky front endy (zoznamy, Enter, akcie)
crates/forge/api/    knižnica: `gtui_api::router(ApiState)` → axum Router, JSON + SSE
app/                jediný binárny balík `gtui`
  src/main.rs       bez príkazu → TUI, s príkazom → CLI, `serve` → API
  src/ui/tui/       panely, klávesy, formuláre, vstupné polia, téma, clipboard, renderovanie
  src/ui/cli/       clap príkazy
```

Vertical Slice Architecture ostáva: slices sa navzájom nevolajú, `forge-core` nezávisí od ratatui/crossterm/tuikit/clap/axum (`cargo tree -p forge-core -e normal` ich neobsahuje). Inštalácia z PDE: `./install.sh forge`.

## CLI

Bez príkazu `gtui` otvorí TUI ako doteraz (`gtui [PATH]`, `gtui --repo URL`). Príkazy pracujú s repozitárom z `--repo URL`, inak s remote checkoutu v aktuálnom adresári; `--json` dáva strojový výstup.

```sh
gtui hosts                                   # známe hosty
gtui account github.com                      # účet, ktorý používa gh/glab
gtui repos --host github.com --page 2
gtui filters requests                        # kľúče filtrov a ich hodnoty
gtui list requests -f state=Closed -f author=alex
gtui show requests request:42                # Enter na riadku (kľúč z prvého stĺpca `list`)
gtui show requests request:42 Diff           # ďalší kľúč: riadok detailu alebo názov sekcie
gtui actions requests request:42             # akcie ako v Space Space
gtui run requests request:42 -a Comment --set body="Looks good"         # ukáže formulár a Review, nič nepošle
gtui run requests request:42 -a Comment --set body="Looks good" --yes   # pošle, výstup streamuje
```

`run` bez `--yes` nič nezapíše; povinné polia a napísané potvrdenia (`--set confirm=…`) sa kontrolujú rovnako ako vo formulári. Akcie, ktoré odovzdávajú terminál (login do registry), ostávajú len v TUI. Overview (`overview`) ponúka akcie repozitára z `[2]` (Edit settings, Clone, New repository).

## HTTP API

```sh
gtui serve                        # http://127.0.0.1:7880, --addr na zmenu
```

Bez autentifikácie, preto štandardne len na localhoste; server odmieta cudzí `Host` (DNS rebinding) a POST bez `Content-Type: application/json` (CSRF z prehliadača). Spoločné query parametre `/work/{view}`: `repo` (URL), `page`, `filters` (JSON objekt), `path` (JSON pole kľúčov ako pri `gtui show`). `{view}` je `overview`, `requests`, `issues`, `branches`, `cicd` alebo `registry`.

| Metóda | Cesta | Výsledok |
|---|---|---|
| GET | `/hosts` | známe hosty |
| GET | `/hosts/{host}/account` | login účtu |
| GET | `/hosts/{host}/repos?page=&filters=` | repozitáre hostu |
| GET | `/work/{view}?repo=&page=&filters=` | stránka riadkov |
| GET | `/work/{view}/filters?repo=` | filtre a predvolené hodnoty |
| GET | `/work/{view}/detail?…&path=` | detail (Enter po `path`) |
| GET | `/work/{view}/actions?…&path=` | názvy akcií |
| GET | `/work/{view}/actions/{name}?…&path=` | pripravený formulár, nič neposiela |
| POST | `/work/{view}/actions/{name}?…&path=` | vykoná akciu; telo = hodnoty polí (JSON), odpoveď SSE |

SSE udalosti: `log` (`{"text": …}`) počas behu, na konci `done` (výsledok) alebo `error` (`{"kind": …, "detail": …}`).

```sh
R='repo=https%3A%2F%2Fgithub.com%2Fteam%2Fapp'
curl -s "http://127.0.0.1:7880/work/requests?$R&filters=%7B%22state%22%3A%22Closed%22%7D"
curl -s "http://127.0.0.1:7880/work/requests/actions?$R&path=%5B%22request%3A42%22%5D"
curl -N -X POST -H 'Content-Type: application/json' -d '{"body":"Looks good"}' \
  "http://127.0.0.1:7880/work/requests/actions/Comment?$R&path=%5B%22request%3A42%22%5D"
```
