# gtui — návrh TUI pre gh a glab

Stav: návrh pred implementáciou, 9. november 2026. Jazyk rozhrania: angličtina, rovnako ako v sprievodných aplikáciách. Dokumentácia návrhu je po slovensky. Príklady používajú fiktívne dáta.

## 1. Zámer a rozsah

`gtui` je spoločné pracovisko pre vzdialené GitHub a GitLab repozitáre: nájsť projekt, vytvoriť alebo klonovať repozitár, upraviť jeho nastavenia, spracovať PR/MR a issues, ovládať CI/CD a spravovať container repository cez príslušné CLI. Samostatné pracovné pohľady sú Overview, Requests, Issues, CI/CD a Container Registry.

Predpokladáme každodennú prácu vývojára v terminálovom pracovnom prostredí, často v tmux alebo Zellij, na lokálnom stroji aj cez SSH. Najčastejšie workflow sú kontrola PR/MR a CI v aktuálnom projekte a prechod medzi osobným GitHubom a firemným GitLabom. Správa nastavení repozitára je menej častá. Ide o pracovné predpoklady, nie výsledky merania používateľov.

Lokálne staging, commits a riešenie konfliktov zostávajú v existujúcom lokálnom git nástroji. `gtui` poskytne otvorenie lokálneho projektu a checkout PR/MR s kontrolou pracovného stromu. Branch/worktree workflow sa môže integrovať s externým správcom pracovných prostredí v ďalšej etape.

Výstupom tejto fázy je interakčná špecifikácia. Návrh nevyberá nový framework, neinštaluje závislosti a nemení susedné projekty.

## 2. Interakčný kontrakt

| Oblasť | Pravidlá pre gtui |
| --- | --- |
| Navigácia | `j/k`, `gg/G`, číslované panely, `h/l`, lokálne `Esc`; `Ctrl+c` nerobí quit. |
| Režimy a akcie | `NORMAL/INSERT/SEARCH`, `Space` which-key, `Space Space` Actions, viditeľný režim a prefix, lokálna pomoc. |
| Hľadanie a filtre | `/` hľadá, `n/N` prechádzajú zhody, `F` otvorí filtre; výnimky sú uvedené nižšie. |
| Operácie | Oddelený výstup, história operácií, odovzdanie terminálu interaktívnemu procesu a návrat s obnovením stavu. |
| Vzhľad | Catppuccin Mocha, plain footer, minimum 40 × 10. |

Ovládanie je samostatnou súčasťou gtui a nevyžaduje checkout ani konfiguráciu inej aplikácie. PTY režim patrí iba odovzdanému procesu.

## 3. Kontext, kurzor a cieľ akcie

Štyri panely majú stále čísla, aj keď sa pri zmenšení skryjú ich telá:

| Panel | Obsah | Čo robí Enter |
| --- | --- | --- |
| `[1] Context` | All hosts, host + účet, pripnuté a nedávne repozitáre, aktuálny lokálny projekt | Potvrdí rozsah zoznamu repozitárov a presunie fokus do `[2]`. |
| `[2] Repositories` | Provider, namespace/názov, visibility, archive stav, lokálna cesta ak existuje | Aktivuje repozitár, načíta jeho pracovný zoznam a presunie fokus do `[3]`. |
| `[3] Work` | Pohľad `Overview`, `Pull requests` / `Merge requests`, `Issues`, `CI/CD` alebo `Container Registry` | Otvorí označený objekt v `[4]` a presunie doň fokus. |
| `[4] Details` | Náhľad alebo otvorený detail: opis, diskusia, diff, checks, jobs/log, deployment, image/tag/digest | Aktivuje explicitne označený odkaz, podobjekt alebo tlačidlo; obyčajný text nič nespustí. |

**Fokus** určuje príjemcu klávesov. Zobrazuje ho `>` v titulku panelu a výraznejší okraj. **Kurzor** je riadok označený `>` v zozname. **Aktívny repozitár** je projekt potvrdený cez Enter; jeho riadok má navyše `*` a jeho úplná identita je v hlavičke. **Otvorený objekt** je konkrétne PR/MR, issue, CI/CD objekt alebo image/verzia/tag, na ktoré smeruje detail.

Pohyb v `[1]` alebo `[2]` nemení aktívny repozitár. Zmena rozsahu v `[1]` mení iba zoznam `[2]`; hlavička `[3]` naďalej pomenúva aktívny projekt. Ak je mimo nového rozsahu, pri zozname sa objaví `Active repository outside this scope`. Enter na novom repozitári je jednoznačný moment prepnutia.

Pohyb v `[3]` aktualizuje pasívny náhľad `[4]`, ale nepresúva fokus. Enter vytvorí záznam návratu a otvorí detail. Jeho cieľ zostáva stabilný počas otvoreného formulára alebo menu. Oneskorená odpoveď pre iný repozitár alebo starý kurzor nesmie prepísať nový detail.

Akcia z `[2]` sa týka repozitára pod kurzorom; akcia z `[3]` riadka pod kurzorom v aktívnom projekte; akcia z `[4]` otvoreného objektu. Kontextové menu aj formulár vždy vypíšu cieľ. `[1]` ponúka iba akcie kontextu a účtu. Globálna paleta zachytí tento cieľ pri otvorení.

MVP pracuje s jedným objektom naraz. Neobsahuje multiselect ani vizuálny výber riadkov. Space je v NORMAL pracoviska vždy leader, `v` nie je výberový režim. Lokálny label picker je výnimka s vlastnou nápovedou. Prípadné budúce hromadné akcie vyžadujú samostatný návrh.

### Obsah pracovných pohľadov a detailu

Overview v `[3]` je zoznam položiek Repository summary, Requests, Issues, CI/CD a Container Registry. Enter na summary otvorí údaje repozitára v `[4]`; ostatné položky prepnú `[3]` na príslušný pohľad. Summary uvádza opis, URL, visibility/archive stav, default branch, dostupné oprávnenia a lokálne cesty. Requests a Issues zobrazujú ID, title, native state, autora a aktualizáciu; Requests navyše stav review/checks. CI/CD zobrazuje native typ a ID behu, ref, výsledok a čas; v pohľade Environments názov prostredia a posledný známy deployment. Registry zobrazuje image repository/package, dostupné tagy/verzie a poslednú aktualizáciu. Nedostupné údaje majú `UNKNOWN`, nie zavádzajúci nulový počet.

Detail rozlišuje **text** (`j/k` scrolluje, Enter bez efektu) a **zoznam** (`j/k` presúva kurzor, Enter otvorí riadok). Tento typ je v titulku. Paleta ponúkne pomenované sekcie `Details: Summary`, `Details: Conversation`, `Details: Diff files` a `Details: Checks` podľa objektu; prepnutie sekcie zachová históriu a presunie fokus do `[4]`. Tab vždy mení hlavný panel, nie sekciu. Conversation je zoznam komentárov s otvorením textu; Checks zoznam checkov/odkazov na run. Run má zoznam jobs a job otvorí textový log. `d` otvorí zoznam súborov diffu, Enter zobrazí text zvoleného súboru. Každé otvorenie sa dá vrátiť cez Esc/Ctrl+o bez straty pozície; najprv sa však ruší lokálne vyhľadávanie. Externý check bez interného detailu má explicitný riadok Open web.

## 4. Obrazovky a terminálové rozmery

Široká obrazovka má ľavý stĺpec široký 34 buniek a zvyšok pre pracovný zoznam a detail. Kontext má 7 riadkov; zvyšok ľavého stĺpca dostanú repozitáre. Pravý stĺpec delí telo približne 45 : 55. Dva horné riadky určujú aktívny cieľ a stav dát, dva spodné režim a kontextové akcie.

### Pracovisko, 120 × 32

```text
gtui | github.com/team/payments | GitHub / personal
Requests | branch feature/retry | last updated 14:32 | no operations running
+-[1] Context -------------------++-> [3] Pull requests - team/payments -----------------------------------------------+
|  All hosts                     ||OPEN - review requested - 30 loaded - more available                                |
|  GitHub / personal             ||                                                                                    |
|  GitLab / work                 ||> #42  Retry failed payments       REVIEW   PASS   alex    12m                      |
|  Pinned repositories           ||  #41  Update API schema           DRAFT    WAIT   nina     1h                      |
|  Current directory             ||  #39  Fix webhook signature       REVIEW   FAIL   sam      3h                      |
+--------------------------------+|                                                                                    |
+-[2] Repositories --------------+|  [Enter] Load more                                                                 |
|  * GH team/payments     PRIVATE||                                                                                    |
|    GH team/website      PUBLIC ||                                                                                    |
|    GL platform/payments PRIVATE||                                                                                    |
|    GL platform/gateway  PRIVATE||                                                                                    |
|                                |+------------------------------------------------------------------------------------+
|4 loaded - end of results       |+-[4] Preview - PR #42 - text -------------------------------------------------------+
|                                ||Retry failed payments                                                               |
|* active repository             ||alex - feature/retry -> main - head a83f29d                                         |
|GH github.com                   ||                                                                                    |
|GL gitlab.example.com           ||Checks: PASS 3/3        Reviews: 1 approval                                         |
|                                ||Merge status: READY    Updated: 14:32                                               |
|                                ||                                                                                    |
|                                ||Retry transient failures with exponential backoff.                                  |
|                                ||                                                                                    |
|                                ||[Enter] Details (from list)     [d]iff    [c]omment    [M] merge                    |
|                                ||                                                                                    |
|                                ||                                                                                    |
|                                ||                                                                                    |
|                                ||                                                                                    |
+--------------------------------++------------------------------------------------------------------------------------+
NORMAL | focus 3 | cursor PR #42 | /retry [1/7] loaded only | READY
[Enter] details  [[ ]] tabs  [d]iff  [c]omment  [M] merge  [r]efresh  [F] filters  …  [Space] menu  [?] help
```

