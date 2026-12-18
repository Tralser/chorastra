# Interface

`synodia app` (or `synodia ui`) opens the "Planetarium" web interface (`synodia/ui_v2.html` and `ui_v2.js`),
where you can run chats, councils, plans, agents, and project settings without a terminal. The previous
Console (`Consola`) view remains available at `/clasica` via the chat `⋯` menu under Open classic view (`Abrir la vista clásica`).

## Layout

The interface is organized into eight areas:

| Area | What it does | Data |
|---|---|---|
| Sidebar | Projects (color orbit) and their chats; New chat (`Chat nuevo`) (`Alt+N`); search (`Ctrl+Shift+F`); New project… (`Proyecto nuevo…`); quota dials opening the Quotas (`Cuotas`) panel; Settings (`Ajustes`) (`Ctrl+,`); `Ctrl+K` command palette | `/api/sessions`, `/api/state`, `/api/search` |
| Header | Chat title and status (for example, `plan at step 2 of 4`); `⋯` menu (rename, pin, export, classic view); Project (`Proyecto`); Panel (`Panel`) (`Ctrl+B`) | `/api/chat`, `/api/export` |
| Planetarium | Central core; inner orbit = orchestrates, middle = execute, outer = local; brass = finished, dashed cyan = working; collapsible | `/api/session`, `/api/settings` |
| Log | Timestamp on the left; live markdown responses; council with verdict per response; plan as a step track; agent runs with `+N −M`; proposed memory (`MEMORIA(...)`); turn actions | `/api/ask/stream`, `/api/run`, `/api/fork`, `/api/verdict`, `/api/cancel`, `/api/memory` |
| Composer | Mode selector, model selector, effort, data, and history (project memory is always included); folder picker; attach, paste, or drop files; `Enter` sends | `/api/ask`, `/api/run plan`, `/api/run agent`, `/api/dirs`, `/api/image`, `/api/attach` |
| Panel | Plan (`Plan`) track and stop, Changes (`Cambios`) diff and apply/discard, and Quotas dials with Read now (`Leer ahora`) | `/api/changes`, `/api/run apply/discard/models` |
| Project home | Chats, editable instructions, knowledge files (add or drop), and who works | `/api/project` |
| Settings | Orchestrator in handoff order, executors, permissions, spending threshold, alerts, health, and proposed memory across all projects | `/api/settings`, `/api/health`, `/api/memory` |

At rest, the interface runs zero animations and a single poll only when the window is visible. Motion (a flowing
cyan thread and halo) appears only while something is working. Processes launched by the app do not open empty
console windows.

## Chats and council

One click on a project or chat in the sidebar opens it. Hovering over a chat reveals its `⋯` menu with
rename, pin, export, fork, archive, and delete (moves to trash, restorable from project home; spending is
never deleted). Outside a chat, the header button shows Back to chat (`Volver al chat`).

In the composer, choose between Chat (`Chat`), Plan, and Agent (`Agente`) modes:

- **Models:** The with Auto (`con Auto`) selector lets you pick one model, several models at once (a council),
  or a chain in Plan mode. In the with (`con`) menu, you can filter between all, paid only, or local only
  (including with Auto). Under more options… (`más opciones…`), you can pick a specific model, add
  additional questions (`--and`), set a fallback, and choose very high or maximum effort.
- **Agent folder:** The in … (`en …`) selector picks the working folder. In Agent mode, which one should I use? (`¿cuál uso?`)
  explains when each mode is best.
- **Responses and turns:** Each turn has a single `⋯` menu (it helped, it didn't help, Edit (`Editar`),
  Retry (`Reintentar`), Fork (`Bifurcar`)) and Stop (`Detener`) (`Esc`).
- **Council in cards:** Multiple responses appear side by side with a verdict per response; I'll keep this one (`Me quedo con esta`)
  marks the chosen response.
- **Plans and changes:** Plans render as a step track with Approve and run (`Aprobar y ejecutar`). Agent runs
  show `+N −M` line counts and Review changes (`Revisar cambios`), opening a red/green diff with
  Discard / Apply to folder (`Descartar / Aplicar a la carpeta`) in the Changes panel.
- **Proposed memory:** Below each response, any `MEMORIA(...)` proposal appears with Remember · Discard (`Recordar · Descartar`)
  and is saved in the chat's project.

## Projects

Clicking a project in the sidebar opens its planetarium; if you are already in it, it opens the project home
view. Hovering over a project reveals its `⋯` menu: new chat, home, change who orchestrates, settings,
archived, and trash.

Clicking the planetarium core opens the chat summary in Threads (`Hilos`). Clicking any planet opens Threads
with what that model did in the chat, its quota, and the buttons Make it orchestrate (`Que orqueste`) and
Make it answer next (`Que responda el próximo`). The Orchestrates ▾ (`Orquesta ▾`) button below the
planetarium (and on project home) changes who orchestrates in one click.

Project home shows chats, editable instructions, knowledge files (add or drop), who works, and the live
Where we are (`Dónde estamos`) card, which you can edit, inspect by version, and update with the local model.

