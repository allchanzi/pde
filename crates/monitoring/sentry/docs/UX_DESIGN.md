# sentui — návrh TUI pre Sentry

Stav: návrh pred implementáciou, 23. november 2026. Jazyk rozhrania: angličtina, dokumentácia návrhu po slovensky, príklady s fiktívnymi dátami.

## 1. Zámer, rozsah a názov

`sentui` je terminálové pracovisko na triáž a debugovanie chýb v Sentry: nájsť relevantné issues, prečítať event so stack trace a breadcrumbs, skočiť na zodpovedajúci riadok v lokálnom kóde a issue vyriešiť, archivovať, priradiť alebo okomentovať. Podporuje sentry.io aj self-hosted inštanciu a viac organizácií.

Predpoklady (nemerané): používateľ je vývojár v PDE, často v tmux/Zellij alebo cez SSH. Najčastejšie workflow je ráno alebo po deployi prejsť nové a regressed issues jedného projektu a prostredia, otvoriť top frame v editore a issue vyriešiť. Správa alert pravidiel, dashboards a nastavení projektu ostáva vo webe.

**Názov:** `sentui` odporúčam ponechať. Je jednoznačný a hľadateľný. Kratšie `stui` by síce ladilo s `gtui`/`rtui`, ale koliduje s existujúcim nástrojom `s-tui` a nepripomína Sentry.

Výstupom je interakčná špecifikácia; nevyberá framework nad rámec rodiny (ratatui + crossterm + tui-helpers) a nemení susedné projekty.

## 2. Z čoho návrh vychádza

Základný kontrakt je **[gtui UX_DESIGN](../../gtui/docs/UX_DESIGN.md)**: poradie spracovania klávesov, NORMAL/INSERT/SEARCH/FORM, `Esc` nikdy nerobí quit, `Ctrl+c` nerobí quit, `gg` bez timeoutu, Space which-key s paletou `Space Space`, `/` = hľadanie v načítaných dátach, `F` = serverové filtre, stránkovanie `[Enter] Load more`, formuláre a drafty, potvrdenie s predvoleným Cancel a ochrana pred držaným klávesom, stavy Loading/Empty/No match/Stale/Auth, resize s minimom 40 × 10, Catppuccin Mocha s textovými stavmi, `TUI_FOOTER_PLAIN=1`. Tento dokument tieto pravidlá **neopakuje**; uvádza iba to, čím sa sentui líši alebo čo dopĺňa. Ak tu niečo nie je, platí gtui.

Implementácia použije `tuikit::NavKeys` pre `j/k/gg/G`, `whichkey` pre Space menu, `panels` pre rozloženie a `rustline` pre status/footer, rovnako ako rtui a pantsui.

## 3. Kontext, kurzor a cieľ akcie

Tri panely so stálymi číslami:

| Panel | Obsah | Čo robí Enter |
| --- | --- | --- |
| `[1] Context` | Host → organizácia → projekty (pripnuté, nedávne, projekt namapovaný na aktuálny adresár), prostredie, časové okno | Potvrdí rozsah a presunie fokus do `[2]`. |
| `[2] Work` | Pohľad `Issues` (predvolený), v M1 `Releases` | Otvorí issue/release v `[3]` a presunie doň fokus. |
| `[3] Details` | Náhľad alebo otvorený detail: issue summary a sekcie eventu | Aktivuje riadok zoznamu (frame, breadcrumb, event, odkaz); text nič nespustí. |

Fokus, kurzor, aktívny rozsah a otvorený objekt majú rovnaký význam aj vizuál ako v gtui (`>` v titulku, `>` riadok, `*` aktívny projekt). Zmena kurzora v `[1]` nemení zoznam, kým ju nepotvrdí Enter.

Ak nie je zvolené prostredie, rozsah je `All environments` a hlavička to vždy vypíše. Prostredie sa nikdy neodhaduje.

**Otvorený event** je jeden konkrétny event issue (predvolene latest). `J/K` prepína na staršie/novšie eventy toho istého issue; hlavička ukazuje `event 2 of 1.2k`. Akcie issue (resolve, archive…) cielia vždy na issue, nie na event; akcie eventu (yank event ID, open web) to majú v názve.

