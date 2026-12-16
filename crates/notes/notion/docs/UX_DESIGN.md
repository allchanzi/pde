# ntui — návrh TUI pre Notion

Stav: návrh pred implementáciou, 23. november 2026. Jazyk rozhrania: angličtina, dokumentácia návrhu po slovensky, príklady s fiktívnymi dátami.

## 1. Zámer, rozsah a názov

`ntui` je terminálový klient Notion na rýchlu prácu bez opustenia terminálu: nájsť a prečítať stránku, prejsť riadky databázy (data source) s filtrami, zmeniť vlastnosti (status, termín, vlastník), zaškrtnúť to-do, rýchlo zapísať novú položku do Inboxu alebo Tasks a pridať komentár či krátky blok textu.

Predpoklady (nemerané): používateľ má v Notione wiki a niekoľko pracovných databáz (tasks, notes, meeting notes). Najčastejšie úkony sú quick capture, kontrola vlastných otvorených úloh a dohľadanie stránky. Plnohodnotné písanie dlhých dokumentov, úpravy layoutu, databázových pohľadov a zdieľania ostávajú v aplikácii Notion. ntui nie je náhrada editora, ale rýchly vstup a triáž.

**Názov:** `ntui`, v jednej rade s `gtui` a `rtui`. Alternatívu `notui` neodporúčam, lebo sa číta ako „no TUI“.

Výstupom je interakčná špecifikácia v rámci rodiny ratatui + crossterm + tui-helpers; susedné projekty sa nemenia.

## 2. Z čoho návrh vychádza

Základný kontrakt je **[gtui UX_DESIGN](../../gtui/docs/UX_DESIGN.md)**: poradie spracovania klávesov, NORMAL/INSERT/SEARCH/FORM, `Esc` nikdy nerobí quit, `Ctrl+c` nerobí quit, `gg` bez timeoutu, Space which-key s paletou `Space Space`, `/` = hľadanie v načítaných dátach, `F` = serverové filtre, stránkovanie `[Enter] Load more`, formuláre, drafty a potvrdenia s predvoleným Cancel, stavy, resize s minimom 40 × 10, Catppuccin Mocha s textovými stavmi a `TUI_FOOTER_PLAIN=1`. Dokument uvádza iba rozdiely a doplnky; inak platí gtui.

Implementácia použije `tuikit::NavKeys`, `whichkey`, `panels`, `rustline` a pre editáciu textu `ratatui-textarea` ako rtui.

## 3. Kontext, kurzor a cieľ akcie

| Panel | Obsah | Čo robí Enter |
| --- | --- | --- |
| `[1] Places` | `Search…`, `Inbox` (nastavená cieľová data source), Pinned (lokálne), Recent (lokálna história), Workspace (stránky najvyššej úrovne zdieľané s integráciou), Data sources, uložené filtre pod data source | Nastaví kontajner pre `[2]` a presunie doň fokus. `Search…` otvorí SEARCH. |
| `[2] Items` | Obsah kontajnera: riadky data source, podstránky stránky alebo výsledky hľadania. Titulok ukazuje cestu kontajnera. | Stránku otvorí v `[3]` a presunie doň fokus. Data source alebo vnorenú databázu otvorí ako nový kontajner v `[2]`. |
| `[3] Page` | Náhľad stránky (text) alebo otvorená stránka v režime blokov (list) | Na bloku s odkazom, podstránkou alebo vnorenou databázou ich otvorí; na texte nič. |

Fokus, kurzor, otvorený objekt a vizuál sú rovnaké ako v gtui. Pohyb v `[2]` mení iba náhľad v `[3]`.

**Hierarchia.** `h/l` ostávajú pre panely ako v celej rodine, nie pre hĺbku stromu. Do hĺbky sa ide cez Enter a späť cez `-` (rodičovský kontajner v `[2]`, ako vim-vinegar) alebo `Esc`/`Ctrl+o` (história otvorení v `[3]`). Cesta je vždy v hlavičke: `Team Space / Tasks / Write release notes`. Podstránka otvorená z `[3]` sa otvorí v `[3]` a zapíše návratový bod; paleta ponúkne `List children in [2]`.

