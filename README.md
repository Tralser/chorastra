<p align="center">
  <img src="docs/assets/hero.svg" alt="Chorastra: Your AIs, one stellar chorus. A musical score where Claude, Codex, Gemini and local models are the voices." width="100%">
</p>

<p align="center">
  <a href="https://github.com/Tralser/chorastra/actions/workflows/tests.yml"><img src="https://github.com/Tralser/chorastra/actions/workflows/tests.yml/badge.svg?branch=main" alt="Tests"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-Apache--2.0-c9a45c" alt="License: Apache-2.0"></a>
  <img src="https://img.shields.io/badge/built%20with-Rust-5ad2c6" alt="Built with Rust">
  <img src="https://img.shields.io/badge/platform-Windows%20%7C%20Linux-8a93a6" alt="Windows and Linux">
  <img src="https://img.shields.io/badge/status-early-f0b046" alt="Status: early">
</p>

<p align="center">
  <a href="#our-goal">Our goal</a> ·
  <a href="#features">Features</a> ·
  <a href="#quick-start">Quick start</a> ·
  <a href="#everyday-commands">Commands</a> ·
  <a href="#what-a-call-really-costs">Token costs</a> ·
  <a href="#safe-by-default">Safety</a> ·
  <a href="#faq">FAQ</a> ·
  <a href="#project-status">Status</a>
</p>

**Chorastra is a desktop app and CLI that coordinates the AI plans and local models you already have.** It sends
each piece of work to Claude, Codex, Gemini or a model on your own machine. It keeps the project's memory across
all of them, and it estimates what a call will cost before you send it.

It runs on your computer, uses each provider's official client with your own sign-in, and needs no API keys. It
is written in Rust. On Windows its window is native too: it draws itself, with no page or web framework inside, and there is
nothing else to install.

## Our goal

**Get the most useful work out of the AI you already have, with the fewest tokens and no loss of quality.**

Today every AI lives in its own app, with its own memory, limits and habits. You end up as the go-between: copying
context from one to another, watching quotas and checking the results. Chorastra aims to take over that job and be the
one place where you plan, build and review with all of them.

What we want it to be:

- **One workspace for every AI.** Paid plans and local models work side by side on the same projects, with the same
  memory.
- **Yours to arrange.** Any capable model can lead, and any other can do the work. Changing one never means starting
  again.
- **Careful with tokens.** Ordinary code does everything that doesn't need a model. Paid calls are for the work that
  deserves them.
- **Worth trusting.** You can see what was sent, what it cost and what changed, and you have the last word before
  anything touches your files.
- **Easy for anyone.** Everything works from the app, without a terminal, with whichever AIs you have, even if they
  are all free and local.
- **Built with itself.** Chorastra is developed using Chorastra, so we run into its problems before you do.