Príklad: fokus `[3]`, kurzor PR #42, aktívny repozitár `github.com/team/payments`; `[4]` je zatiaľ iba náhľad. `PASS/FAIL/WAIT` sú textové stavy, nie iba farebné bodky.

### Kompaktné pracovisko, 80 × 24

```text
gtui | github.com/team/payments | GitHub / personal
Requests | last updated 14:32 | READY
[1] Context: All hosts
[2] Repositories: * GH team/payments | 4 loaded
+-> [3] Pull requests ---------------------------------------------------------+
|OPEN - review requested - 30 loaded - more available                          |
|> #42 Retry failed payments          REVIEW  PASS  alex  12m                  |
|  #41 Update API schema              DRAFT   WAIT  nina   1h                  |
|  #39 Fix webhook signature          REVIEW  FAIL  sam    3h                  |
|                                                                              |
|  [Enter] Load more                                                           |
|                                                                              |
|                                                                              |
|                                                                              |
+------------------------------------------------------------------------------+
+-[4] Preview - PR #42 - text -------------------------------------------------+
|Retry failed payments                                                         |
|feature/retry -> main | head a83f29d                                          |
|Checks PASS 3/3 | Reviews 1 approval | Merge READY                            |
|                                                                              |
|Retry transient failures with exponential backoff.                            |
+------------------------------------------------------------------------------+
NORMAL | focus 3 | PR #42 | READY
[Enter] Details  [d]iff  [c]omment  [Space] menu  [?] Help
```

### Minimum, 40 × 10

```text
GH team/payments | Requests
[1] [2] [3] [4] | focus 3
+-> [3] Pull requests -----------------+
|OPEN | 30 loaded | more available     |
|> #42 Retry failed payments  PASS     |
|  #41 Update API schema      WAIT     |
|  #39 Fix webhook signature  FAIL     |
+--------------------------------------+
NORMAL | PR #42 | READY
[Enter] Open [Space] menu [?] Help
```

### Reakcia na zmenu veľkosti

| Rozmer | Rozloženie |
| --- | --- |
| Šírka ≥ 110 a výška ≥ 28 | Štyri panely v dvoch stĺpcoch ako vo wireframe. |
| Ostatné rozmery ≥ 80 × 24 | Kontext a repozitáre zbalené na dva titulkové riadky. `[3]` a `[4]` pod sebou; fokusovaný z nich dostane približne 60 % dostupnej výšky. Fokus `[1]` alebo `[2]` otvorí jeho telo na celú obsahovú plochu a ostatné panely nechá ako titulky. |
| Šírka 40–79 alebo výška 10–23 | Jediný fokusovaný panel, jeden spoločný prepínač `[1] [2] [3] [4]`, skrátená hlavička, status a help hint. Rovnaké čísla/Tab zostávajú funkčné. |
| Šírka < 40 alebo výška < 10 | `Enlarge terminal — minimum 40 x 10`. Skryté akcie sú neaktívne. `q` iba požiada o odchod; pri drafte či zápise treba zväčšiť terminál na zobrazenie dialógu. `Esc` nerobí quit. |

Pri resize zostane fokus, objekt, kurzor, scroll, draft aj vrstva dialógov. Zatvorenie detailu na úzkej obrazovke vráti panel `[3]`. Rozloženie sa nesmie riadiť indexom novo vytvoreného widgetu.

Názov repozitára v zozname sa skracuje v strede namespace; číslo PR/MR a stav zostávajú. Detail zalamuje prózu, diff a log zachovávajú riadky a majú horizontálny posun cez Left/Right. `h/l` stále mení panel. Formulárové vstupy sa posúvajú za kurzorom. Plný cieľ akcie sa v potvrdení zalomí a nikdy sa významovo neodreže.

Catppuccin Mocha nadväzuje na ostatné aplikácie: cyan fokus, blue navigácia, green úspech, yellow čakanie a red chyba. Navyše vždy textové označenia. Základ nepotrebuje Nerd Font; footer rešpektuje `TUI_FOOTER_PLAIN=1`. Šírka sa počíta v terminálových bunkách vrátane CJK a kombinujúcich znakov. Animácie sú voliteľné; počas hľadania alebo čítania neprichádza preskakovanie kurzora.

## 5. Klávesový kontrakt

Poradie spracovania: odovzdaný terminál → najvyšší dialóg/pomoc → textový vstup → čakajúci prefix → fokusovaný widget → aplikácia. Pri textovom vstupe sa bežné písmená, čísla, medzery a interpunkcia vždy zapisujú; nevykonávajú akcie na pozadí.

### Navigácia v NORMAL

| Kláves | Akcia | Rozsah a poznámka |
| --- | --- | --- |
| `j/k`, Up/Down | Posun riadka alebo scroll textu | Fokusovaný panel, bez wrap na okrajoch. |
| `gg/G`, Home/End | Prvý/posledný načítaný riadok | Rešpektuje aktívne filtre. `G` nespúšťa stiahnutie všetkých stránok. |
| `Ctrl+u/d`, `Ctrl+b/f`, PgUp/PgDn | Polstrana/celá strana | Fokusovaný panel; menu a help používajú vlastnú výšku. |
| `Tab` / `Shift+Tab` | Ďalší/predchádzajúci panel | Cyklus 1 → 2 → 3 → 4. Nie história ani zmena typu dát. |
| `1–4` | Priamy fokus panelu | Platí iba v NORMAL pracoviska; v modale sa neprepína pozadie. |
| `h/l` | Predchádzajúci/nasledujúci panel | Rovnaké poradie ako Tab, bez wrap. Žiadne zmeny typu dát ani checkout. |
| `Ctrl+h/j/k/l` | Fokus podľa geometrie | Voliteľné aliasy iba v širokom rozložení; inde správa „needs the wide layout; use Tab or 1-4“. tmux ich môže zachytiť. |
| `[` / `]` | Predchádzajúca/ďalšia záložka `[3]` | Footer ukazuje `[[ ]] tabs`, keď je aktívny repozitár; aktívna záložka má značku `▸`. |
| `Enter` | Otvoriť/aktivovať | Podľa tabuľky panelov; nikdy implicitne merge, delete ani rerun. |
| `Ctrl+o` | Naspäť v otvorených detailoch | Obnoví aj pôvodný fokus a scroll. Jednoduchý alias je `Esc`. |
| `/`, `n/N` | Hľadať, ďalší/predchádzajúci výsledok | Lokálne načítané dáta; nemení množinu riadkov. |
| `F` | Otvoriť filtre | `[2]`, `[3]` a vnorené zoznamy jobs, deployments či image verzií v `[4]`. V textovom detaile je nedostupné s dôvodom. |
| `Space` | Otvoriť which-key | Žiadny výber riadka. |
| `?` | Kontextová pomoc | Scrollovateľná, s aktuálnymi platnými skratkami. |
| `Esc` | Zrušiť lokálny stav/naspäť | Najprv prefix alebo highlight, potom otvorený poddetail; na koreni bez efektu. Nikdy quit. |
| `q`, `Space q` | Zatvoriť/požiadať o quit | Najprv lokálny modal alebo otvorený detail; na koreni quit, s ochranou draftu a zápisu. |
| `Ctrl+c` | Zrušiť lokálny vstup alebo čítanie | Nerobí quit ani automatický remote CI cancel. Pri zápise pozri životný cyklus operácií. |

`gg`: prvé `g` zobrazí `g …`, druhé vykoná pohyb. Čakanie nemá timeout, rovnako ako `tuikit::NavKeys`. Esc prefix zruší. Iný navigačný kláves zruší prefix a vykoná svoj pohyb; akčný kláves prefix iba zruší a musí sa stlačiť znova. Jediné `g` nemá ďalšiu akciu. Po zmene fokusu sa prefix ruší. Counts a Vim operátory MVP nepotrebuje.

Left/Right v textovom diffe a logu posúvajú obsah horizontálne; inde sú aliasom `h/l` medzi panelmi. V bežnom paneli šípky nemenia doménový stav. Toto lokálne prvenstvo sa uvádza v help daného widgetu. Vstupy a dialógy majú vlastné editačné a výberové šípky.

### Priame kontextové akcie