Detail má sekcie `Stack trace`, `Breadcrumbs`, `Tags`, `Context` a `Events`, prepínané cez `Space d …` alebo paletu `Details: …`. Prepnutie sekcie ostáva v rámci rovnakého eventu a uloží návratový bod. `Tab` stále mení panel.

### Hromadná triáž (M1)

MVP pracuje s jedným issue. M1 pridá označovanie, lebo triáž desiatok rovnakých issues je hlavný dôvod existencie nástroja:

- `x` prepne označenie riadka pod kurzorom a kurzor neposúva. Označený riadok má `+` vľavo, okrem farby.
- Status ukazuje `3 marked`. Pri označených riadkoch footer mení hint na `re[s]olve 3`; cieľ je teda vždy viditeľný.
- Akcia s označenými riadkami cieli iba na ne, nikdy na kurzor navyše. Bez označení cieli na kurzor.
- `Esc` v NORMAL najprv zruší search highlight, potom označenia (s hlásením `Cleared 3 marks`), až potom ide späť.
- Zmena filtra alebo refresh označenia drží podľa ID; riadok, ktorý zmizol, sa z označení vyradí a status to oznámi.
- Hromadné akcie vždy otvoria CONFIRM so zoznamom cieľov, aj keď je jednotlivá akcia bez potvrdenia.

## 4. Obrazovky a terminálové rozmery

Široká obrazovka (≥ 110 × 28): ľavý stĺpec 34 buniek s `[1]`, pravý stĺpec delí `[2]` a `[3]` približne 45 : 55 vertikálne. Na 80 × 24 sa `[1]` zbalí na titulkový riadok:

### Zoznam issues, 80 × 24

```text
sentui | acme / checkout-api | production | last 24h                            
Issues | is:unresolved | last updated 14:32 | READY                             
[1] Context: sentry.io / acme / checkout-api / production                       
+-> [2] Issues ----------------------------------------------------------------+
|is:unresolved - sort LAST SEEN - 25 loaded - more available                   |
|                                                                              |
|> ERROR TypeError: Cannot read 'amount'      1.2k  84u  NEW         2m        |
|  ERROR CheckoutTimeout: gateway 504          311  40u  REGRESSED   9m        |
|  WARN  Slow query orders.list                 97   3u  ONGOING     1h        |
|  ERROR KeyError: 'currency'                   12   2u  ESCALATING  3h        |
|                                                                              |
|  [Enter] Load more                                                           |
|                                                                              |
|                                                                              |
+------------------------------------------------------------------------------+
+-[3] Preview - CHECKOUT-API-1F3 - text ---------------------------------------+
|TypeError: Cannot read properties of undefined (reading 'amount')             |
|first seen 2d ago | last seen 2m ago | release 2.14.0 | unassigned            |
|top frame: src/payments/charge.ts:42 in computeTotal  IN APP                  |
|                                                                              |
|[Enter] Details  re[s]olve  [c]omment  [o]pen web                             |
+------------------------------------------------------------------------------+
NORMAL | focus 2 | cursor CHECKOUT-API-1F3 | READY                              
[Enter] Details  re[s]olve  [c]omment  [F] Filters  [Space] menu  [?] Help      
```

Stĺpce: level (`ERROR/WARN/INFO/FATAL`, nie iba farba), titulok, events, users, substatus (`NEW`, `REGRESSED`, `ESCALATING`, `ONGOING`), last seen. Titulok sa skracuje na konci, počty a substatus sa nikdy neodrežú. Assignee je v náhľade a pri šírke ≥ 110 aj ako stĺpec.

### Otvorený event, 80 × 24