## Settings

Settings (`Ctrl+,`) lets you configure Who orchestrates (`Quién orquesta`) (one card, one click),
If it runs out of quota (`Si se queda sin cuota`) (handoff order with move up, remove, and add),
Who runs the steps (`Quién hace los pasos`), permissions, spending threshold, and alerts. Each change is
saved as soon as you touch it.

The Quotas panel displays quota dials, a refresh (`refrescar`) / Read now button, and the age of each
Claude window, which opens Correct quota (`Corregir cuota`) with Claude preselected.

## Security

Every action in the app goes through a single catalog (`synodia/ui_cmds.py`) that validates options before
building `argv` and runs the same CLI via `POST /api/run`. Commands never go through a shell: options are
passed as `--flag=value` and positional arguments after `--`, so text starting with `-` is not treated as an
option.

Tasks, attempts, projects, and sessions are validated with closed regular expressions, folders must exist, and
providers come from the registry. `/api/dirs` lists only subfolders and excludes those starting with `.`.
`map --write` and `chat --export` are excluded because they write to arbitrary paths (export is a browser
download).

Commercial or irreversible actions first return a dry-run preview with the estimated cost (amber = spends
quota, red = irreversible). Only the second click confirms (`--yes` / `--confirm-spend`). The
`test_cubre_todos_los_subcomandos` test fails if a new subcommand is added without a catalog entry or a
justified exclusion.

## Commands available in the app

The `Ctrl+K` palette (also opened from the actions (`acciones`) button in the footer) provides a per-action
form, folder selector, and confirmation box for CLI subcommands.

Legend: **yes** = directly in the interface · **palette** = in the `Ctrl+K` palette · **no (justified)** = excluded with reason.

| Command | In the app | Where in the app |
|---|---|---|
| `ask` | yes | Chat; Query or council (advanced) (`Consulta o consilio (avanzado)`) with all options and estimated cost (`--estimate`) |
| `models --refresh` | yes | Refresh button in the Quotas panel and Quotas of all models (`Cuotas de todos los modelos`) |
| `quota set` / `account set` | palette | The Claude card shows the age of each window and opens Correct quota with Claude preselected |
| `follow` | palette | Follow a task (`Seguir una tarea`): compare uses 0 tokens; critique and synthesize ask to confirm with cost |
| `verdict` | yes | Turn buttons; also in the palette with note and `--by` |
| `show`, `list`, `sessions` | yes | Task and tree view; also in the palette |
| `cancel` | yes | Stop button / `Esc` |
| `dismiss` | palette | Dismiss an already resolved failure (`Descartar un fallo ya resuelto`) |
| `context` | palette | Context preview (`Vista previa del contexto`) |
| `search` | yes | Chat search (`Ctrl+Shift+F`) |
| `orchestrator` | yes | Settings (`Ctrl+,`) and Orchestrator and executors (`Orquestador y ejecutores`) |
| `plan` | palette | Create a plan (`Crear un plan`) (cost of the first orchestrator in the chain); viewed with View a task (`Ver una tarea`) |
| `plan run --yes` | palette | Execute an approved plan (`Ejecutar un plan aprobado`): dry-run preview with steps, then confirm |
| `approve-plan` | yes | Agent turn button; also in the palette |
| `agent` | yes | Chat form; in the palette with folder selector (`/api/dirs`) and permission mode |
| `changes`, `apply`, `discard`, `commit-task` | yes | Red/green review; in the palette with confirmation |
| `delegate` | palette | Delegate a function (`Delegar una función`) with estimated cost |
| `reassign` | palette | Hand off an attempt to another provider (`Relevar un intento a otro proveedor`) with estimated cost |
| `permissions` | yes | Settings; per-tool rules in the palette |
| `approvals` | palette | Approvals log (`Registro de aprobaciones`) |
| `init` | palette | New or existing project (`Proyecto nuevo o desordenado`): 0-token diagnosis; creating asks to confirm |
| `project`, `brief` | yes | Project home shows instructions, knowledge files, and the living brief; you can edit, inspect versions, and update locally |
| Composer context | yes | The Context (`Contexto`) tab computes per-layer size in dry run; if turns must be folded, it estimates the summary extractively |
| `chat` | yes | Tree and chat buttons; also in the palette |
| `map` | palette | Repository map (`Mapa del repositorio`) (without `--write`: does not write outside) |
| `gh` | palette | GitHub (gh) (`GitHub (gh)`): irreversible actions ask to confirm |
| `memory brief` / `pending` / `accept` / `reject` | yes | Palette and health panel |
| `note add` / `close` / `list` / `show` | palette | Add / Close / View notes (`Añadir / Cerrar / Ver notas`) |
| `report`, `usage`, `check`, `handoff`, `tools`, `reconcile` | palette | Reports (`Informes`) group (`check` is also in health) |
| `ui`, `app` | n/a | They are the window itself |
| `local` | no (justified) | Server that stays alive until `Ctrl+C`; queries already start local launchers on demand |
