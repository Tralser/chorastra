# Interface

On Windows `chorastra app` opens the [native window](../native/README.md), which has the same areas and draws them itself.
Elsewhere, and with `chorastra ui`, it is the web interface that this page describes (`rust/assets/ui_v2.html` and its scripts),
where you can run chats, councils, plans, agents, and project settings without a terminal. The previous
Console (`Consola`) view remains available at `/clasica` via the chat `⋯` menu under Open classic view (`Abrir la vista clásica`).

## Layout

The interface is organized into nine areas:

| Area | What it does | Data |
|---|---|---|
| Sidebar | Projects (each with its own constellation) and their chats; New chat (`Alt+N`); search (`Ctrl+Shift+F`), which opens the exact message; Today, with the number of things that wait; New project…; messages waiting to be sent; waning moons with what is left of each plan, opening the Quotas panel; Settings (`Ctrl+,`); the sky picker; `Ctrl+K` command palette | `/api/sessions`, `/api/state`, `/api/search` |
| Header | Chat title (the first message until you rename it) and status (for example, `plan at step 2 of 4`); `⋯` menu (rename, pin, export, classic view); Project; Panel (`Ctrl+B`) | `/api/chat`, `/api/export` |
| Score | One line per model, one column per turn; filled note = finished, open note = working, cross = failed; Listen plays the chat; collapsible | `/api/session`, `/api/settings` |
| Log | Timestamp on the left; live markdown responses; council cards with verdict per response and direct Compare/Critique/Synthesize buttons; plan step track; agent runs with `+N −M`; duel cards comparing several agents; messages waiting to be sent; detected memory proposals (`MEMORIA(...)` tags parsed from replies); what was checked in each answer; turn actions | `/api/ask/stream`, `/api/run`, `/api/fork`, `/api/verdict`, `/api/cancel`, `/api/memory`, `/api/duel`, `/api/later` |
| Composer | Mode selector, model selector, effort, data class, and history (project memory is always included); live cost estimate badge; folder picker; attach, paste, or drop files; `Enter` sends, and the clock sends later; one draft per chat; a notice when the question already has an answer | `/api/ask`, `/api/similar`, `/api/context`, `/api/run`, `/api/dirs`, `/api/image`, `/api/attach`, `/api/later` |
| Panel | Plan track and stop, Changes diff and apply/discard, Threads (per-model summary), Context (per-layer token breakdown), and Quotas with Check now plus Usage & quality (7d/30d) | `/api/changes`, `/api/context`, `/api/metrics`, `/api/run` |
| Today | Every project as a constellation, what waits for you with one action per row, what is working, what goes out later, and a score of the last two weeks | `/api/today` |
| Project home | Chats, linked folder with integrated `init` diagnosis, editable instructions, knowledge files (add or drop), Backup & transfer (`.zip` bundle preview/export/import), and assigned team | `/api/project`, `/api/project-init`, `/api/project-bundle/*` |
| Settings | Orchestrator fallback order, executors, permissions, spending threshold, alerts, setup/models, safety copies, health, and proposed memory across all projects | `/api/settings`, `/api/backup`, `/api/provider-setup`, `/api/health`, `/api/memory` |

At rest, the interface runs zero animations and a single poll only when the window is visible. Motion (a soft
halo around the open note) appears only while something is working. Processes launched by the app do not open empty
console windows.

## The score

In 1619 Johannes Kepler wrote a melody for each planet and imagined them singing together. Chorastra draws every chat
that way:

- Each model is a voice with its own line and its own color. In the chat, a color always tells you who is speaking.
- Each turn is a column. Several notes on one stem answered the same question (a council or a duel), and a beam joins
  the steps of a plan.
- Click a note to go to its turn. Click a voice to open **Threads** with what that model did in the chat, its quota, and
  the buttons **Set as orchestrator** and **Answer next**.
- **Listen** plays the chat as music. A soft choir holds a chord that changes every four turns, and each answer is a note
  of that chord, higher or lower for each model, which rings longer when the answer is long. Several answers to one
  question open as a harp, and the end always comes home. Every chat has its own key, chords and way of moving, so it
  always sounds like itself. The sound is made in the window, and nothing is downloaded. **Settings → Chorastra** can take
  the music away.
- The **orchestrator** button under the score changes who orchestrates in one click.
- Every project has its own constellation, drawn from its name. The same name always gives the same stars.

**Settings**, under **Your sky**, offers three looks: **Cyanotype** (blue, like the first printed star charts),
**Daylight** (ink on a pale plate), and **Brass** (gold at night). The same place can make each answer play the note of
its model when it finishes. The sky button in the sidebar switches the look from anywhere.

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
- **Council in cards:** Multiple responses appear side by side with a verdict per response; **Best answer** marks the chosen response, and direct **Compare**, **Critique**, and **Synthesize** buttons run follow-up actions.
- **Plans and changes:** Plans render as a step track with **Approve and run**. Agent runs show `+N −M` line counts and **Review changes**, opening a red/green diff with **Discard** / **Apply selection** in the Changes panel.
- **Proposed memory:** Models may emit a structured `MEMORIA(...)` marker proposing a decision, rule, or next step. Chorastra extracts it deterministically and shows **Remember · Discard** below the response; nothing is saved unless you click **Remember**.

## Projects