| Kláves/hint | Kontext | Výsledok |
| --- | --- | --- |
| `[r]efresh` | Pracovisko | Obnoviť dáta fokusovaného panelu, bez straty kurzora. |
| `[a]dd` | `[2]`; `[3]` Requests/Issues | Formulár nového repozitára alebo PR/MR/issue podľa titulku. V CI/CD, Registry a v detaile nie je viazané. |
| `[e]dit` | Repo; PR/MR; issue | Editovateľné podporované polia a uloženie draftu formulára. |
| `[o]pen web` | Repo alebo objekt | Otvoriť URL v browseri. Enter naďalej otvára TUI detail. |
| `[y]ank URL` | Repo alebo objekt | Skopírovať URL; pri nedostupnom clipboarde zobrazí text na natívne kopírovanie. V Registry kopíruje URL stránky objektu, nie pull príkaz; ten má samostatnú pomenovanú akciu. |
| `[d]iff` | PR/MR | Read-only diff v detaile. `d` nikdy nemaže. |
| `[c]omment` | PR/MR alebo issue | Otvoriť komentárový draft, Enter v texte nič nepublikuje. |
| `[M] merge` | PR/MR | Otvoriť kontrolu a potvrdenie s cieľom (PR/MR číslo); samotný kláves neslučuje. Shift, aby preklep vedľa `n` neotvoril merge. |
| `[p]ull image` | Registry image/verzia/tag | Otvoriť Pull image formulár; pri image bez vybranej verzie najprv vybrať verziu/tag. Nikdy implicitne nepoužiť latest. |

Checkout, review, close/reopen, Run pipeline, CI rerun/cancel, Run manual job, clone, Copy pull command, Delete tag/version a neskôr archive sú pomenované akcie v palete. Nevytvárajú ďalšie konflikty jednopísmenových skratiek. Nepodporovaná akcia má v palete viditeľný dôvod; footer ponúka iba relevantné akcie. `n` sa nikdy nepoužíva na New, `r` na rerun ani `q` na zavretie issue.

### Space menu

```text
Space
  Space  Actions             searchable palette
  v      Views
    o      Overview
    r      Requests          Pull requests / Merge requests
    i      Issues
    c      CI/CD
    g      Container Registry
  r      Refresh             same scope as r
  f      Find                same as /
  F      Filters             same as F
  n      New
    r      Repository
    p      Pull/Merge request
    i      Issue
  a      Activity            local operations, not remote CI
  ,      Settings            hosts, local paths, image engine, controls, appearance
  y      Yank URL
  ? / h  Help
  q      Close / quit
```

Prepnutie pohľadu cez `Space v …` zachová aktívny repozitár, zavrie jeho otvorený detail a presunie fokus do `[3]`. Každý pohľad si pamätá filtre, kurzor a scroll. Chýbajúci aktívny repozitár vysvetlí nedostupnosť a ponúkne jeho výber; žiadny projekt sa nehádá.

Popup sa objaví po 300 ms; stavový riadok ukazuje prefix okamžite. V skupine sa zobrazí hneď a zostáva bez timeoutu. Backspace ide o úroveň vyššie, Esc zruší celý prefix, neplatný kláves ho ukončí s textom `Unknown key` a neprepošle sa pod neho. Každá akcia je dostupná aj cez vyhľadateľnú paletu, takže oneskorený popup nie je podmienkou ovládania.

Paleta sa otvorí v SEARCH. Písanie filtruje názvy a synonymá (`PR`, `MR`, `pipeline`, `deploy`, `container`, `registry`, `image`, `clone`). Up/Down vyberajú, Enter spustí alebo otvorí formulár. Esc s query prejde do BROWSE a query ponechá; `j/k` sa potom pohybujú, `/` znovu edituje filter, ďalšie Esc zatvorí paletu. Esc s prázdnou query zatvorí priamo. Žiadny výsledok = žiadna Enter akcia. Pomoc vyvolaná z palety sa vráti na rovnakú query a položku.

Budúca implementácia musí z jednej deklarácie akcií generovať dispatch, help, which-key aj footer. Remapovanie musí aktualizovať všetky hinty. Užitočné fallbacky sú číselné panely, šípky a paleta; základné workflow nepotrebuje Alt, funkčné klávesy ani Ctrl sekvencie.

## 6. Vyhľadávanie, filtre a stránkovanie

`/` vstúpi do SEARCH s pôvodnou query. Smartcase znamená: malé písmená ignorujú veľkosť, query s veľkým písmenom ju rešpektuje. Písanie zvýrazní zhody a náhľadovo ukáže prvú zhodu. Enter potvrdí query a vráti NORMAL; Esc obnoví predchádzajúcu query, kurzor a scroll. `n/N` prechádzajú zhody s wrap a explicitným `Wrapped`. Status ukazuje napríklad `/retry [2/7] · loaded only`. Bez zhody `0 matches in 30 loaded`, bez pohybu kurzora. Ak používateľ takú query potvrdí, Enter ani mutácie nepoužijú starý riadok, kým search nevymaže cez Esc alebo sa cez navigáciu explicitne nepresunie na konkrétny riadok; pri tomto pohybe sa nulová query vymaže s vysvetlením v statuse.

Esc v NORMAL najprv vymaže existujúce zvýraznenie; až ďalšie Esc ide späť z otvoreného detailu. Vyhľadávanie má každý panel vlastné. `j`, `k`, `q`, `/`, medzery aj čísla sú v SEARCH obyčajný vstup.

`F` otvorí FILTER formulár. Repozitáre: host, namespace, remote name query, archived, visibility. Requests: serverová query, state, author, assignee, reviewer podľa možností providera. Issues: query, state, author, assignee, labels, milestone. CI/CD: dataset Runs/Workflows/Environments, branch/ref, status, workflow alebo environment; názov Workflows sa na GitLabe prispôsobí dostupným definíciám pipeline. Registry: rozsah Linked to repository/Owner packages, image name; v zozname verzií tag alebo digest a Tagged/Untagged podľa podpory. Filter vnoreného zoznamu sa nikdy neaplikuje na rodičovský zoznam. Query pri zmene hosta zostáva priradená providerovi; syntax GitHubu sa neposiela GitLabu.

Zmeny sa aplikujú až tlačidlom `[Apply]`. Esc opustí vstup do formulára, ďalšie Esc zruší neaplikovaný draft. `[Clear]` je explicitná akcia. Aktívne filtre sú trvalo viditeľné nad zoznamom, napríklad `OPEN · review requested · github.com`. Prázdny výsledok ponúkne Edit filters a Clear filters cez paletu; nevymaže filtre automaticky.

Predvolene sa načíta stránka 30 položiek. Dole je samostatný riadok `[Enter] Load more`, ktorý nie je doménovým objektom a nepodporuje mutácie. Po načítaní zostane kurzor na prvej pridanej položke; predchádzajúce riadky sa nemenia. Koniec = `End of results`. Error ďalšej stránky nechá predchádzajúce dáta a riadok `[Enter] Retry loading`. Počítadlo je `30 loaded · more available`, nie nepravdivé `30 total`. Kombinovaný prehľad hostov ukazuje aj čiastočné zlyhanie jednotlivých zdrojov.

Refresh drží stabilné ID položky, nie jej index. Po odstránení alebo zmiznutí kvôli filtrom vyberie nasledujúci riadok, inak predchádzajúci, pri prázdnom zozname žiadny. Správa vysvetlí `PR #42 no longer matches OPEN`. Zmena filtrov drží pôvodnú položku, ak ešte vyhovuje, inak prvú. Otvorený detail nesmie po zmiznutí položky začať zobrazovať iný objekt.

## 7. Formuláre, návrat a potvrdenia

Formulár začína s fokusom na prvom poli. Textové pole ihneď používa INSERT; `i` nie je potrebné. Tab/Shift+Tab prechádzajú polia a tlačidlá, v multiline poli Enter pridá riadok. V jednoriadkovom poli Enter prejde na ďalšie pole; v selecte otvorí/potvrdí výber. Až Enter na pomenovanom tlačidle Review/Save/Publish vykoná jeho akciu. V Review späť vedie tlačidlo Back (predvolené); `q` tam nemá význam, Esc zavrie formulár s draftom. Medzery, `?`, `q`, čísla a lomky v INSERT sú text.

Esc z textového poľa prejde do FORM bez straty draftu. Enter na poli alebo `i` obnoví jeho editáciu. `?` vo FORM otvorí pomoc; návrat obnoví presný kurzor, validáciu aj scroll. Esc/q vo FORM zatvorí čistý formulár. Pri rozpracovanom obsahu ponúkne `[Keep editing] [Save draft] [Discard]`, predvolene Keep editing. Save draft umožní formulár zavrieť. Drafty sú lokálne, viazané na host/účet/repo/objekt; po úspešnom odoslaní sa odstránia.

Externý `$VISUAL`/`$EDITOR` je voliteľná pomenovaná akcia Edit externally. TUI odovzdá terminál a po návrate obnoví obrazovku. Nenulový exit nepublikuje text. Chyba alebo konflikt pri odoslaní ponechá celý draft. Settings používajú explicitný Apply, Esc ruší neaplikované zmeny.