**Text vs. bloky.** Náhľad `[3]` je renderovaný text (`j/k` scrolluje). Po Enter z `[2]` je stránka v režime **blokov**: `j/k` presúva kurzor po blokoch najvyššej úrovne a rozbalených toggle. Typ je v titulku (`- blocks - list`). Akcie stránky (`p`, `c` bez bloku, `o`, `y`) cielia na stránku, akcie bloku (`e`, `x`, `a`, Delete block) na blok pod kurzorom. Menu a formulár cieľ vypíšu.

MVP pracuje s jedným objektom naraz, bez označovania viacerých riadkov.

## 4. Obrazovky a terminálové rozmery

Široká obrazovka (≥ 110 × 28): `[1]` vľavo 34 buniek, `[2]` a `[3]` vpravo pod sebou približne 45 : 55. Na šírke ≥ 140 sa `[2]` a `[3]` dajú vedľa seba, lebo stránky sú vysoké a čitateľnosť riadkov databázy na šírke netrpí.

### Data source, 80 × 24

```text
ntui | Team Space / Tasks | Notion / personal                                   
Tasks | data source | last updated 14:32 | READY                                
[1] Places: Pinned / Tasks                                                      
+-> [2] Tasks - data source ---------------------------------------------------+
|Status is not Done - sort Due asc - 18 loaded - more available                |
|                                                                              |
|> TODO     Write release notes          Nov 24   Alex                         |
|  DOING    Renew TLS certificate        Nov 25   Nina                         |
|  TODO     Plan Q1 roadmap              Dec 02   -                            |
|  BLOCKED  Migrate billing export       -        Sam                          |
|                                                                              |
|  [Enter] Load more                                                           |
|                                                                              |
|                                                                              |
+------------------------------------------------------------------------------+
+-[3] Preview - Write release notes - text ------------------------------------+
|Status TODO | Due Nov 24 | Owner Alex | Tags docs                             |
|                                                                              |
|Release notes for 2.14                                                        |
|  - Retry failed payments                                                     |
|  [ ] Collect screenshots                                                     |
+------------------------------------------------------------------------------+
NORMAL | focus 2 | cursor Write release notes | READY                           
[Enter] Open  [a]dd  [p]roperties  [c]omment  [Space] menu  [?] Help            
```

Stĺpce riadkov sa berú zo schémy: title vždy, potom až tri vlastnosti v poradí `Status/Select`, `Date`, `People`, ktoré sa dajú v Settings zmeniť pre konkrétnu data source. Hodnoty sú text, farba Notion tagov je iba doplnok.

### Stránka v režime blokov, 80 × 24

```text
ntui | Team Space / Tasks / Write release notes | Notion / personal             
Page | 14 blocks | last edited 14:20 by Alex | READY                            
[1] Places: Pinned / Tasks                                                      
[2] Tasks: Write release notes | 18 loaded                                      
+-> [3] Write release notes - blocks - list -----------------------------------+
|Status TODO | Due Nov 24 | Owner Alex | Tags docs                             |
|                                                                              |
|  H2    Release notes for 2.14                                                |
|  BULL  Retry failed payments                                                 |
|> TODO  [ ] Collect screenshots                                               |
|  BULL  Webhook signature fix (see @Payments spec)     RICH                   |
|  PAGE  > Draft announcement                                                  |
|  CODE  bash  make release VERSION=2.14                                       |
|  SYNC  Release checklist                              READ ONLY              |
|                                                                              |
|  [Enter] Load more blocks                                                    |
|                                                                              |
|                                                                              |
|                                                                              |
|                                                                              |
|                                                                              |
+------------------------------------------------------------------------------+
NORMAL | focus 3 | block to_do | 14 loaded                                      
[x] Toggle  [e]dit  [a]dd below  [c]omment  [Space] menu  [?] Help              
```