Clicking a project in the sidebar opens its latest chat, or its home view when it has no chats.
The **Project** button in the header opens the home view from a chat. Hovering over a project reveals its `⋯` menu: new chat, home, change who orchestrates, settings,
archived, and trash.

Project home shows chats, the linked folder (with integrated `init` diagnosis), editable instructions, knowledge files (add or drop), Backup & transfer (`.zip` bundle export/import), the assigned team, and the **Where we are** card, which you can edit, inspect by version, and update with the local model.

## Settings

**Settings** (`Ctrl+,`) lets you configure **Who orchestrates** (one card, one click), **If it runs out of quota** (fallback order with move up, remove, and add), **Who runs the steps**, permissions, spending threshold, models/setup, templates, language, alerts, and **Safety copies**. Changes save automatically.

## Window sizes

Under 1100 px, opening the panel hides the sidebar so the chat keeps its width. Under 760 px, the sidebar becomes a drawer opened from the header and the panel covers the chat.

The **Quotas** panel displays a moon and a pace bar for each plan, a **Check now** button, guided actions when a plan is limited, a 7- and 30-day **Usage & quality** overview, and the age of each reading. Readings refresh by themselves while the app is open.

## Security

The `Ctrl+K` command palette routes actions through a single validated catalog (`rust/assets/commands.json`) executed via `POST /api/run`. The main interface also calls dedicated endpoints (`/api/ask`, `/api/agent`, `/api/apply`, `/api/discard`, `/api/pruebas`, `/api/project-init`, `/api/provider-setup`, `/api/settings`, and `/api/project-bundle/import`). Commands never go through a shell: options are passed as `--flag=value` and positional arguments come after `--`, so text starting with `-` is never parsed as an option.

Tasks, attempts, projects, and sessions are validated with closed regular expressions, folders must exist, and providers come from the registry. `/api/dirs` lists only subfolders, excludes those starting with `.`, and rejects protected or credential directories. Commands that write outside normal chat state — such as `handoff --write`, `delegate`, `apply`, `discard`, `commit-task`, and `init` folder setup — require explicit confirmation with a preview before running (`map --write` and `chat --export` stay excluded from `/api/run`, while chat export uses a sanitized browser download).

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
| `ask` | yes | Chat; Query or council (advanced) with all options and estimated cost (`--estimate`) |
| `models --refresh` | yes | **Check now** button in the Quotas panel and palette |
| `quota set` / `account set` | palette | The Claude card shows the age of each window and opens **Update quota** with Claude preselected |
| `follow` | yes | Direct **Compare**, **Critique**, and **Synthesize** buttons on council cards (and in the palette) |
| `verdict` | yes | Turn buttons; also in the palette with note and `--by` |
| `show`, `list`, `sessions` | yes | Task and tree view; also in the palette |
| `cancel` | yes | Stop button / `Esc` |
| `dismiss` | palette | Dismiss a resolved failure from pending recovery |
| `context` | palette | Context preview |
| `bring` | yes | **Bring a chat**, in the menu of a project; also in the palette |
| `connections` | yes | **Connections**, in the page of a project, and its button under the message (native window) |
| `search` | yes | Chat search (`Ctrl+Shift+F`) |
| `orchestrator` | yes | Settings (`Ctrl+,`) and palette |
| `plan` | palette | Create a plan (cost of the first orchestrator in the chain); viewed with View a task |
| `plan run --yes` | palette | Execute an approved plan: dry-run preview with steps, then confirm |
| `approve-plan` | yes | Agent turn button; also in the palette |
| `try-again` | yes | **Try with a better model**, under the checks that failed (native window) |
| `agent` | yes | Chat form; in the palette with folder selector (`/api/dirs`) and permission mode |
| `duel` | yes | Agent mode, **with** menu, **Duel**; also in the palette |
| `changes`, `apply`, `discard`, `commit-task` | yes | Red/green review; in the palette with confirmation |
| `delegate` | palette | Delegate a function with estimated cost and explicit test-command confirmation |
| `reassign` | palette | Reassign an attempt to another provider with estimated cost |
| `permissions` | yes | Settings; per-tool rules in the palette |
| `approvals` | palette | Approvals log |
| `init` | yes | Project home folder diagnosis; also in the palette (creating asks to confirm) |
| `project`, `brief` | yes | Project home shows instructions, knowledge files, sanitized `.zip` bundle export/import (`--export-bundle` / `--import-bundle`), and the living brief |
| `setup`, `settings`, `local-models` | yes | Guided setup wizard, Settings (`Ctrl+,`), and **Settings → Models** (excluded from the `Ctrl+K` palette) |
| Composer context | yes | The **Context** tab computes per-layer size in dry run; if turns must be folded, it estimates the summary extractively |
| `chat` | yes | Tree and chat buttons; also in the palette |
| `map` | palette | Repository map (without `--write`) |
| `memory brief` / `pending` / `accept` / `reject` | yes | Palette and health panel |
| `note add` / `close` / `list` / `show` | palette | Add / Close / View notes |
| `today` | yes | Today page (`Alt+T`); also in the palette |
| `backup` | yes | **Settings → Safety copies**; the palette lists copies and makes one now |
| `report`, `usage`, `check`, `handoff`, `reconcile` | palette | Reports group (`check` is also in health; 7d/30d usage & quality is also in Quotas) |
| `ui`, `app` | n/a | They are the window itself |
| `statusline` | no (justified) | Runs inside Claude Code's status bar, not inside this window |