```text
sentui | acme / checkout-api | production | last 24h                            
CHECKOUT-API-1F3 | event 2 of 1.2k | UNRESOLVED | READY                         
[1] Context: sentry.io / acme / checkout-api / production                       
[2] Issues: CHECKOUT-API-1F3 | 25 loaded                                        
+-> [3] Event a83f29d1 - Stack trace - list -----------------------------------+
|TypeError: Cannot read properties of undefined (reading 'amount')             |
|latest - 14:30:12 - release 2.14.0 - user 7f2e - Firefox 128                  |
|                                                                              |
|> src/payments/charge.ts:42   computeTotal          IN APP  LOCAL             |
|      40 |   const items = cart.items;                                        |
|      41 |   const tax = rate(cart);                                          |
|    > 42 |   return cart.discount.amount + tax;                               |
|      43 | }                                                                  |
|  src/payments/charge.ts:18   pay                   IN APP  LOCAL             |
|  src/routes/checkout.ts:77   post                  IN APP  LOCAL             |
|  [Enter] Show 12 library frames                                              |
|                                                                              |
|Sections: Stack trace | Breadcrumbs | Tags | Context | Events                 |
|                                                                              |
|                                                                              |
|                                                                              |
+------------------------------------------------------------------------------+
NORMAL | focus 3 | frame charge.ts:42 | event 2/1.2k                            
[Enter] Toggle  [e]ditor  [J/K] Event  [y]ank  [Space] menu  [?] Help           
```

Frame `IN APP` má predvolene rozbalený kontext zdroja, library frames sú zbalené do jedného riadka `[Enter] Show N library frames`. `LOCAL` znamená, že cesta sa podarila namapovať na súbor v lokálnom checkoute (pozri §9). Enter na frame prepne rozbalenie, `e` otvorí lokálny súbor. Kurzor zostáva na hlavičke frame, nie v zdrojových riadkoch.

### Minimum, 40 × 10

```text
checkout-api | Issues | production      
[1] [2] [3] | focus 2                   
+-> [2] Issues ------------------------+
|unresolved | 25 loaded | more         |
|> ERR TypeError: amount     NEW       |
|  ERR CheckoutTimeout      REGR       |
|  WRN Slow query orders     ONG       |
+--------------------------------------+
NORMAL | CHECKOUT-API-1F3 | READY       
[Enter] Open [Space] menu [?] Help      
```

Resize pravidlá, správanie pri < 40 × 10 a zachovanie fokusu/draftu sú rovnaké ako v gtui §4. Stack trace a breadcrumbs zachovávajú riadky a Left/Right posúvajú horizontálne; správa výnimky sa zalamuje.

## 5. Klávesový kontrakt

Navigácia v NORMAL je **identická s gtui §5**, s jediným rozdielom: panely sú tri, teda `1–3` a cyklus Tab/`h/l` cez tri panely. Doplnky:

| Kláves | Kontext | Akcia | Poznámka |
| --- | --- | --- | --- |
| `J` / `K` | `[3]` otvorený issue | Starší / novší event | Na okraji `Oldest event` / `Latest event`, bez wrap. Zachová sekciu a pozíciu v nej, ak existuje. |
| `x` | `[2]` Issues (M1) | Označiť/odznačiť riadok | Pozri hromadnú triáž. |

### Priame kontextové akcie

| Kláves/hint | Kontext | Výsledok |
| --- | --- | --- |
| `[r]efresh` | Pracovisko | Rovnako ako gtui. `r` nikdy neznamená resolve. |
| `re[s]olve` | Issue v `[2]` alebo `[3]` | Prepne Resolved ↔ Unresolved hneď, bez potvrdenia; je to vratné rovnakým klávesom. Hint ukazuje aktuálny smer (`re[s]olve` / `un[s]olve`). Status: `Resolved CHECKOUT-API-1F3 · s to undo`. |
| `[c]omment` | Issue | Draft poznámky do Activity issue, ako komentár v gtui. |
| `[o]pen web` | Issue alebo event | URL v browseri. |
| `[y]ank` | Issue, event, frame | Short ID / event ID / `path:line` podľa kontextu, menu hovorí čo. Fallback bez clipboardu ako v gtui. |
| `[e]ditor` | Frame označený `LOCAL` | Otvorí `$VISUAL`/`$EDITOR` na súbore a riadku (§9). Na frame bez mapovania je nedostupné s dôvodom `No local file for this frame`. |

Archive, Resolve in next release, Assign, Assign to me, Bookmark, Subscribe a v M1 Merge issues sú pomenované akcie v palete a Space menu. Delete issue je mimo MVP. `a` je zámerne neviazané, aby nekolidovalo s `[a]dd` v gtui a PDE. `d` nikdy nemaže.