| Operácia | Spôsob potvrdenia |
| --- | --- |
| Čítanie, refresh, diff, otvorenie webu | Bez potvrdenia. |
| Komentár, nový issue/PR/MR, úprava opisu alebo labels | Skontrolovať obsah a cieľ v tom istom formulári; explicitné Publish/Save, bez ďalšieho rovnakého dialógu. |
| Clone | Viditeľná URL a cieľová cesta, tlačidlo Clone. Existujúca neprázdna cesta je chyba, nikdy automatický overwrite. |
| Pull image | Plný image reference, tag/digest, platforma, engine a jeho cieľový kontext; explicitné Pull v jednom formulári, bez ďalšieho opakovaného potvrdenia. |
| Checkout PR/MR | Ukázať lokálnu cestu a branch; pri dirty worktree zablokovať a ponúknuť otvorenie lokálneho git nástroja. Žiadny automatický stash/reset. |
| Merge, close/reopen, rerun/cancel CI, zmena visibility/default branch | Súhrn dopadu a presného cieľa, Cancel predvolene, explicitná pomenovaná commit akcia. |
| Run pipeline / Run manual job / deployment | Ref alebo SHA, inputs, job/workflow a environment; Cancel predvolene, explicitné Run/Deploy. Žiadne implicitné spustenie cez Enter v zozname. |
| Delete container tag/version | Registry host, image, digest a všetky známe zasiahnuté tagy; Cancel predvolene. Pri odstránení verzie s viacerými tagmi aj zadanie názvu image. GitHub akcia je Delete version, GitLab Delete tag; nejde o rovnaký zásah. |
| Archive/unarchive v neskoršej etape | Presný projekt a dopad, Cancel predvolene, viditeľná opačná akcia po úspechu. |
| Delete vzdialeného git repozitára v prípadnej budúcej verzii | Mimo MVP; vyžaduje osobitný návrh a zadanie plného identifikátora, bez `d`/`dd`. |

Potvrdenie prijíma iba nový stisk po vykreslení a po uvoľnení klávesu, ktorý ho otvoril. Opakované/nahromadené Enter nesmie potvrdiť nový stav. Na termináloch bez release udalostí sa staré udalosti zahodia a vyžaduje sa nový prechod cez voľbu akcie; treba overiť na podporovaných termináloch. Tlačidlo Cancel je vždy prvý fokus, pohyb na commit akciu je explicitný. `y` nie je univerzálne potvrdenie.

## 8. Konkrétne workflow

### Štart a výber projektu

Navrhované budúce vstupy:

```sh
gtui .
gtui --repo https://github.com/team/payments
gtui --repo https://gitlab.example.com/platform/payments
```

V git adresári sa zobrazia známe remotes a CLI dostupnosť. Ak všetky zodpovedajú jednej vzdialenej identite, repo sa môže aktivovať automaticky. Rôzne origin/upstream alebo viaceré identity vyvolajú picker s menom remote, plným hostom a namespace. Zapamätaná voľba platí pre konkrétny checkout; nič nemení v git remote ani v gh/glab defaults. Neznámy host vyžaduje explicitne priradiť GitHub/GitLab, nie hádať podľa názvu.

Bez git kontextu sa otvorí `[2] Repositories` nad recent/pinned a zoznamami z dostupných hostov. Obľúbené ani externá registrácia projektu nemenia remote. Lokálny projekt sa dá používať aj s jedným nainštalovaným providerom. Prvé otvorenie aktívneho repozitára použije Requests; prázdny zoznam je normálny stav a ponúkne Add alebo Overview.

### Vytvorenie, klonovanie a nastavenia repozitára

`2 → a` otvorí New repository: provider, host/účet, owner/group, názov, visibility, opis, inicializácia README a voliteľné clone. Default visibility je Private, ak ju cieľ podporuje; inak treba explicitnú voľbu. Review ukáže presný remote cieľ a prípadnú lokálnu cestu. Create vykoná vytvorenie; clone je samostatný sledovaný krok. Ak clone zlyhá po úspešnom create, výsledok ukáže `Repository created · clone failed` a retry len klonovania.

Existujúci repozitár: `2 → Space Space → clone`. Formulár ukáže URL a cestu. Úspech doplní lokálnu cestu a ponúkne Open local project. Pri zrušení sa prípadný čiastočný adresár pomenuje a ponechá na explicitné riešenie, nemaže sa naslepo.

`2 → e` otvorí Repository settings: opis, website ak podporované, visibility a default branch. Zmenené polia sú viditeľné v Review; nedostupné polia majú dôvod. Save nezapisuje iné nastavenia. Rename, transfer, members a protected branches sú rozšírenie po MVP.

### PR/MR: prečítať, komentovať, review, zlúčiť

`Space v r → /retry → Enter → Enter` vyhľadá načítané PR/MR, potvrdí query a otvorí detail. `d` prepne detail na zoznam súborov diffu; `j/k → Enter` otvorí text konkrétneho súboru a Esc sa vráti k súborom. V texte `j/k` scrollujú; Enter nič nemení. Otvorenie súboru nevykonáva checkout. Pri veľkom alebo skrátenom diffe je viditeľné `Partial diff` a ponuka Open web. Binárne súbory sa označia bez predstierania textového diffu.

`c` otvorí komentár. Vyplnenie → Tab na Review → Enter → kontrola obsahu → Publish. Publikovanie pridá záznam do diskusie a operácií; nepresunie scroll na koniec, ak používateľ číta starší obsah. Review sa spúšťa paletou: GitHub ponúka podporované review výsledky, GitLab approval a diskusiu ako odlišné akcie. Rozpracované komentáre na konkrétnych riadkoch a batch review sú po MVP.

`M` otvorí Merge review: plný host/repo a číslo, source → target, aktuálny head SHA, stav checks a approvals, metóda a prípadné odstránenie branch. Predvolený režim je Merge now bez odstránenia branch. Auto-merge/queue sú samostatne označené výsledky, ak ich provider/politika podporuje. Neznámy stav nie je PASS. Chýbajúce oprávnenie alebo nesplnená policy vysvetlia blokovanie; žiadne automatické admin obídenie.

Pred commitom sa znovu načíta head a kritické podmienky, potom sa vykoná merge viazaný na skontrolovaný SHA. Zmena SHA vráti používateľa na nový diff. Úspech rozlišuje `Merged`, `Auto-merge enabled` a `Queued`; posledné dva sa neoznačia ako hotové zlúčenie. Source branch removal je samostatne pomenovaná voľba s rozsahom konkrétneho CLI, predvolene off. Na GitHube môže CLI flag zasiahnuť aj lokálnu branch; formulár to musí zohľadniť alebo túto voľbu nepovoliť bez bezpečného spôsobu vykonania.

Potvrdenie merge, 80 × 24:

```text
gtui | github.com/team/payments | GitHub / personal
PR #42 - Retry failed payments
+-Merge review ----------------------------------------------------------------+
|Target: github.com/team/payments PR #42                                       |
|Account: personal                                                             |
|Source: feature/retry -> main                                                 |
|Reviewed head: a83f29d                                                        |
|                                                                              |
|Checks: PASS 3/3       Reviews: 1 approval                                    |
|Policy: merge allowed at last refresh                                         |
|                                                                              |
|Mode:     Merge now                                                           |
|Method:   Squash                                                              |
|Delete source branch: OFF                                                     |
|                                                                              |
|Head and policy will be checked again before merging.                         |
|A new commit returns you to review.                                           |
|                                                                              |
|> [Cancel]      [Merge PR #42]                                                |
|                                                                              |
|                                                                              |
+------------------------------------------------------------------------------+
CONFIRM | Target github.com/team/payments PR #42
[Tab] Next choice  [Enter] Cancel  [Esc] Back
```

### Issues

`Space v i` otvorí plnohodnotný issue tracker aktívneho projektu. Zoznam ukazuje ID, title, state, assignee, labels a updated; pri nedostatku šírky ostávajú ID/title/state, ostatné údaje sú v detaile. `F` ponúkne Open/Closed/All, Assigned to me, Created by me, labels a milestone; providerom nepodporované kritérium je označené. Nastavenie filtrov neotvára iný projekt.

Enter otvorí summary, opis a dostupné väzby. Sekcie Conversation, Related requests a Activity sú cez paletu; `c` otvorí komentár a `e` title/body, assignee, labels a milestone podľa práv. Label picker je výber hodnôt jedného issue, nie multiselect issues; Space v ňom prepína označenú hodnotu a hint jasne uvádza tento lokálny význam. Esc sa vracia do formulára s nezmeneným draftom; Apply potvrdí zvolené hodnoty. Každý formulár zachová pravidlá INSERT a Review/Save.

`a` alebo `Space n i` vytvára issue: title/body, assignee, labels, milestone a prípadné provider polia (napríklad GitLab confidential). Citlivý stav je viditeľný pri Review. Text nemôže pri prepnutí hosta skončiť v inom projekte. Close/Reopen sa vyberá z palety s pomenovaným cieľom a podporovaným dôvodom uzavretia. Po Close v OPEN filtri zmizne issue podľa pravidiel obnovy kurzora; operácia poskytne Reopen, ak je dostupné. Zmena providera nesmie automaticky preklopiť význam jeho issue stavov.