Druh bloku je v ľavom textovom stĺpci, takže nezávisí od farby ani ikon. `RICH` označuje text s formátovaním, odkazmi alebo zmienkami, ktorý MVP needituje inline (§7). `READ ONLY` sú bloky, ktoré API nedovoľuje meniť alebo ich ntui nepodporuje. Toggle je `[+]`/`[-]` a Enter ho rozbalí.

Renderovanie: nadpisy, zoznamy, to-do (`[ ]`/`[x]`), quote, callout s textovým prefixom, code bez zalamovania s Left/Right posunom, tabuľky ako mriežka s orezaním buniek, obrázky a súbory ako `[image] caption` s `[o]pen`, bookmark/embed ako URL, column list linearizovaný so značkami `Column 1/2`. Nepodporovaný blok sa zobrazí ako `[unsupported: type]`, nikdy nezmizne potichu.

### Quick capture

```text
+-FORM - Add to Tasks ------------------------------------------+
|Target  Team Space / Tasks (data source)                       |
|                                                               |
|Name    [ Check CI quota on gateway_                         ] |
|Status  [ TODO                v ]                              |
|Due     [ 2026-11-26            ]                              |
|Owner   [ (none)              v ]                              |
|Body    [ first line becomes paragraph                       ] |
|                                                               |
|            [Cancel]   [Create]   [Create and open]            |
+---------------------------------------------------------------+
INSERT | Name | Tab next field | Esc FORM                        
```

Formulár sa generuje zo schémy cieľovej data source. Podporované typy na zápis: title, rich text (plain), select, status, multi-select, date, checkbox, number, url, email, people. Ostatné (relation, formula, rollup, files…) sa zobrazia read-only s textom `Edit on web`. Pole `Body` vytvorí prvý odsek stránky. `Create and open` otvorí novú stránku v `[3]`.

### Minimum, 40 × 10

```text
Tasks | data source                     
[1] [2] [3] | focus 2                   
+-> [2] Tasks -------------------------+
|not Done | 18 loaded | more           |
|> TODO  Write release notes           |
|  DOING Renew TLS certificate         |
|  TODO  Plan Q1 roadmap               |
+--------------------------------------+
NORMAL | Write release notes            
[Enter] Open [Space] menu [?] Help      
```

Resize, správanie pri < 40 × 10 a zachovanie draftov sú rovnaké ako v gtui §4.

## 5. Klávesový kontrakt

Navigácia v NORMAL je **identická s gtui §5**, iba s tromi panelmi (`1–3`). Doplnky:

| Kláves | Kontext | Akcia | Poznámka |
| --- | --- | --- | --- |
| `-` | `[2]` | Rodičovský kontajner | Na koreni Places bez efektu s `Already at top`. Alias v palete `Go to parent`. |
| `Enter` | `[3]` blok toggle | Rozbaliť/zbaliť | Na `PAGE`/`DB` bloku otvorí cieľ; na bloku s odkazmi ponúkne výber odkazu. |

### Priame kontextové akcie

| Kláves/hint | Kontext | Výsledok |
| --- | --- | --- |
| `[r]efresh` | Pracovisko | Ako gtui. |
| `[a]dd` | `[2]` data source → Add form; `[2]` podstránky → nová podstránka; `[3]` bloky → nový blok pod kurzorom | Rovnaký význam ako `[a]dd` v gtui a PDE: vytvoriť nový objekt v tom, čo je fokusované. Blok sa predvolene pridá ako paragraph, typ sa dá zmeniť vo formulári. |
| `[e]dit` | Blok bez `RICH` a `READ ONLY` | Inline editácia textu bloku v INSERT. Enter v code/multiline pridá riadok, inak uloží; Esc → FORM s draftom. |
| `[p]roperties` | Stránka (riadok v `[2]` alebo otvorená v `[3]`) | Formulár vlastností zo schémy, explicitné Save. |
| `[x]` toggle | To-do blok; v `[2]` checkbox vlastnosť, iba ak je v zobrazených stĺpcoch práve jedna | Zapisuje do Notionu, preto sa najprv opýta (`Confirm`: cieľ, zmena `☐ → ☑`, `[y]`/`[Esc]`); vratné rovnakým klávesom. Pri žiadnej alebo viacerých checkbox vlastnostiach je nedostupné s dôvodom a ostáva cez `p`. |
| `[c]omment` | Stránka alebo blok | Komentár k stránke, alebo k bloku pod kurzorom v režime blokov. |
| `[o]pen web` | Stránka, blok, súbor | Otvorí URL v browseri alebo aplikácii Notion. |
| `[y]ank` | Stránka, blok | Kopíruje URL; menu ponúkne aj ID a text bloku. |