### Space menu

```text
Space
  Space  Actions             searchable palette
  v      Views
    i      Issues
    r      Releases          M1
  d      Details sections
    s      Stack trace
    b      Breadcrumbs
    t      Tags
    c      Context
    e      Events
  i      Issue
    s      Resolve / Unresolve
    n      Resolve in next release
    a      Archive…
    m      Assign to me
    A      Assign…
    b      Bookmark
  r      Refresh
  f      Find                same as /
  F      Filters             same as F
  a      Activity            local operations
  ,      Settings            hosts, orgs, path mappings, appearance
  y      Yank
  ? / h  Help
  q      Close / quit
```

Popup, Backspace/Esc v prefixe, `Unknown key` a paleta sa správajú ako v gtui. Synonymá palety: `ignore` → Archive, `mute` → Archive, `fix` → Resolve, `owner` → Assign. Jedna deklarácia akcií generuje dispatch, help, which-key aj footer.

## 6. Vyhľadávanie a filtre

`/` hľadá v načítaných riadkoch (titulok, culprit, short ID) a v otvorenej sekcii detailu, rovnako ako gtui §6.

`F` otvorí FILTER formulár so serverovou query. Pole `Query` prijíma natívnu syntax Sentry (`is:unresolved level:error release:2.14.0`), ďalej sú výbery Environment, Period (`1h`, `24h`, `7d`, `14d`, vlastné), Sort (`Last seen`, `First seen`, `Events`, `Users`, `Trends` podľa podpory hosta) a skratky `Assigned to me`, `Unassigned`, `For review`. Vybrané polia sa skladajú do query, ktorá je pod formulárom viditeľná presne v tvare, aký sa pošle. Neznámy token neopravujeme; chybu servera ukážeme pri poli.

Uložené hľadania sú v `[1]` pod projektom (`Saved: For review`, `Saved: My issues`). Enter na nich aplikuje query rovnako ako Apply vo formulári.

Stránkovanie po 25 riadkoch cez cursor Sentry API, s rovnakými pravidlami `Load more`, počítadiel a stabilného ID ako gtui. Issue, ktoré po resolve prestane vyhovovať `is:unresolved`, **zostane v zozname do ďalšieho refreshu** so stavom `RESOLVED` a prečiarknutím aj textom. Riadky teda pod kurzorom počas triáže neposkakujú a `s` sa dá vrátiť. Refresh ho potom odstráni a kurzor ide na nasledujúci riadok.

## 7. Potvrdenia

| Operácia | Spôsob potvrdenia |
| --- | --- |
| Čítanie, refresh, open web, yank, editor | Bez potvrdenia. |
| Resolve / Unresolve jedného issue, Bookmark, Assign to me | Bez potvrdenia; okamžite vratné, výsledok v statuse a Activity. |
| Comment, Assign… | Obsah a cieľ v jednom formulári, explicitné Publish/Assign. |
| Archive jedného issue | CONFIRM s podmienkou (`Until escalating`, `Forever`, `For duration`, `Until N events/users`) a Cancel predvolene. |
| Resolve in next release | CONFIRM s názvom release, ktorý Sentry použije, ak ho host vráti; inak text `next release created after now`. |
| Hromadné akcie (M1) | CONFIRM s počtom a zoznamom short ID; pri > 10 cieľoch súhrn a scrollovateľný zoznam. |
| Merge issues (M1) | Zoznam zlučovaných issues a výsledný primárny issue; Cancel predvolene. Neoznačuje sa ako vratné. |
| Delete issue | Mimo MVP, bez `d`/`dd`. |

```text
+-CONFIRM - Archive issue -------------------------------------+
|Target  CHECKOUT-API-1F3  TypeError: Cannot read 'amount'     |
|Project acme / checkout-api                                   |
|Until   [ Escalating          v ]                             |
|                                                              |
|Reversible: Unarchive from issue detail or Activity.          |
|                                                              |
|                > [Cancel]   [Archive]                        |
+--------------------------------------------------------------+
```

## 8. Workflow