Related requests otvorí konkrétne PR/MR v `[4]`; Esc obnoví issue aj pozíciu. Väzba na branch alebo CI sa ukáže iba pri doloženom údaji, nie odvodením čísla z názvu. Kanban/boards, epics a custom project fields sú rozšírenie po MVP; základná každodenná práca s issues je v M1.

### CI/CD: behy, joby a logy

`Space v c → Enter` otvorí run/pipeline, potom Enter na job otvorí jeho log. PR/MR checks obsahujú odkaz na príslušný beh; nie každý check je GitHub Actions run, externý check preto ponúkne URL a jasné označenie zdroja.

Log začína s `FOLLOW on`. Posun hore alebo hľadanie vypne follow; `G` ho znovu zapne iba v log view a je to uvedené v help. V bežných zoznamoch G naďalej znamená posledný načítaný riadok. Pri novom výstupe mimo follow pribudne `+23 new lines`; fokus sa nemení. `/` prehľadáva uloženú časť logu a uvádza limit, ak bol začiatok orezaný.

Rerun a Cancel sú v palete: presná úroveň `workflow run`, `failed jobs` alebo `job`, ref a upozornenie na možný deploy. GitLab retry jobu sa nesmie tváriť ako retry celého pipeline. Po potvrdení sa aktualizuje stav aj identita nového pokusu. Automatické opakovanie mutácií nie je povolené.

Run detail obsahuje dostupné jobs, stages/steps a artifacts. GitLab stage sa zobrazuje ako nemutujúci nadpis, GitHub job/step si zachová natívnu hierarchiu. Enter na job otvorí jeho detail/log; Download artifact je pomenovaná akcia s výberom cieľovej cesty a kontrolou existujúcich súborov. Chýbajúci, expirovaný alebo neprístupný artifact sa nezobrazuje ako úspešné stiahnutie.

### CI/CD: spustenie a deployment

`Space v c → Space Space → Run pipeline → Enter` otvorí formulár. Obsahuje workflow/typ pipeline, branch alebo tag, zistený SHA a podporované inputs. GitHub workflow musí podporovať manuálny dispatch; GitLab rozlíši branch pipeline a MR pipeline a podľa tohto režimu sprístupní inputs/variables. Žiadny nepodporovaný parameter sa potichu nevynechá. Review vypíše ref, aktuálny SHA a vstupy; pri posune ref pred spustením treba nové Review. Ak provider spúšťa pomenovaný ref, UI nesľubuje atomické pripnutie na zobrazený SHA. Citlivé hodnoty sa maskujú a neukladajú do Activity ani bežných draftov.