Move to trash, Restore, Delete block, Duplicate, Edit externally (M2) a Change block type sú pomenované akcie v palete. `d` nikdy nemaže, `n` nie je New.

### Space menu

```text
Space
  Space  Actions             searchable palette
  s      Search workspace    server search, results in [2]
  g      Go
    i      Inbox
    p      Pinned
    r      Recent
    u      Parent            same as -
  n      New
    i      Inbox item        quick capture to Inbox
    p      Page here         child of current container
    b      Block below
  p      Pin / unpin page
  r      Refresh
  f      Find                same as /
  F      Filters             same as F
  a      Activity            local operations and undo
  ,      Settings            token, Inbox target, columns, appearance
  y      Yank
  ? / h  Help
  q      Close / quit
```

Synonymá palety: `database` → data source, `task`/`todo` → Add/Toggle, `archive`/`delete page` → Move to trash, `capture`/`note` → Inbox item.

## 6. Hľadanie, filtre a stránkovanie

Tri odlišné nástroje, každý so svojím kontextom v statuse:

| Nástroj | Kláves | Čo robí |
| --- | --- | --- |
| Lokálne hľadanie | `/`, `n/N` | V načítaných riadkoch `[2]` alebo v texte `[3]`, ako gtui. |
| Hľadanie vo workspace | `Space s`, `[1] Search…` | Serverové hľadanie podľa názvu cez Notion search. SEARCH vstup, Enter pošle query; výsledky sú kontajner `Search: release` v `[2]` s typom (`PAGE`/`DB`) a cestou rodiča. Notion search nepozná celý text stránok a vidí iba obsah zdieľaný s integráciou; prázdny výsledok to povie. |
| Filtre data source | `F` | Formulár filtra a triedenia zo schémy: vlastnosť, operátor podľa typu, hodnota; viac podmienok spojených cez AND/OR. Aktívny filter je trvalo nad zoznamom (`Status is not Done · Owner is me`). Uložiť ako `Saved: …` pod data source v `[1]`. |

Databázové pohľady z aplikácie Notion API neposkytuje v stabilnej forme; uložené filtre sú preto lokálne a pomenované tak, aby sa nezamieňali s pohľadmi v Notione.

Stránkovanie po 50 riadkoch / 100 blokoch cez cursor API; ostatné pravidlá (Load more, počítadlá, stabilné ID, kurzor po zmiznutí riadka) ako gtui §6. Riadok, ktorý po zmene vlastnosti prestane vyhovovať filtru, ostáva do ďalšieho refreshu označený `NO LONGER MATCHES`, aby kurzor počas úprav neposkakoval.

## 7. Editácia, konflikty a potvrdenia

**Čo sa edituje inline.** Iba bloky, ktorých rich text neobsahuje formátovanie, odkazy, zmienky ani rovnice. Ostatné majú `RICH` a `e` na nich vypíše `Formatted text — edit on web ([o])`. Dôvod: plain-text editácia by potichu zmazala formátovanie. Edit externally pre celú stránku ako Markdown je M2 a vyžaduje vlastný návrh bezstratového prevodu.

**Konflikty.** Pred zápisom sa porovná `last_edited_time` bloku/stránky s hodnotou pri otvorení. Ak sa líši, `Changed remotely`: draft ostane, ukáže sa nová verzia a Save treba zopakovať. Nikdy sa nezapíše naslepo cez cudziu zmenu.