**Ranná triáž.** `sentui` v adresári projektu → `[1]` už má namapovaný projekt a posledné prostredie → `[2]` Issues s `is:unresolved`, sort Last seen. `j/k` mení náhľad v `[3]`; Enter otvorí latest event; `e` na top `LOCAL` frame otvorí editor, po návrate je obrazovka obnovená s rovnakým fokusom. `s` vyrieši issue, `Esc` vráti zoznam s rovnakým kurzorom.

**Regresia po deployi.** `F`, Period `1h`, Query `is:regressed`, Apply. Hlavička aj filter riadok ukazujú aktívny rozsah. `Space d t` zobrazí tags (release, browser, server), `J/K` prechádza eventy a overí, či sa týka iba nového release.

**Priradenie.** `Space i A` otvorí picker členov/teams projektu so SEARCH; Enter priradí, Esc zruší bez zmeny.

**Releases (M1).** `Space v r` zobrazí releases projektu s počtom nových issues a crash-free rate, ak ich host dodá. Enter otvorí release a jeho nové issues; tie sa správajú rovnako ako zoznam v `[2]`.

## 9. Dáta, autentifikácia a lokálne mapovanie

Zdroj dát je Sentry REST API, nie `sentry-cli`; CLI nemá príkazy na zoznam issues/eventov. Token sa hľadá v poradí `SENTRY_AUTH_TOKEN`, potom `~/.sentryclirc` (rovnaký súbor, ktorý používa `sentry-cli`), potom Settings. Token sa nikdy nezobrazí ani nezaloguje; Settings ukazujú iba zdroj a scopes. Na M0 stačí read scope (`event:read`, `project:read`, `org:read`); zápisové akcie pri chýbajúcom `event:write` sú v palete nedostupné s dôvodom `Token lacks event:write`, nie skryté.

Viac hostov a organizácií je v `[1]`. Rate limit (429) pozastaví prefetch náhľadov, zobrazí host a čas `Retry-After` a ponechá dáta. Náhľad v `[3]` sa pri rýchlom `j/k` načíta až po 150 ms pokoja na riadku a staršia odpoveď neprepíše novší kurzor.

**Mapovanie frame → lokálny súbor.** Predvolene sa skúšajú v poradí:

1. `Settings → Path mappings`: prefix z eventu → lokálny koreň, napr. `/app/` → `~/code/checkout-api/`.
2. Koreň git repozitára aktuálneho adresára + `abs_path`/`filename` frame po odstránení bežných prefixov (`webpack://`, `app:///`, `/app/`).
3. PDE register projektov ako zoznam kandidátnych koreňov.

Frame je `LOCAL` iba vtedy, ak súbor existuje. Ak lokálny súbor nezodpovedá verzii (release commit ≠ HEAD a host dodá commit), status pri otvorení upozorní `Local HEAD differs from release 2.14.0 (a83f29d)`; otvorí sa aj tak. Editor dostane `+line file` pre vi-rodinu, inak iba súbor. Konfigurovateľný `editor_command` s `{file}` a `{line}` rieši ostatné editory.

## 10. Stavy a spätná väzba

Platí tabuľka gtui §10. Doplnky:

| Stav | Zobrazenie a zotavenie |
| --- | --- |
| Projekt bez eventov v okne | `No unresolved issues in last 24h` + akcia Edit filters (Period). Nejde o chybu. |
| Event zmazaný retenciou | V `Events` riadok `Event no longer available (retention)`; issue zostáva použiteľné. |
| Bez stack trace | Sekcia ukáže `No stack trace in this event` a ponúkne Breadcrumbs/Context. |
| Minifikovaný frame bez source map | Frame s `MINIFIED`, bez `LOCAL`; vysvetlenie v náhľade. |
| Chýbajúci scope tokenu | Konkrétny chýbajúci scope a v ktorej akcii; čítanie funguje ďalej. |
| Self-hosted staršej verzie | Nepodporované pole/sort ako `UNKNOWN` a nedostupná voľba s dôvodom, nie pád. |

Periodický refresh je predvolene vypnutý; voliteľný interval najskôr 60 s a nové issues iba oznámi (`3 new issues · r to refresh`) bez preusporiadania.