Tlačidlo Run odošle jednu požiadavku a odlíši `Dispatch accepted — locating run` od konkrétneho vzniknutého behu. Run sa nepriradí iba podľa toho, že je posledný v zozname; musí sa overiť súvisiaci workflow/ref/actor a dostupná identita. Nejednoznačný výsledok ostane ako čakajúci s ponukou Refresh/Open web, bez automatického druhého spustenia. GitHub dispatch opisuje [gh workflow run](https://cli.github.com/manual/gh_workflow_run).

`F → Dataset: Environments → Apply` zobrazí staging/production a ďalšie prostredia, posledný známy deployment, ref/SHA, čas, stav a dostupnú URL. Enter otvorí deployment history, ďalší Enter detail konkrétneho nasadenia a odkaz na zdrojový run/job, ak je doložený. Stav `SUCCESS` patrí deploymentu, nie automaticky celému prostrediu; chýbajúci stav je UNKNOWN. Dataset a environment filter sú viditeľné v hlavičke a pamätajú si vlastný kurzor.

GitLab job so stavom MANUAL ponúkne Run manual job; potvrdenie vypíše project/pipeline/job, environment a ref. Pri deploy jobe sa tlačidlo volá Deploy to konkrétne prostredie. GitHub neponúkne rovnakú fiktívnu akciu na ľubovoľnom jobe: nasadenie sa spustí existujúcim dispatch workflow; čakajúce environment approvals sa otvoria vo webovom rozhraní, pokiaľ ich adaptér explicitne nepodporuje. Manuálne joby GitLabu dokumentuje [glab ci trigger](https://docs.gitlab.com/cli/ci/trigger/).

Gtui rešpektuje serverové approvals a chránené prostredia. Neznáma väzba job → environment je viditeľná ako `Environment unknown`. Generické tlačidlo Rollback sa nevytvára; prípadný existujúci rollback job/workflow sa zobrazí s jeho skutočnými parametrami a samostatným potvrdením. Plánovanie pipeline a editácia CI definícií zostávajú rozšírením po M1.

Čítanie prostredí a histórie sa opiera o [GitHub Environments API](https://docs.github.com/en/rest/deployments/environments), [GitHub Deployments API](https://docs.github.com/en/rest/deployments/deployments), [GitLab Environments API](https://docs.gitlab.com/api/environments/) a [GitLab Deployments API](https://docs.gitlab.com/api/deployments/). Dostupnosť dát závisí od oprávnení a hosta; samotná existencia workflow neurčuje, že vytvára deployment záznamy.

### Container Registry: images, verzie a tagy

`Space v g` otvorí Container Registry. Pojem container repository označuje image path/package, napríklad `registry.gitlab.example.com/platform/payments/api`; je odlišný od aktívneho git repozitára. Podporované ciele sú GHCR pre GitHub a integrovaný GitLab Container Registry. Registry host sa číta z metadát/konfigurácie a môže byť iný ako git host.

V `[3]` je zoznam image repositories/packages. Enter otvorí v `[4]` verzie/tagy; ďalší Enter detail konkrétnej verzie alebo tagu. Esc ide detail → verzie/tagy → `[3]` s obnovením kurzora. Navigácia je rovnaká ako pri pipeline → jobs → log. Celý registry path zostáva v titulku detailu alebo sa zalomí, keď je cieľom akcie.

| Úroveň | Obsah a identita |
| --- | --- |
| Image repository/package | Registry host + owner/namespace + image path; GitHub package ID alebo GitLab registry repository ID, visibility, vzťah ku git projektu, čas aktualizácie a počty iba ak ich zdroj dodá. |
| Verzie/tagy | Native version ID alebo tag, dostupný digest, čas, veľkosť a zoznam ďalších tagov toho istého obsahu, ak je známy. Pohľad označí, či riadok znamená tag alebo verziu. |
| Detail | Plný pull reference, digest a jeho druh ak známy (index/manifest), tagy, platformy a metadata iba ak ich adaptér vie overiť; inak Unavailable. Link na zdrojový commit/build iba z doložených metadát. |

GitLab registries sú viazané na projekt. GHCR packages môžu byť pod účtom/organizáciou, s nezávislými právami a bez repo väzby. Default je `Linked to active repository`; paket bez doloženej väzby sa nehádže k projektu podľa názvu. `F → Scope: Owner packages` explicitne zobrazí dostupné packages ownera s označením `UNLINKED` alebo názvom skutočného projektu. Hlavička ukáže owner scope a formulár prípadnej mutácie vypíše registry cieľ aj vzťah ku git projektu. Návrat k Linked scope je explicitný. Tento rozdiel vychádza z [GHCR modelu](https://docs.github.com/en/packages/working-with-a-github-packages-registry/working-with-the-container-registry) a [GitLab registry modelu](https://docs.gitlab.com/user/packages/container_registry/).

Paleta ponúkne Copy image reference, Copy digest reference a Copy pull command. Predvolený pull príkaz je `docker pull HOST/PATH@sha256:…`, ak je digest dostupný; používateľ môže zvoliť tag reference s viditeľným `Tag can change`. Kopírovanie príkaz nespúšťa, nevyžaduje Docker daemon a neobsahuje tokeny. `y` naďalej kopíruje URL stránky; pri chýbajúcej web URL vysvetlí dôvod a ponúkne pomenované copy akcie. Build/push sa v M1 vykonáva cez existujúce CI/CD workflow; gtui nesľubuje upload image cez package metadata API.

Metadata sa obnovujú cez `r`. Tag je pohyblivá referencia: otvorený detail drží zistený digest, pri zmene ukáže `Tag moved` s pôvodným/novým digestom. Refresh nepresmeruje už otvorené potvrdenie na nový obsah. Zoskupenie tagov rovnakého digestu nesmie znamenať, že zmazanie jedného odstráni všetky alebo uvoľní súčet veľkostí vrstiev.

### Container Registry: priame stiahnutie image

Priamy pull je súčasť M1, popri kopírovaní príkazu. Workflow: `Space v g → Enter` na image → výber verzie/tagu → `p` → Pull image formulár → explicitné tlačidlo Pull. Rovnaká akcia je v palete pod názvom Pull image. Z image zoznamu bez konkrétnej verzie `p` najprv otvorí výber; nepoužije automaticky latest ani všetky tagy.

Formulár obsahuje engine Docker/Podman, jeho aktuálny cieľový kontext, plný registry/image reference a platformu Default alebo konkrétnu podporovanú hodnotu, napríklad linux/amd64 či linux/arm64. Ak sú dostupné oba enginy, použije sa zapamätaná explicitná voľba; ak iba jeden, zobrazí sa ako vybraný. Pri multiarch indexe sa zvolí platforma podporovaná enginom, pri platformovo špecifickom manifeste sa nesľubuje iná architektúra. Default znamená voľbu enginu a zobrazuje sa tak aj v súhrne.

Predvolený reference používa overený digest, ak je dostupný; používateľ môže explicitne zvoliť tag s označením Tag can change. Digest pull nemusí vytvoriť lokálny alias vybraného tagu; výsledok preto uvádza uložený reference, nehlási vymyslený lokálny tag. Pri tag pull sa ukáže skutočne stiahnutý digest a prípadná zmena oproti náhľadu. Po kliknutí Pull sa reference ani platforma už nemenia podľa pohybu kurzora.

Pull vykoná `docker image pull` alebo `podman pull` s oddelenými argumentmi, plným registry názvom a podporovaným platform flagom. Progress/output je v Activity a nemení fokus; percentá alebo bytes sa ukazujú len ak ich zdroj poskytne. Výsledok rozlišuje Downloaded, Already present, Failed, Cancelled a Outcome unknown. Po úspechu sa overí referencia/digest v cieľovom image store. Práca s digestmi a platformou vychádza z [Docker pull](https://docs.docker.com/reference/cli/docker/image/pull/) a [Podman pull](https://docs.podman.io/en/latest/markdown/podman-pull.1.html).

Cieľom je image store vybraného enginu, nie adresár repozitára. Pri Docker remote contexte/DOCKER_HOST alebo Podman remote connection môže byť na inom stroji. Formulár preto vypíše skutočný engine endpoint/connection; ak ho nevie určiť, Pull je zablokovaný s vysvetlením. Pri gtui spustenom cez SSH sa nesľubuje stiahnutie na používateľov notebook. Rootless Podman storage a Docker storage sa nepovažujú za totožné.

Chýbajúci engine, nedostupný daemon/connection, chýbajúce registry login oprávnenie, nedostatok miesta a nepodporovaná platforma majú samostatné chybové stavy. Ponuka Login to registry odovzdá terminál oficiálnemu docker/podman login; gh/glab tokeny sa automaticky nekopírujú. Copy reference/command zostáva použiteľné aj bez enginu. Gtui po pull image nespúšťa kontajner.

Cancel pull je dostupné v detaile operácie; Ctrl+c zruší pull len keď je táto operácia explicitne fokusovaná. Skončenie klienta sa overí podľa dostupných údajov enginu a nezaručuje zastavenie všetkej práce daemona. Čiastočné vrstvy/cache sa automaticky nemažú; výsledný stav sa overí pred Retry. Quit počas pull ponúkne Keep open alebo Cancel pull and quit; po neistom ukončení ostane záznam UNKNOWN, bez sľubu úplného cleanup.

### Container Registry: mazanie a stav služby

Správa v M1 obsahuje individuálne Delete tag na GitLabe a Delete version na GHCR cez paletu. Potvrdenie ukáže plný image path, native ID, digest, známe zasiahnuté tagy a rozsah. GHCR version s tagmi `latest`, `v1.4.0` je jedna verzia: akcia sa nikdy neoznačí ako zmazanie jediného tagu. Pri neúplnom rozsahu je zmazanie zablokované do načítania detailu. Delete container repository/package ako celku, bulk cleanup, retention policy a retagovanie sú po M1.

Bezprostredne pred odstránením sa overí cieľ a digest/tagy; zmena vráti na Review. Pri API bez atomickej podmienky UI upozorní na zvyšné riziko súbežnej zmeny a neoznačí kontrolu za záruku. Serverové protected/immutable pravidlá sa rešpektujú. Úspech je až po overenom odstránení; asynchrónne prijatie je `Deletion requested`, timeout UNKNOWN. Registry negarantuje okamžité uvoľnenie storage. Obnovenie sa ponúkne iba ak ho konkrétny provider a stav podporujú, nie ako univerzálne Undo.

Stavy rozlišujú `No linked images`, `No tags for this image`, `Registry disabled`, `Package access required`, `Protected tag` a `Metadata unavailable`. Chýbajúce registry oprávnenie neblokuje issues ani git repozitár; chyba prístupu sa nesmie vyhlásiť za prázdny registry. Zdroje pre adaptér: [GitHub Packages API](https://docs.github.com/en/rest/packages/packages) a [GitLab Container Registry API](https://docs.gitlab.com/api/container_registry/).

### Wireframy rozšírených pohľadov, 80 × 24

Všetky tri pohľady ponechávajú čísla panelov aj rovnaký status/footer. Ich rozloženie pri resize sa riadi pravidlami v časti 4.

```text
gtui | github.com/team/payments | GitHub / personal
Issues | OPEN - assigned to me | 12 loaded - end of results
[1] Context: Current project
[2] Repositories: * GH team/payments
+-> [3] Issues - list ---------------------------------------------------------+
|ID    Title                         Assignee  Labels        Updated           |
|> #87 Retry payment timeouts        alex      bug, backend  12m               |
|  #85 Add invoice export            alex      feature       1h                |
|  #81 Document webhook retries      alex      docs          2h                |
|                                                                              |
|[F] Filters: state, assignee, labels, milestone                               |
|                                                                              |
|                                                                              |
|                                                                              |
+------------------------------------------------------------------------------+
+-[4] Preview - issue #87 - text ----------------------------------------------+
|Retry payment timeouts                                                        |
|OPEN | alex | bug, backend | milestone v1.4                                   |
|Related requests: PR #42                                                      |
|Retry transient failures without creating duplicate payments.                 |
|                                                                              |
+------------------------------------------------------------------------------+
NORMAL | focus 3 | issue #87 | READY
[Enter] Details [a]dd [e]dit [c]omment [F] Filters [Space] menu [?] Help
```

```text
gtui | gitlab.example.com/platform/payments | GitLab / work
CI/CD | Runs - ref main | last updated 14:32
[1] Context: Current project
[2] Repositories: * GL platform/payments
+-[3] Pipelines - list --------------------------------------------------------+
|> #812 main a83f29d  RUNNING  2m                                              |
|  #811 main 41fd389  SUCCESS  1h                                              |
|  #809 main 21ed73c  FAILED   3h                                              |
|                                                                              |
|[F] Dataset: Runs / Definitions / Environments                                |
+------------------------------------------------------------------------------+
+-> [4] Pipeline #812 - jobs - list -------------------------------------------+
|Ref main | SHA a83f29d | environment from job metadata                        |
|  build      build-image         SUCCESS                                      |
|  test       unit-tests          SUCCESS                                      |
|> deploy     deploy-production   MANUAL     production                        |
|                                                                              |
|Manual job has not run. Environment: production                               |
|Run manual job is available in Actions; Enter opens details.                  |
|Deploy requires review of project, pipeline, job and ref.                     |
|                                                                              |
+------------------------------------------------------------------------------+
NORMAL | focus 4 | pipeline #812 / job #4301 | MANUAL
[Enter] Job details [r]efresh [Space] menu [?] Help [Esc] Back
```

```text
gtui | github.com/team/payments | GitHub / personal
Container Registry | ghcr.io | Linked to active repository
[1] Context: Current project
[2] Repositories: * GH team/payments
+-[3] Container images - list -------------------------------------------------+
|> team/payments/api       PRIVATE   updated 14:30                             |
|  team/payments/worker    PRIVATE   updated 14:28                             |
|                                                                              |
|2 linked packages - end of results                                            |
|[F] Scope: Linked / Owner packages                                            |
+------------------------------------------------------------------------------+
+-> [4] Image version 8672 - text ---------------------------------------------+
|Image: ghcr.io/team/payments/api                                              |
|Version ID: 8672 | Tags: latest, v1.4.0                                       |
|Digest (manifest):                                                            |
|sha256:a83f29d0a83f29d0a83f29d0a83f29d0a83f29d0a83f29d0a83f29d0a83f29d0       |
|Platform/size: unavailable from current metadata source                       |
|Repository link: github.com/team/payments                                     |
|                                                                              |
|[p]ull image | Actions: Copy reference / Copy pull command / Delete version   |
|Delete version affects both listed tags.                                      |
+------------------------------------------------------------------------------+
NORMAL | focus 4 | version 8672 | READY
[r]efresh [Space] menu [?] Help [Esc] Versions
```

### Aktivita a prerušené operácie

`Space A` otvorí lokálnu históriu (`a` samotné je vždy Add): cieľ, akcia, started/finished, `RUNNING/SUCCEEDED/FAILED/UNKNOWN`, a dostupný výstup. Enter otvorí výstup; Esc sa vráti do histórie, ďalšie Esc na pôvodný panel. Parametre príkazu sa ukážu iba v technickom detaile, bez tokenov; bežný používateľ vidí napríklad `Posting comment on PR #42`.

Čítanie beží asynchrónne a dá sa prerušiť cez Ctrl+c. Pri odoslanom zápise Ctrl+c ukáže stav operácie; nesľubuje undo a automaticky neukončí proces s neznámym remote výsledkom. Po timeoute sa zobrazí `Outcome unknown — check remote state` s Refresh/Open web. Opakovanie zápisu vyžaduje najprv kontrolu, či už vznikol výsledok, aby nevznikli duplicitné komentáre/issue.

Quit počas čítania môže čítanie ukončiť. Pri bežiacom zápise je default Keep open, až po overení dokončenia je normálny quit dostupný. Nútené ukončenie zvonka musí nasledujúci štart označiť ako neoverenú operáciu. Pozadie sa nikdy neoznačí FAILED iba preto, že používateľ zavrel detail.

## 9. Spoločný model gh/glab a jeho hranice

Každá identita zahŕňa provider, host, účet a plný namespace/repo. GitLab podskupiny sa neskracujú na jediného ownera. Pri spustení akcie sa cieľ explicitne odovzdá adaptéru; cwd alebo posledný implicitný default CLI nemôže presmerovať zápis. Účet v hlavičke musí zodpovedať skutočne použitému CLI účtu aj pri environment overrides.

Spoločné sú úlohy a navigácia. UI v konkrétnom projekte používa názvy `Pull requests`/`PR #42` a `Merge requests`/`MR !42`. CI/CD zobrazuje GitHub workflow run alebo GitLab pipeline/job, bez zjednodušenia ich rôznych úrovní. Registry identita navyše obsahuje registry host, package/image path a native ID verzie/tagu; nesmie sa zamieňať s ID git repozitára. Čitateľné meno tagu nie je stabilná identita jeho obsahu.

| Úloha | GitHub cez gh | GitLab cez glab | UX dôsledok |
| --- | --- | --- | --- |
| Repozitáre | `repo list/view/create/clone/edit` | `repo list/view/create/clone/update` | Rovnaký workflow; dostupné nastavenia podľa adaptéra. |
| Requests | `pr list/view/create/diff/comment` | `mr list/view/create/diff/note` | UI používa native označenie a explicitné ID. |
| Review | `pr review` | `mr approve`, prípadne `mr revoke` a diskusia | Approval GitLabu nie je totožné s GitHub review submission. |
| Merge | `pr merge`, head guard `--match-head-commit` | `mr merge`, head guard `--sha` | Explicitný režim now/auto/queue a kontrolovaný SHA. |
| Issues | `issue list/view/create/edit/comment` | `issue list/view/create/update/note` | Rozdiely stavov a oprávnení zostávajú viditeľné. |
| CI/CD behy | `run list/view/rerun/cancel`, `workflow list/run` | `ci list/get/trace/retry/cancel/run/trigger` | Presný objekt run/pipeline/job; dispatch sa odlišuje od prijatého/spusteného behu. |
| Environments/deployments | Provider REST API cez `gh api` | Provider REST API cez `glab api`; manual job cez `ci trigger` | Len podporované čítanie/akcie, approvals fallback web, žiadna falošná rovnocennosť deploy jobov. |
| Registry čítanie | `gh api` nad Packages, typ `container` | `container-registry repository list/view`, `tag list/view`; podľa potreby `glab api` | GHCR package/verzia vs GitLab image repository/tag. Žiadny vymyslený `gh container-registry` príkaz. |
| Registry odstránenie | Package version API cez `gh api` | `container-registry tag delete` | GitHub Delete version môže zasiahnuť viac tagov; GitLab Delete tag má iný rozsah. |
| Pull image | Docker/Podman CLI nad GHCR reference | Docker/Podman CLI nad GitLab registry reference | gh/glab dodáva metadata; image sa sťahuje do explicitne zvoleného engine store cez jeho vlastnú autentifikáciu. |
| Archivovať projekt, neskoršia etapa | `repo archive` | Lokálne overené `repo update --archive` | Nikdy nepoužiť `glab repo archive`, ktoré sťahuje archív súborov. |

Tabuľka definuje smerovanie úloh, nie hotové argv ani záruku rovnakej sady flagov vo všetkých verziách. Vybraný adaptér musí pred implementáciou konkrétnej funkcie overiť podporu hosta/CLI a štruktúrovaného výstupu. Preferuje sa JSON alebo provider API cez `gh api`/`glab api`, nie parsovanie farebných tabuliek. Chýbajúca podpora má stav `Unsupported by installed CLI` a ponúkne web; neuskutoční sa tichá iná operácia.

Rozdiel medzi archivačnými príkazmi potvrdzujú [GitHub archive](https://cli.github.com/manual/gh_repo_archive) a [GitLab archive](https://docs.gitlab.com/cli/repo/archive/). Rôzne merge režimy a SHA guards dokumentujú [GitHub merge](https://cli.github.com/manual/gh_pr_merge) a [GitLab merge](https://docs.gitlab.com/cli/mr/merge/). Odlišnú CI hierarchiu zachovávame podľa [gh run](https://cli.github.com/manual/gh_run) a [glab ci](https://docs.gitlab.com/cli/ci/).

Overená lokálna dostupnosť: `gh 2.45.0`, `glab 1.128.0`; čítaná bola ich `--help`, vrátane repo/update/archive, merge, workflow run, ci run/trigger a container-registry repository/tag. Ide o verzie v tomto prostredí, nie minimálne podporované verzie návrhu. Podpora konkrétnych polí, endpointov, host edícií a permissions potrebuje implementačné overenie. Registry metadata, OCI pull a git autentifikácia sú rôzne schopnosti; fungujúce prihlásenie do repozitára samo osebe nepotvrdzuje package oprávnenia ani prihlásenie Docker klienta.

Prihlásenie zostáva v oficiálnom CLI. Missing CLI zobrazí konkrétny chýbajúci nástroj, auth chyba konkrétny host a akciu Authenticate. Interaktívny login odovzdá terminál procesu, všetok vstup patrí procesu a status pred odovzdaním vysvetlí návrat po jeho ukončení. `Esc` sa v tomto stave neposudzuje ako TUI skratka. Po návrate sa overí skutočný účet. Nevykonáva sa tiché globálne prepínanie účtu; nepodporovaný výber účtu je explicitne blokovaný. Gtui neukladá vlastné kópie tokenov ani nevolá `--show-token`.

## 10. Stavy a spätná väzba

| Stav | Zobrazenie a zotavenie |
| --- | --- |
| Prvé načítanie | `Loading pull requests…`; prázdna tabuľka sa ešte neoznačí ako No requests. Fokus zostáva. |
| Refresh nad dátami | Pôvodné dáta ostávajú, `Refreshing · last updated 14:32`. Výsledky sa previažu cez ID. |
| Empty | `No open merge requests` a relevantná akcia Add/Filters. Enter bez objektu je bez efektu. |
| No match | `0 matches in loaded items` pri search; `No results for these filters` pri filtri. Odlišná obnova. |
| Offline/timeout | `STALE · last updated …`; lokálne dáta ostanú, remote zápis je neaktívny do obnovenia cieľa. |
| Rate limit | Konkrétny host, reset/retry čas ak ho provider dodá; background polling sa pozastaví. Manuálny Retry. |
| Auth/permission | `Authentication required` alebo `Permission denied` s odlišnými krokmi. Nejde o prázdny zoznam. |
| Nedostupné CLI/pole | Textový dôvod a fallback web. Nezablokuje sa druhý provider. |
| Úspech | Stav objektu sa aktualizuje a operácia zostáva v Activity; toast je len doplnok. |
| Konflikt/stará verzia objektu | `Changed remotely`; zachovať draft, zobraziť rozdiel a ponúknuť nové Review. |
| Partial/unknown | Zdroj a rozsah chýbajúcich dát, žiadne odvodené PASS ani bezhlavé retry zápisu. |
| Registry disabled / access required | Rozlíšiť vypnutú službu a chýbajúce package oprávnenie; druhé oblasti aplikácie zostávajú použiteľné. |
| Waiting approval / manual job | Viditeľný dôvod čakania a len podporovaná akcia Run manual job alebo Open web. Čakanie sa neoznačí ako zlyhanie. |

Prvý priechod po otvorení a po zápise načíta aktuálny pohľad. Periodický refresh zoznamov je predvolene vypnutý; voliteľný interval najskôr 60 s. Otvorený bežiaci CI job môže aktualizovať stav každých 10 s, ak to host dovolí. Refresh nemení sort poradie počas rozpracovaného výberu; nové položky oznamuje a zaradí ich pri explicitnom refresh alebo návrate. Časové limity a backoff musí rešpektovať adaptér.

## 11. Integrácia s externými nástrojmi

Samostatné spustenie aj spustenie z externého správcu pracovných prostredí používajú rovnaké rozhranie a git cwd. Nástroj možno otvoriť príkazom `gtui .` v samostatnom okne tmux alebo Zellij. Existujúci lokálny git nástroj zostáva dostupný. Open local project používa zapamätanú cestu; pri viacerých worktrees otvorí picker.

Review integrácia je voliteľná. `GTUI_REVIEW_COMMAND` určuje spustiteľný súbor, ktorému akcia `Review in editor` odovzdá `workflow review --repository URL --provider github|gitlab --request NUMBER`. Hodnota sa nespúšťa cez shell. Bez nastavenia zostáva akcia zablokovaná. Rozhranie `--workflow-snapshot` poskytuje JSON `gtui.review/v1`; `--workflow-comment` pred publikovaním komentára overí aktuálnu revíziu. Integračný nástroj musí podporovať tento formát.

Budúce otvorenie alebo registrácia projektu v externom správcovi bude samostatná explicitná akcia. Clone žiadny externý register automaticky nemení.

Alt kombinácie zostávajú multiplexeru a rezervovaným akciám okolia. Tab a Ctrl+i ani Enter a Ctrl+m sa nepovažujú za odlišné udalosti. Ctrl+h môže terminál poslať ako Backspace; fungujú čísla/Tab/h/l. Priame zachytávanie klávesov a spolupráca s tmux/Zellij potrebujú samostatné overenie.

## 12. Etapy dodania

| Etapa | Výsledok |
| --- | --- |
| M0 — čítanie | Kontext a repo picker, štyri panely; Requests, Issues, CI/CD vrátane environments/deployments a Container Registry pre oba providery podľa dostupnosti hosta; detail/diff/log, image verzie/tagy/digest, search/filter, copy image/pull reference, clipboard/web, chybové stavy. |
| M1 — denné ovládanie | Create/clone/edit repozitára, create/comment/edit/close/reopen issues a PR/MR, priradenie existujúcich labels/milestones, review/approval, checkout, merge; CI run/rerun/cancel, manuálny deploy job, artifact download; priamy Docker/Podman pull image s platformou, kontextom a progressom, individuálne delete container tag/version s kontrolou rozsahu; drafty a Activity, integrácia s externým správcom pracovných prostredí. |
| M2 — širšia správa | Archive/unarchive, releases, správa definícií labels/milestones, members/repo policies, boards, CI schedules, registry retention/cleanup/retag a delete celého container repository/package, odovzdanie worktree externému nástroju. Každá doplnená akcia musí dodržať model cieľa, potvrdenia a obnovy. |

Delete vzdialeného git repozitára, hromadné mutácie, plný editor inline review, univerzálny shell prompt a automatické agentové zásahy nie sú súčasťou týchto etáp. Nové funkcie nesmú meniť stabilný význam panelov a navigačných klávesov.

## 13. Akceptačné scenáre a stav overenia

Návrh bol prešiel statickým klávesovým walkthrough voči tejto špecifikácii. Pri implementácii sú nasledujúce scenáre podmienkou prijatia; nejde o tvrdenie, že už existuje a bol spustený funkčný prototyp.

| Scenár | Klávesy a očakávaný výsledok |
| --- | --- |
| Prechod medzi hostmi | `1`, zvoliť GitLab pomocou `j/k`, Enter → fokus 2; zvoliť repo, Enter → fokus 3. Až druhé Enter mení aktívny projekt. Hlavička ukazuje GitLab aj celý namespace. |
| Nájsť a prečítať request | `Space v r`, `/retry`, Enter → NORMAL s query; Enter → otvorený detail/fokus 4; `d` → diff; Esc najprv vymaže highlight príslušného panelu, ďalšie Esc vráti poddetail a potom list s pôvodným kurzorom. |
| Text obsahujúci skratky | V issue detaile `c`, napísať `j/k q /retry? 123` a Enter. Všetko je text vrátane nového riadka; nevznikne quit, panel switch ani publikovanie. Esc → FORM s draftom. |
| Pomoc nad draftom | Po Esc z INSERT stlačiť `?`; v help `j/k`, Esc. Vráti sa FORM, Enter na body obnoví INSERT a pôvodný kurzor. Žiadny text sa nestratí. |
| Nulové zhody | `/zzznomatch`, Enter: `0 matches`, Enter neotvorí nesúvisiaci objekt. Esc vymaže search. `F` a filtre bez výsledkov ukážu samostatný empty stav s Edit/Clear filters. |
| Paleta bez výsledku | `Space Space`, napísať neexistujúcu akciu, Enter nič nespustí; Esc → BROWSE, `/` → SEARCH, opraviť query, Esc → BROWSE, Esc → pôvodný panel. |
| Presný repo cieľ | V `[2]` presunúť kurzor na iné repo bez Enter, stlačiť `e`. Formulár uvádza repo pod kurzorom, nie stále aktívne repo z hlavičky `[3]`. Esc z poľa a formulára všetko obnovia. |
| Neznámy výsledok zápisu | Publish komentára → timeout: draft zachovaný, UNKNOWN v Activity, žiadny automatický druhý komentár. Refresh overí remote výsledok pred retry. |
| Bezpečný merge | V detaile `M`: CONFIRM s Cancel. Enter na Cancel nezlúči. Po explicitnej voľbe Merge sa overí SHA. Nový commit vráti na review, queued/auto sa neoznačí Merged. |
| Držaný kláves | Držanie Enter pri otváraní detailu ani `M` pri otvorení potvrdenia nesmie dosiahnuť commit. Overiť release aj terminály bez release udalostí. |
| Návrat po refresh | Po close issue sa odstráni iba jeho riadok; kurzor ide na nasledujúci stabilný objekt a detail nepreskočí na iné issue. |
| Resize a úzky terminál | Z `[4]` prejsť 120 × 32 → 80 × 24 → 40 × 10 → 39 × 9 a späť. Fokus/scroll/draft zachované, skryté mutácie nefungujú. `3` na použiteľnom rozmere obnoví list. |
| Clone po create | Create uspeje, clone zlyhá. Výsledok uvádza dve odlišné fázy a Retry clone nevytvorí druhý remote projekt. |
| CI a cancel | Run → job → log; `k` vypne follow, nový výstup nemení pozíciu, `G` follow obnoví. Ctrl+c nesmie zrušiť remote job; Cancel job je explicitná akcia. |
| Issue labels a návrat | `Space v i`, Enter, `e`; otvoriť label picker, vybrať hodnotu, Esc → formulár bez zmeny, znovu otvoriť a Apply → Review/Save. Related request sa otvorí v detaile; Esc obnoví issue a scroll. |
| Spustenie CI/CD | `Space v c`, paleta Run pipeline; vybrať workflow/ref/inputs, Review → Run. Potvrdený dispatch sa nezamieňa za hotový deployment; nejednoznačný nový run sa nehádá podľa posledného riadka a neposiela sa druhý dispatch. |
| Manuálny deploy | V GitLab jobs vybrať MANUAL job → paleta Run manual job. Potvrdenie obsahuje environment/ref/job; Enter na predvolenom Cancel nič nespustí. GitHub waiting approval ponúkne web, ak natívna akcia nie je podporovaná. |
| Registry navigácia | `Space v g`, Enter na image → fokus 4/verzie, `j/k` a Enter na verziu → text/detaily; Esc obnoví verzie a ďalšie Esc list images. Kopírovanie pull príkazu nespustí Docker. |
| Priamy pull image | Registry → verzia → `p`; formulár ukáže digest/reference, platformu a engine endpoint. Enter v poli nič nesťahuje; explicitné Pull spustí jednu operáciu a Activity ukazuje výstup. Po úspechu sa overí prítomnosť v správnom image store. |
| Pull cez SSH alebo remote engine | Formulár ukáže skutočný cieľový daemon/connection; pri neznámom cieli je Pull blokované. Chýbajúci Docker/Podman neblokuje prehliadanie registries ani kopírovanie reference. |
| Zrušenie pull | V Activity otvoriť bežiaci pull a Cancel; overiť výsledok bez automatického mazania existujúcich images/cache. Ctrl+c na issue formulári nesmie zrušiť pull na pozadí. |
| GHCR bez repo väzby | Linked scope neukáže nesúvisiaci package len kvôli menu. Explicitný Owner scope ukáže UNLINKED a skutočný owner; chýbajúce package oprávnenie sa nezobrazí ako No images. |
| Mazanie container verzie | GHCR verzia s tagmi latest a v1.4.0 ukáže oba tagy v Delete version. Ak sa metadata/digest zmenia, vráti sa na Review. GitLab Delete tag sa nesmie označiť ako delete celého image repository. |
| Resize rozšírených pohľadov | Issue form, CI log aj registry detail prejdú 80 × 24 → 40 × 10 a späť s rovnakým fokusom, výberom a draftom. `1–4` ostávajú čísla panelov, nie pohľadov. |
| Chýbajúci provider | Chýbajúci glab vysvetlí stav GitLabu, gh workflow zostáva použiteľné. Auth/permission error nevytvorí falošný prázdny zoznam. |

Skutočne vykonané pri návrhu: kontrola navigácie, klávesových máp a rozloženia terminálového rozhrania; lokálne CLI help/verzie; kontrola oficiálnych dokumentácií pre rozdiely archívu, merge, CI/CD a registry; kontrola rozmerov textových wireframov a odkazov návrhu. Rozšírenie Issues/CI/CD/Registry vrátane priameho pull je statický návrh s akceptačnými scenármi, bez vykonania remote operácií alebo sťahovania images. Pri pull bol lokálne overený Docker CLI help; Podman kontrakt iba podľa oficiálnej dokumentácie.

Pred dodaním aplikácie zostáva overiť reálne key udalosti cez SSH, tmux a Zellij, clipboard/OSC 52, render wide/combining znakov a nízkeho kontrastu, autentifikáciu a oprávnenia oboch providerov, štruktúrované výstupy lokálnych CLI a skutočné remote preteky pri merge/timeoutoch. Statický walkthrough nie je test terminálovej kompatibility ani meranie použiteľnosti.