Some of this works today and some is still ahead. [Project status](#project-status) shows which is which.

## Why Chorastra

| When you use several AIs by hand | With Chorastra |
|---|---|
| One plan runs out midweek while another renews with most of its quota unused. | Quotas appear on one screen, update by themselves and show whether each plan will last until it renews. |
| Each new chat starts from zero, and you explain the project again. | Projects keep a living brief, decisions and notes. Every model receives the parts that matter for the task. |
| A one-line question quietly costs thousands of tokens. | You see the measured overhead of each provider and the size of your context before sending. |
| An agent edits the files you are working on. | Agents work in an isolated copy. You review the diff and apply only the files or hunks you want. |
| The model that wrote the answer also judges it. | A different model can audit the result, or several can answer independently. |

## What makes Chorastra different

There are already good tools for orchestrating AI, and Chorastra doesn't try to replace them. It focuses on a few
things we haven't found together in one place:

| Focus | What it means |
|---|---|
| **The plans you already pay for** | Chorastra works through the official command-line clients of Claude, Codex and Antigravity, with your own sign-in. It needs no API keys and adds no per-token bill. |
| **Every quota in one view** | It reads what is left of your Claude, Codex and Antigravity plans at no token cost, keeps it current while the app or the console is open, and checks it before sending work. |
| **One memory across vendors** | A project's brief, decisions and notes travel with the work, whichever company's model is doing it. |
| **Cost before you send** | You see the overhead of each provider and the size of your context before a single token is spent. |
| **Coordination at zero tokens** | Routing, memory selection and diffs are plain code. Models are used only for the work itself. |
| **Rules first** | Respecting each provider's terms and limits is a design rule, not an afterthought. |
| **Small and local** | No server and no telemetry: a program of about 7 MB, its window of about 13 MB, and one folder with your data. |

## Features

Five ways to work, chosen per message:

| Mode | What happens | Good for |
|---|---|---|
| **Chat** | One model answers, with the project's memory attached. | Everyday questions |
| **Council** | Several models answer the same question without seeing each other. You can pick the best answer, compare, critique or synthesize them. | Decisions with no obvious answer |
| **Audit** | One model solves the task and another reviews the solution. | Work you can't afford to get wrong |
| **Plan** | An orchestrator model proposes the steps. You approve them, and Chorastra runs them. | Larger goals |
| **Agent** | Claude, Codex or Gemini edits a copy of your folder. You review, test, apply and commit. | Changing real code |

The orchestrator is a role, not a product. Choose who plans and who executes for each project, and set the order
of replacements if one runs out of quota.

And around them:

| Area | What you get |
|---|---|
| **Context you can see** | Before sending, a breakdown shows what is attached (instructions, memory, files, history) and how many tokens each part weighs. Remove any part with one click. |
| **Projects from zero** | Say what you are going to make, and Chorastra proposes the fewest files that run and can be tested, tells you why each one is there, and creates the ones you approve. |
| **A folder it understands** | Chorastra reads the folder of a project on your computer and shows what it is, its parts and how to run it. Each question then carries only the lines it needs, and the model can ask for more. It works without a local model, and better with one. |
| **The web when it matters** | A model looks something up when a good answer needs it, without being told, and links what it used. Questions that do not need it cost almost the same as before. Local models can too, on Windows. |
| **Skills** | Ways of working written once, in the open `SKILL.md` format that Claude, Codex and Gemini share. Name one with `@skill:` and only that one is sent. |
| **Programs they can use** | Give Claude, Codex, Gemini and your local models the tools of a program on your computer that speaks MCP, such as Roblox Studio, which takes one click. Agents can use them too. At first they only look, each message says whether it takes them, and every answer records what it used. Only the tools you choose are sent: for Roblox Studio, about 7,400 tokens in each step instead of 29,000. |
| **Quick mentions** | Type `@diff`, `@staged`, `@file` or `@map` in the composer to attach exactly that, resolved locally at zero tokens. |
| **Project memory** | A living brief, notes, decisions and knowledge files per project, shared by every model. Export or import a whole project as one bundle, including its saved templates. |
| **Today** | One page for all your projects: plans to approve, changes to review, duels to decide and answers that failed, with what is working now and which models answered in the last two weeks. |
| **Already answered** | Before you send a question you asked before, Chorastra offers the earlier answer. Reading it again costs nothing. |
| **Quotas and cost** | Remaining quota and reset times for every plan, the measured overhead of each provider, live cost estimates, and usage and quality panels for the last 7 and 30 days. |
| **Duels** | Two or three agents do the same task, each in its own copy. Your tests compare the results, Chorastra suggests the smallest change that passes, and you choose. |
| **It's a deal** | Before an agent starts, another model writes how the result will be checked, in plain words and with code that really runs. You keep the checks that are right. The work is then checked in its copy, and tried once more if something fails. After that, one click hands it to a better model. |
| **Agents that fit together** | When two agents change the same files, Chorastra joins their work in a copy, runs your tests on both together, and tells you before you apply anything. |
| **Checked answers** | Sums, table totals, quotes from your files, and the files and lines of a project are checked on your computer as each answer arrives, at zero tokens. You see what does not match and, for a sum, the right result. |
| **Bring your chats** | Open a conversation that Codex or Claude Code keeps on your computer and go on with any model. The original does not change. |
| **Quota pace** | See when a plan will run out at the current pace, or how much of it would expire unused, before it happens. |
| **Auto that spends well** | Between equally good models, Auto starts with the plan whose quota would expire unused and saves the one that would run out early. You see its choice before sending. |
| **Send later** | Leave a message ready for a set time, for when a plan renews, or for the last day of its week, to use what it would lose. It is sent once, while Chorastra is open. |
| **Safe agents** | Agents work in an isolated copy. Your project's tests run automatically when they finish, you see green or red before applying, and `undo` reverts the last applied change. |
| **Nothing gets lost** | A verified safety copy of your chats, attached files, memory and projects every day, restored with one click. Unsent drafts stay in their chat, also after closing the app. |
| **A browser at hand** | On Windows, links in an answer open in a panel beside the chat, with its own address bar and its own profile. It also opens the page you are building on your computer. |
| **App and CLI** | A native desktop app on Windows with a full English and Spanish interface, and a CLI with the same features, a guided setup and `--json` output for scripts. |

## How it works

```mermaid
flowchart LR
    you([You]) --> syn{{Chorastra}}
    mem[(Project memory)] <--> syn
    syn --> loc[Local models]
    syn --> cl[Claude]
    syn --> cx[Codex]
    syn --> ge[Gemini]
    loc & cl & cx & ge --> res[Answers, or changes<br>in an isolated copy]
    res -->|you review| proj([Your project])
```

Routing, memory selection, quota tracking and diffs are ordinary code. They spend no tokens. Models are called
only for the work itself.

## What a call really costs

Every official client adds its own instructions and tools to each request. This is that overhead, measured on real
calls as reported input tokens minus the estimated prompt:

| Provider | Fixed input tokens per call | Calls measured |
|---|---:|---:|
| Local models | ~0 | 30 |
| Claude | ~2,000 | 2 |
| Codex | ~2,600 | 4 |
| Gemini, through Antigravity | ~13,300 | 49 |

These are medians from one machine in December 2026. Some samples are small, and clients change. Run
`chorastra models` to see the figures for your own calls. [Token usage](docs/TOKEN_USAGE.md) explains
how they are measured and what Chorastra does to lower them.

Agents are where it adds up, because a client resends the conversation at every step. Chorastra finds the code that a task
needs on your computer, asks for the whole edit, usually in one or two calls, and applies it to the isolated copy itself. The
same six jobs in 38 files of real code, done twice by Codex alone and twice by Codex inside Chorastra, all came out right:
Chorastra read 81 % fewer tokens (36 % fewer counting repeated ones at a tenth), wrote 66 % fewer and took 55 % less time.
[Repeat it](docs/TOKEN_USAGE.md#the-same-jobs-with-codex-alone-and-with-chorastra) with your own account. In
smaller edits measured before, one call took Claude from about 26,700 input tokens to 2,400, and Gemini from about 65,600 to 14,600.

Questions about a project add up the same way. On five questions about this repository, Codex working by itself read
539,000 input tokens; through Chorastra, which sent the lines that mattered and the ones Codex asked for, it read 132,000.
Most of what a client reads by itself comes from its cache, which costs less, so the fair figure is smaller: counting cached
tokens at a tenth, it is 39% less. The answers were comparable, and arrived in 7 to 20 seconds instead of 18 to 33.

## Quick start

Chorastra is a native program and, on Windows, a native window. Build them from source with [Rust](https://rustup.rs) 1.88 or later and Git.

**Windows (PowerShell)**

```powershell
cargo install --locked --git https://github.com/Tralser/chorastra chorastra chorastra-native
chorastra setup
chorastra app --shortcut   # optional: adds a desktop shortcut
chorastra app
```

**Linux**

```bash
sudo apt install libsqlite3-dev   # the only library it needs, under this name on Debian and Ubuntu
cargo install --locked --git https://github.com/Tralser/chorastra chorastra
chorastra setup
chorastra app
```

On Linux the app is the same workspace drawn by your browser: `chorastra app` gives it a window of its own with Edge, Chrome,
Chromium or Brave, and `chorastra ui --open` uses the usual browser.

**Windows installer.** The
[Windows installer workflow](https://github.com/Tralser/chorastra/actions/workflows/windows-installer.yml) builds an
installer on every change, installs it, tests it, and keeps it as a downloadable artifact. It needs neither Rust nor
administrator rights. To build your own, run `python packaging/windows/build.py` and compile
`packaging/windows/chorastra.iss` with [Inno Setup](https://jrsoftware.org/isinfo.php).

**Your phone.** Ask from an [Android app](docs/PHONE.md) and get the answer on your phone, also with the app closed. See what waits for
you and what is left of each plan, and with your leave send agents, read their changes line by line and apply them. Your computer does
the work, over an encrypted connection with nobody in between. Build it with `python packaging/android/build.py`.

Your data and `config.json` are stored in `%LOCALAPPDATA%\Chorastra` on Windows or `~/.local/share/chorastra` on Linux,
where an absolute `XDG_DATA_HOME` takes precedence. Set `CHORASTRA_HOME` to choose a different folder. A program that
runs from inside a clone of this repository uses the clone's `.state/` folder instead. Paid providers are off by default.

Switch the interface and number formatting between English and Spanish in **Settings** or with
`chorastra settings language en|es`, and check your version with `chorastra --version`. See [Changes](CHANGES.md) for the
features included in each version.

### See it

<p align="center">
  <img src="docs/assets/app.png" alt="Chorastra desktop app in English showing the chat as a musical score, side-by-side Council answers from Claude, Gemini and Codex, and quotas as waning moons (example data)." width="100%">
</p>
<p align="center"><em>Council: three models answer the same question on their own, and you pick the best. The score above shows who has spoken in the chat.</em></p>

<p align="center">
  <img src="docs/assets/app-today.png" alt="The Today page: five projects drawn as constellations, three things waiting for the user with one button each, a message that goes out later, and a score with the models that answered on each of the last two weeks (example data)." width="100%">
</p>
<p align="center"><em>Today: every project in one sky, what waits for you, and who has answered in the last two weeks.</em></p>

<p align="center">
  <img src="docs/assets/app-web.png" alt="A chat where Claude links to the page it has just made, and the page open in the Web panel beside it (example data)." width="100%">
</p>
<p align="center"><em>Web: a link in an answer opens beside the chat, here a page served by your own computer.</em></p>

<p align="center">
  <img src="docs/assets/app-duel.png" alt="A duel between Claude, Gemini and a local Qwen model: one card per agent with tests, files, lines, tokens and time, and the suggested result highlighted, in the Daylight look (example data)." width="100%">
</p>
<p align="center"><em>Duel: three agents make the same change in separate copies, and your tests compare them.</em></p>

<p align="center">
  <img src="docs/assets/app-quotas.png" alt="A new chat with advice about which plan runs out early and which would expire unused, next to the Quotas panel with a pace mark on every bar (example data)." width="100%">
</p>
<p align="center"><em>Quota pace: which plan runs out early, and which one would expire unused.</em></p>

<p align="center">
  <img src="docs/assets/phone.png" alt="Four pages of the Android app: Ask, with the quotas as moons on a musical staff; a chat; Today, with what waits for the user; and Quotas (example data)." width="100%">
</p>
<p align="center"><em>The Android app: ask, go on with a chat, and see what waits for you.</em></p>

<p align="center">
  <img src="docs/assets/cli-console.png" alt="The interactive Chorastra console: the orbit banner with local and paid models, a question answered by a local Qwen model, and the input box with the current mode (example data)." width="82%">
</p>
<p align="center"><em><code>chorastra</code>: the interactive console, here with an answer from a local model.</em></p>

<p align="center">
  <img src="docs/assets/cli-check.png" alt="Output of chorastra check showing paid plan quotas, a local model, and system health at zero tokens (example data)." width="82%">
</p>
<p align="center"><em><code>chorastra check</code>: plans, local models and system health at zero tokens.</em></p>

<p align="center"><em>All screenshots use example data.</em></p>

### Path A — Free and local in 3 minutes (Ollama)

Install [Ollama](https://ollama.com) (or start [LM Studio](https://lmstudio.ai) or
[`llama.cpp`](https://github.com/ggml-org/llama.cpp) locally), pull a model, discover it, and ask your first
question:

```powershell
ollama pull qwen3.5:9b
chorastra local-models discover
chorastra local-models add qwen3.5:9b --name ollama
chorastra ask "Explain Git worktrees in two sentences" -p ollama
```

With an OpenAI-compatible local server such as LM Studio or `llama.cpp`, pass `--style openai --url http://127.0.0.1:1234`.
You can also add detected local models under **Settings → Chorastra → Models**, or edit `local_models` in the state directory's `config.json`
(see `config.example.json`; omitted keys fall back to safe defaults with paid use turned off).

### Path B — Add your paid plans (Claude / Codex / Gemini)

1. Install and sign in with the official client for any plan you already have:
   [Claude Code](https://code.claude.com/docs/en/overview) (`claude`),
   [Codex CLI](https://developers.openai.com/codex) (`codex`), or
   [Antigravity CLI](https://antigravity.google/docs) (`agy`).
2. Run `chorastra setup` or `chorastra check` (0 tokens) to verify what Chorastra sees.
   You can preview token overhead before sending with `chorastra ask "Explain Git worktrees" -p codex --estimate`.
3. Enable explicit paid use in **Settings → Chorastra → Models** or set `"allow_commercial": true` in the state directory's `config.json`.

Illustrative examples once paid use is enabled (run `agent` inside your own project folder, not inside Chorastra's repo):

```powershell
chorastra ask "Review this design" -p codex -p claude                # a council of two
chorastra agent /path/to/your-project "Add a parser test" -p agy --mode edit
```

<details>
<summary><strong>Troubleshooting</strong></summary>

- **`chorastra` is not found:** open a new terminal, or add `~/.cargo/bin` to your PATH.
- **The window does not open:** it needs OpenGL, and `chorastra app` uses Edge or Chrome without it. Run
  `chorastra ui --open` to open Chorastra in your default browser.
- **Ollama is not detected:** start it first (`ollama serve`) and rerun `chorastra local-models discover`.
- **A paid provider shows as signed out or without a plan:** sign in with its official client. Chorastra skips it
  meanwhile and uses it again by itself, with your project settings unchanged.
- **A paid provider shows as limited:** its quota is used up until the reset time shown. Pick another model, or set
  a replacement order in your orchestrator chain; Chorastra never retries around a limit.

</details>

## Everyday commands

`chorastra --help` shows the essentials, and `chorastra --help all` lists all primary commands.
Existing Spanish command aliases such as `agente`, `ajustes`, and `consumo` still work.

| Command | What it does |
|---|---|
| `chorastra setup` | Guided first-run check of clients, local models and language (0 tokens) |
| `chorastra check` | Providers, quotas, limits and health at a glance (0 tokens) |
| `chorastra app` | Open the desktop app |
| `chorastra console` | Open the interactive terminal console (also opens when running `chorastra` in a terminal). `/` lists the commands, `Shift+Tab` changes mode, `@` mentions files, and `Esc` stops an answer |
| `chorastra ask "…" -p auto` | Ask the best available model; repeat `-p` for a council |
| `chorastra ask "…" -p codex --estimate` | Preview what a call would cost, without sending it |
| `chorastra understand <folder> --project <name>` | Read a folder on your computer, so that questions of the project carry the code they need |
| `chorastra skills` | See the skills that a message can name, and save yours |
| `chorastra connections` | See, add and limit the programs that the models of a project can use |
| `chorastra agent <folder> "…" -p codex --mode edit` | Run an agent in an isolated copy of a folder |
| `chorastra duel <folder> "…" -p claude -p agy` | Give several agents the same task and compare the results |
| `chorastra agent <folder> "…" -p codex --checks-by claude` | Agree first on how the result will be checked, then `approve-plan <task>` starts the work |
| `chorastra changes <task>` / `apply <task>` | Review an agent's diff, then apply it |
| `chorastra undo` | Revert the last change an agent applied |
| `chorastra list` / `show <task>` | Recent tasks, and one task in detail |
| `chorastra today` | What waits for you in every project (0 tokens) |
| `chorastra backup` / `backup now` / `backup restore <copy>` | List, make or restore safety copies of your chats and projects |
| `chorastra usage` | Real token usage by model and mode (0 tokens) |
| `chorastra settings language en\|es` | Switch the interface language |

### Providers

| Provider | Official client | Cost | Agent mode | Quota reading |
|---|---|---|:---:|---|
| Claude | Claude Code (`claude`) | Your plan | Yes | Automatic |
| Codex | Codex CLI (`codex`) | Your plan | Yes | Automatic |
| Gemini | Antigravity CLI (`agy`) | Your plan | Yes | Automatic |
| Agy Claude | Antigravity CLI (`agy -p agy-claude`) | Your plan | No | Automatic (Antigravity's separate Claude/GPT quota) |
| Local models | [Ollama](https://ollama.com), [LM Studio](https://lmstudio.ai), [`llama.cpp`](https://github.com/ggml-org/llama.cpp) | Free | Yes (structured edits, no shell) | Not needed |

## Safe by default

- **Paid use is opt-in.** Paid providers start disabled. Letting Chorastra choose them automatically is a second,
  separate setting.
- **No surprise API bills.** API keys in your environment are removed before a client starts, so work stays on the
  plan you signed in to.
- **Your files stay yours.** Agents work in a copy, and nothing reaches your folder until you apply it. Applied
  changes can be undone.
- **Other programs, only if you say so.** A model reaches a program such as Roblox Studio only when you add it to the
  project and the message takes it, and it only looks until you let it change things. Those changes are made there at
  once, without a copy to review, so keep one of what matters.
- **Spending has brakes.** Chorastra keeps a 5% quota reserve and allows up to 15 paid calls in 10 minutes. You can
  change both.
- **Private by design.** There is no Chorastra server and no telemetry. The native window opens no port until you
  connect [your phone](docs/PHONE.md), the page listens only on your own machine, and history stays in a local SQLite file. A prompt goes only to the provider you send it to.
- **Work data stays local.** Anything you mark as `work` is never sent to a personal paid plan.
- **A refusal is final.** If a provider declines a request on policy or safety grounds, Chorastra stops there and
  tells you. It never sends the same request to another provider to get around it.
- **Locked to your machine.** The app checks where every request comes from, signs in with one-time codes and
  refuses to read credential files.

### Respecting every provider's rules

Chorastra helps you get more from the plans you pay for, **within each provider's terms and limits**. It uses official
clients only. It never handles your credentials, rotates accounts or works around a quota: when a provider says
stop, Chorastra stops. Read the full [provider policy](docs/PROVIDER_POLICY.md).

Chorastra is an independent project. It is not affiliated with or endorsed by Anthropic, OpenAI or Google.

## FAQ

<details>
<summary><strong>Do I need API keys?</strong></summary>

No. Chorastra uses the official clients you are already signed in to. API keys in your environment are removed before
a client starts, so nothing is billed per token behind your back.
</details>

<details>
<summary><strong>Can I use it with free models only?</strong></summary>

Yes. With Ollama, LM Studio or `llama.cpp` running locally, everything works without any paid plan, and paid use
stays off until you turn it on.
</details>

<details>
<summary><strong>Does my code or my chat go anywhere else?</strong></summary>

Only to the provider you send it to. There is no Chorastra server and no telemetry; history lives in a SQLite file in
your own local state directory.
</details>

<details>
<summary><strong>Is this allowed by the providers?</strong></summary>

Chorastra drives each official client the way you would from a terminal, never touches your credentials and never
works around a limit. Terms differ by plan and can change, so check them for yours: the
[provider policy](docs/PROVIDER_POLICY.md) explains what Chorastra does and links to each provider's terms.
</details>

<details>
<summary><strong>Which systems does it run on?</strong></summary>

Windows 11 is the main platform, and the only one with the native window for now. The tests also run on Linux in CI, where
the app opens in your browser with `chorastra ui --open`. macOS has not been tested yet.
</details>

## About this project

Chorastra is an independent side project, built with the help of the same AIs it coordinates. Claude, Codex and Gemini
write, review and test much of its code. Since the app became usable, that work runs through Chorastra itself: it plans
its own changes, makes them in an isolated copy and tests them before they are applied. Every improvement to Chorastra
is also a test of Chorastra.

It is still very early. Parts of it change from week to week, and some of what this page describes is still evolving.
We know there are other options, and more will appear. Chorastra isn't here to compete with them. It's here to add
something that may not exist yet, and it's built for the simple joy of creating something we care about. It's made
with love and care, and we will see it through.

## Compact a long chat

Choose **Compact** in the chat header. Review the estimated history tokens per question before and after,
then generate a draft. A ready local model uses zero commercial quota. A paid option displays its estimated
input and output tokens before you confirm. Chorastra generates a summary only when you request it.

Review the draft and choose **Use this summary** to attach it to later questions and keep newer turns in
context. The full conversation stays visible. Open **Compact** again and select **Use original history**
to return to the usual history settings. Savings are estimates for the history portion of the prompt and
exclude provider overhead.

## Remember model choices

The composer remembers your choices per project and mode. Chat and Agent remember one provider and its
selected model when a model picker is available, and a duel remembers its two or three agents. Council remembers the providers that answer in parallel,
Audit remembers the solver and reviewer with their selected models, and Plan remembers the ordered
orchestration chain. Council and Plan use each provider's configured model for that mode.

Use **Forget** beside a remembered choice to clear it. If a remembered model is offline, low on quota, or
blocked by the current settings, the composer explains why and offers an eligible choice when one is available.
**Use once** prepares the alternative for the next request and preserves the saved choice.

## Reuse prompts with project templates

Choose **Templates** in the composer, or search by template name in **Ctrl+K**. Fill each field and insert the
result into the draft. To save a sent prompt, open its **⋯** menu and choose **Save as template**. Add, rename,
edit, or remove templates in **Settings** for the current project.

Mark reusable fields with `{{field}}`. For a file mention, use `@file:{{file}}` and enter a relative file path.
The same field can appear more than once. Templates travel in project ZIP bundles. Import keeps a template
already saved under the same name.

```sh
chorastra template add "Explain this error" "Explain {{error}} and suggest a fix." --project demo
chorastra template list --project demo
chorastra ask --project demo --template "Explain this error" --var "error=File not found" -p fake-a
chorastra template remove "Explain this error" --project demo
```

Use `-p fake-a` to try the flow without a real provider. Repeat `--var FIELD=VALUE` for each field.

## Project status

| Area | Status |
|---|---|
| Chat, council, audit, plan and agent modes | Working, early testing |
| Project memory, quotas, usage metrics, diff review and project export/import | Working, early testing |
| Automatic tests after an agent, undo of applied changes, commit from the app | Working, early testing |
| Checks agreed before an agent starts (Python and JavaScript projects) | Working, early testing |
| Checked answers, and chats brought from Codex and Claude Code | Working, early testing |
| Context breakdown before sending and `@` mentions | Working, early testing |
| Live quota for Claude, Codex and Antigravity | Working, early testing |
| Duels between agents, quota pace and messages sent later | Working, early testing |
| Native window on Windows | Working, early testing; it needs nothing else, and the built-in browser uses the WebView2 that Windows 11 includes |
| English and Spanish interface | Complete |
| Guided first run and local models (Ollama, LM Studio, llama.cpp) | Working, early testing |
| Windows installer | Builds and passes its tests on every change; not signed or published as a release yet |
| Linux | Tests pass in CI; app in the browser via `chorastra ui` and app window/launcher via `chorastra app` (Edge/Chrome/Chromium/Brave) |
| macOS | Browser discovery and `.command` launcher supported; not manually tested on macOS hardware yet |

## Documentation

| Guide | What it covers |
|---|---|
| [Native window](native/README.md) | What the window does and how to build it |
| [App guide](docs/APP_GUIDE.md) | Using the app, panel by panel |
| [Interface](docs/INTERFACE.md) | How the app maps to the CLI |
| [Your phone](docs/PHONE.md) | The Android app: how to connect it, what it can do and how it is protected |
| [Token usage](docs/TOKEN_USAGE.md) | What each mode costs and how it was measured |
| [Provider policy](docs/PROVIDER_POLICY.md) | How Chorastra respects each provider's rules |

## Contributions

Chorastra is open source so that anyone can download it, use it and read how it works. It is developed by its author
alone, so pull requests and other code contributions are not accepted. If something doesn't work or you have an
idea, you're welcome to [open an issue](https://github.com/Tralser/chorastra/issues).

## License

Copyright 2026 Tralser. Chorastra is licensed under the [Apache License 2.0](LICENSE).

Claude, Codex, Gemini, Ollama and the other names mentioned here are trademarks of their owners. The license does
not grant permission to use the Chorastra name or logo to suggest endorsement.