## 11. Integrácia s PDE a rodinou TUI

Rovnako ako gtui §11: capability `sentui`, samostatné okno s príkazom `sentui .`, bez Alt skratiek a bez `Ctrl+a`. Mapovanie projekt → Sentry org/projekt sa ukladá v Settings sentui podľa koreňa repozitára, nie v registri PDE. PDE register sentui iba číta.

```sh
projects register my-project /path/to/my-project \
  --capability sentui \
  --command sentui='sentui .'
```

Odovzdanie terminálu editoru používa rovnaký mechanizmus ako Edit externally v gtui a pantsui: obnova obrazovky po návrate, nenulový exit editora sa iba oznámi.

## 12. Etapy

| Etapa | Výsledok |
| --- | --- |
| M0 — čítanie | Hosty/orgy/projekty/prostredia, Issues s filtrami a saved searches, detail eventu so všetkými sekciami, `J/K` eventy, mapovanie a otvorenie v editore, yank/web, stavy chýb. |
| M1 — triáž | Resolve/unresolve, archive s podmienkami, resolve in next release, assign, comment, bookmark, hromadné označenie, Activity, Releases, PDE capability. |
| M2 — rozšírenie | Merge issues, performance/trace pohľad, cron/uptime monitory, linkovanie issue na gtui PR podľa commitu. |

Delete issue, správa alert pravidiel a nastavení projektu nie sú súčasťou etáp.

## 13. Akceptačné scenáre a stav overenia

| Scenár | Klávesy a očakávaný výsledok |
| --- | --- |
| Rozsah | `1`, `j/k` na iný projekt bez Enter: `[2]` sa nemení. Enter → nový zoznam, fokus 2, hlavička s projektom aj prostredím. |
| Náhľad bez skákania | Rýchle `jjjj`: náhľad sa načíta iba pre posledný riadok, staršia odpoveď neprepíše `[3]`. |
| Event a frame | Enter → fokus 3, Stack trace; `j` na frame, Enter rozbalí/zbalí; `e` otvorí editor na riadku; po návrate rovnaký fokus a scroll. |
| Frame bez mapovania | `e` na library/MINIFIED frame: nič sa nespustí, status vysvetlí dôvod. |
| Prechod eventov | `J` × 3, `Space d b`, `K`: sekcia Breadcrumbs zostáva, hlavička ukazuje číslo eventu; na latest `K` hlási `Latest event`. |
| Vratný resolve | `s` v zozname: riadok ostane s `RESOLVED`, kurzor sa nepohne; `s` znova → `UNRESOLVED`. `r` → resolved riadok zmizne, kurzor na nasledujúcom. |
| Archive | `Space i a`: CONFIRM, fokus na Cancel; držaný Enter z otvorenia nič nearchivuje. |
| Text so skratkami | `c`, napísať `s r q /x J K 1`, Enter: všetko je text, nič sa nevyrieši ani nezatvorí. Esc → FORM s draftom. |
| Hromadne (M1) | `x` na troch riadkoch, `s` → CONFIRM s tromi short ID. Esc v NORMAL po zrušení → `Cleared 3 marks`, ďalšie Esc nič nezmení na koreni. |
| Chýbajúci scope | Token iba s read scopes: paleta ukáže Resolve ako nedostupné s `Token lacks event:write`; čítanie funguje. |
| Rate limit | 429 pri prefetchi: dáta ostanú, status s hostom a časom, manuálny Retry. |
| Resize | Z otvoreného frame 120 × 32 → 80 × 24 → 40 × 10 → 39 × 9 a späť: fokus, frame, sekcia a označenia zachované. |

Pri návrhu boli prečítané a overené: gtui UX návrh, tui-helpers a prítomnosť `sentry-cli` lokálne. Sentry API (issue statusy, substatusy, podmienky archive, scopes, stránkovanie) vychádza z verejnej dokumentácie a pred implementáciou treba overiť proti sentry.io aj cieľovej self-hosted verzii. Overenie key udalostí v tmux/Zellij/SSH a release eventov pre ochranu potvrdení je otvorené rovnako ako v gtui.