| Operácia | Spôsob potvrdenia |
| --- | --- |
| Čítanie, refresh, open web, yank, pin | Bez potvrdenia. |
| Toggle to-do / checkbox | S potvrdením (`Confirm`), vratné rovnakým klávesom a v Activity. |
| Add, edit bloku, properties, comment, quick capture | Obsah a cieľ v jednom formulári, explicitné Save/Create/Publish. Enter v jednoriadkovom poli ide na ďalšie pole, nikdy neodosiela. |
| Delete block | CONFIRM s textom bloku a počtom vnorených blokov, Cancel predvolene; Activity ponúkne Restore, ak ho API pre daný blok umožní. |
| Move to trash (stránka) | CONFIRM s cestou stránky, Cancel predvolene, text `Subpages move to trash too`. Activity ponúkne Restore. |
| Úpravy schémy, zdieľania, presun stránok | Mimo rozsahu. |

## 8. Workflow

**Quick capture.** `Space n i` z ľubovoľného panelu → formulár Add to Inbox v INSERT na Name; napísať, `Tab` na Due, `Create`. Fokus a kurzor pod formulárom sa obnovia; status `Created "Check CI quota" in Inbox · Space a to undo`.

**Moje otvorené úlohy.** `[1] Tasks / Saved: My open` Enter → `[2]` filtrovaný zoznam; `j/k` s náhľadom; `p` → Status `DOING`, Save; riadok ostane na mieste s novým stavom.

**Dohľadať a prečítať stránku.** `Space s`, `onboarding`, Enter → výsledky v `[2]`; Enter → stránka v `[3]` v režime blokov; Enter na `PAGE` podstránke otvorí ju, `Esc` vráti rodiča s pôvodným kurzorom.

**Zaškrtnúť a doplniť.** V `[3]` `j` na to-do, `x`; `a` pridá paragraph pod neho, napísať, Enter uloží.

**Spolupráca s ostatnými TUI.** Akcia palety `Yank as Markdown link` kopíruje `[Title](url)` pre gtui komentáre a commity. Ďalšie väzby sú mimo MVP.

## 9. Dáta a autentifikácia

Zdroj je Notion REST API s internal integration tokenom. Poradie: `NOTION_TOKEN`, potom súbor tokenu v konfiguračnom adresári ntui s právami `0600` (iné práva = varovanie a odmietnutie). Token sa nezobrazuje ani nezaloguje. OAuth public integration je mimo MVP.

Integrácia vidí iba stránky, ktoré s ňou boli zdieľané. Toto je najčastejší zdroj zmätku, preto:

- Prázdny Workspace aj prázdne hľadanie vypíšu `Only pages shared with the integration are visible` a odkaz na postup.
- Odkaz na nezdieľanú stránku je `NOT SHARED`, nie chyba ani prázdna stránka.

Rate limit Notionu je nízky (rádovo niekoľko požiadaviek za sekundu na integráciu). ntui preto má jednu frontu požiadaviek, náhľad sa načíta až po 150 ms na riadku, vnorené bloky až pri rozbalení a 429 rešpektuje `Retry-After` so zobrazeným časom. Zápisy majú prednosť pred prefetchom. Recent a Pinned sú lokálne a fungujú aj offline ako zoznam s `STALE`.

Model data source vs. database sa riadi aktuálnou verziou Notion API, ktorú ntui pripne v hlavičke požiadaviek. Pred implementáciou treba overiť: názvy a správanie endpointov pre data sources, restore bloku po delete, komentáre k blokom a limity.

## 10. Stavy a spätná väzba

Platí tabuľka gtui §10. Doplnky:

| Stav | Zobrazenie a zotavenie |
| --- | --- |
| Nezdieľaný obsah | `NOT SHARED` s vysvetlením, akcia Open web. |
| Nepodporovaný blok/vlastnosť | `[unsupported: type]` / `Edit on web`, nikdy nevynechané. |
| Formátovaný text | `RICH`, inline edit nedostupný s dôvodom. |
| Konflikt | `Changed remotely`, draft zachovaný (§7). |
| Inbox nenastavený | `Space n i` otvorí Settings na poli Inbox target, potom pokračuje do formulára. |
| Veľká stránka | Bloky po 100 s `Load more blocks`; `G` nenačíta celú stránku. |

## 11. Integrácia s PDE a rodinou TUI

Rovnako ako gtui §11. ntui nie je viazané na repozitár, preto PDE preň nepridáva capability projektu. Odporúčané je globálne okno alebo popup multiplexera (`ntui` bez argumentov) a voliteľne `ntui --capture` na spustenie priamo do quick capture: po Create alebo Cancel sa ukončí. Ide o jediný nový CLI vstup v tomto návrhu, keďže quick capture je najčastejší úkon.

## 12. Etapy

| Etapa | Výsledok |
| --- | --- |
| M0 — čítanie | Places, search, data source riadky s filtrami a uloženými filtrami, render stránok a blokov, yank/web, pin/recent, stavy NOT SHARED a rate limit. |
| M1 — rýchle úpravy | Quick capture a `--capture`, properties, toggle to-do, add/edit/delete plain blokov, komentáre, Move to trash/Restore, Activity s undo. |
| M2 — písanie | Edit externally ako Markdown s bezstratovým prevodom, editácia RICH textu so zachovaním anotácií, presun blokov, šablóny. |

Úpravy schém, pohľadov, zdieľania a práv nie sú súčasťou etáp.

## 13. Akceptačné scenáre a stav overenia

| Scenár | Klávesy a očakávaný výsledok |
| --- | --- |
| Quick capture so skratkami v texte | `Space n i`, napísať `q / j k - x 1 ?`, Tab, Tab, Create: všetko je text, vznikne jedna stránka, fokus sa vráti tam, odkiaľ capture začal. |
| Zrušenie capture | Napísať názov, Esc → FORM, Esc → `[Keep editing] [Save draft] [Discard]` s Keep editing predvolene. |
| Hierarchia | Enter na data source → `[2]` riadky; `-` vráti Places s pôvodným kurzorom. V `[3]` Enter na `PAGE` → podstránka; Esc → rodič, rovnaký blok pod kurzorom. |
| RICH blok | `e` na bloku so zmienkou: nič sa neotvorí, status vysvetlí a ponúkne `o`. |
| Toggle | `x` na to-do → `[x]`, `x` znova → `[ ]`; Activity má obe operácie. |
| Konflikt | Otvoriť blok `e`, zmeniť ho na webe, Save: `Changed remotely`, draft zachovaný, nič neprepísané. |
| Filter a zmena | Filter `Status is not Done`, `p` → Done, Save: riadok ostane s `NO LONGER MATCHES`, `r` ho odstráni a kurzor ide na nasledujúci. |
| Nezdieľané | Search bez výsledkov ukáže hlášku o zdieľaní; odkaz na nezdieľanú stránku je `NOT SHARED`. |
| Trash | Paleta Move to trash: CONFIRM s cestou, fokus na Cancel; držaný Enter nič nezmaže. Restore z Activity vráti stránku. |
| Rate limit | Rýchle `j` cez 30 riadkov: požiadavky iba pre zastavený kurzor; pri 429 status s časom, dáta ostanú. |
| Resize | V režime blokov s rozpracovaným editom 120 × 32 → 80 × 24 → 40 × 10 → 39 × 9 a späť: draft, kurzor aj fokus zachované. |

Pri návrhu bol prečítaný gtui UX návrh a tui-helpers. Správanie Notion API (data sources, search, limity, restore, komentáre) vychádza z verejnej dokumentácie a je neoverené proti živému workspace. Key udalosti v tmux/Zellij/SSH, clipboard/OSC 52 a ochrana potvrdení ostávajú na overenie rovnako ako v gtui.
