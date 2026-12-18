<p align="center">
  <img src="docs/assets/hero.svg" alt="Synodia: the AIs you already have, working as one team. An orrery with Claude, Codex, Gemini and local models orbiting Synodia." width="100%">
</p>

<p align="center">
  <a href="#our-goal">Our goal</a> ·
  <a href="#quick-start">Quick start</a> ·
  <a href="#what-you-can-do">What you can do</a> ·
  <a href="#what-a-call-really-costs">Token costs</a> ·
  <a href="#safe-by-default">Safety</a> ·
  <a href="#project-status">Status</a> ·
  <a href="#documentation">Docs</a>
</p>

**Synodia is a desktop app and CLI that coordinates the AI plans and local models you already have.** It sends
each piece of work to Claude, Codex, Gemini or a model on your own machine. It keeps the project's memory across
all of them, and it estimates what a call will cost before you send it.

It runs on your computer, uses each provider's official client with your own sign-in, and needs no API keys and
no third-party Python packages (standard library only).

> *Synodía* (συνοδία) is Greek for a company of people travelling together.

## Our goal

**Get the most useful work out of the AI you already have, with the fewest tokens and no loss of quality.**

Today every AI lives in its own app, with its own memory, limits and habits. You end up as the go-between: copying
context from one to another, watching quotas and checking the results. Synodia aims to take over that job and be the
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
- **Built with itself.** Synodia is developed using Synodia, so we run into its problems before you do.

Some of this works today and some is still ahead. [Project status](#project-status) shows which is which.

## Why Synodia

| When you use several AIs by hand | With Synodia |
|---|---|
| One plan runs out midweek while another renews with most of its quota unused. | Quotas appear on one screen with their reset times (automatically for Codex and Antigravity, and from reply events, Claude Code's status line, or manual entry for Claude). |
| Each new chat starts from zero, and you explain the project again. | Projects keep a living brief, decisions and notes. Every model receives the parts that matter for the task. |
| A one-line question quietly costs thousands of tokens. | You see the measured overhead of each provider and the size of your context before sending. |
| An agent edits the files you are working on. | Agents work in an isolated copy. You review the diff and apply only the files or hunks you want. |
| The model that wrote the answer also judges it. | A different model can audit the result, or several can answer independently. |

## What makes Synodia different

There are already good tools for orchestrating AI, and Synodia doesn't try to replace them. It focuses on a few
things we haven't found together in one place:

| Focus | What it means |
|---|---|
| **The plans you already pay for** | Synodia works through the official command-line clients of Claude, Codex and Antigravity, with your own sign-in. It needs no API keys and adds no per-token bill. |
| **Every quota in one view** | It reads remaining quota at no token cost — automatically for Codex and Antigravity, and from response events, Claude Code's status line, or manual entry for Claude — and checks it before sending work. |
| **One memory across vendors** | A project's brief, decisions and notes travel with the work, whichever company's model is doing it. |
| **Cost before you send** | You see the overhead of each provider and the size of your context before a single token is spent. |
| **Coordination at zero tokens** | Routing, memory selection and diffs are plain code. Models are used only for the work itself. |
| **Rules first** | Respecting each provider's terms and limits is a design rule, not an afterthought. |
| **Small and local** | No server, no telemetry, no Python packages: one folder on your computer. |

## What you can do

| Mode | What happens | Good for |
|---|---|---|
| **Chat** | One model answers, with the project's memory attached. | Everyday questions |
| **Council** | Several models answer the same question without seeing each other. You can pick the best answer, compare, critique or synthesize them. | Decisions with no obvious answer |
| **Audit** | One model solves the task and another reviews the solution. | Work you can't afford to get wrong |
| **Plan** | An orchestrator model proposes the steps. You approve them, and Synodia runs them. | Larger goals |
| **Agent** | Claude, Codex or Gemini edits a copy of your folder. You review, test, apply and commit. | Changing real code |

The orchestrator is a role, not a product. Choose who plans and who executes for each project, and set the order
of replacements if one runs out of quota.

## How it works

```mermaid
flowchart LR
    you([You]) --> syn{{Synodia}}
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
| Claude | ~2,600 | 2 |
| Codex | ~8,700 | 9 |
| Gemini, through Antigravity | ~13,300 | 49 |

These are medians from one machine in December 2026. Some samples are small, and clients change. Run
`python -m synodia models` to see the figures for your own calls. [Token usage](docs/TOKEN_USAGE.md) explains
how they are measured and what Synodia does to lower them.

## Quick start

**Step 0 — Check prerequisites.** You need Git and **Python 3.15 or later** (see `pyproject.toml`). Check your
version first (`python --version`, or `python3 --version` on Linux); if you need 3.15, install it from
[python.org](https://www.python.org/downloads/). Synodia is developed on Windows 11 and tested on Windows and Linux
in CI.

```powershell
git clone https://github.com/Tralser/synodia.git
cd synodia
python -m synodia setup                  # guided first-run check (0 tokens)
python -m synodia app                    # desktop window (Windows/Edge); use `python -m synodia ui --open` on Linux or other browsers
```

On first launch, Synodia creates a local `.state/` folder (ignored by Git) and opens the guided setup screen with
**all paid providers turned off**. You can also run `pip install .` to use the shorter `synodia` command directly
(no external packages are installed), and switch languages anytime with `python -m synodia settings language en|es`
or in **Settings**.

<p align="center">
  <img src="docs/assets/cli-check.png" alt="Output of python -m synodia check showing paid plan quotas, a local Ollama model, and system health at zero tokens (example data)." width="82%">
</p>
<p align="center"><em><code>python -m synodia check</code> — providers, quotas, local models and system health at zero tokens (example data).</em></p>

<p align="center">
  <img src="docs/assets/app.png" alt="Synodia desktop app in English showing the planetary orrery, side-by-side Council answers from Claude and Codex, live quota gauges, and usage metrics (example data)." width="100%">
</p>
<p align="center"><em>The Synodia app — project chats, planetary orrery, side-by-side Council answers, live quotas and usage metrics (example data).</em></p>

### Path A — Free and local in 3 minutes (Ollama)

Install [Ollama](https://ollama.com) (or start [LM Studio](https://lmstudio.ai) or
[`llama.cpp`](https://github.com/ggml-org/llama.cpp) locally), pull a model, discover it, and ask your first
question:

```powershell
ollama pull qwen3.5:9b
python -m synodia local-models discover
python -m synodia local-models add qwen3.5:9b --name ollama
python -m synodia ask "Explain Git worktrees in two sentences" -p ollama
```

With an OpenAI-compatible local server such as LM Studio or `llama.cpp`, pass `--style openai --url http://127.0.0.1:1234`.
You can also add detected local models under **Settings → Models**, or edit `local_models` in `.state/config.json`
(see `config.example.json`; omitted keys fall back to safe defaults with paid use turned off).

### Path B — Add your paid plans (Claude / Codex / Gemini)

1. Install and sign in with the official client for any plan you already have:
   [Claude Code](https://code.claude.com/docs/en/overview) (`claude`),
   [Codex CLI](https://developers.openai.com/codex) (`codex`), or
   [Antigravity CLI](https://antigravity.google/docs) (`agy`).
2. Run `python -m synodia setup` or `python -m synodia check` (0 tokens) to verify what Synodia sees.
   You can preview token overhead before sending with `python -m synodia ask "Explain Git worktrees" -p codex --estimate`.
3. Enable explicit paid use in **Settings → Models** or set `"allow_commercial": true` in `.state/config.json`.

Illustrative examples once paid use is enabled (run `agent` inside your own project folder, not inside Synodia's repo):

```powershell
python -m synodia ask "Review this design" -p codex -p claude                # a council of two
python -m synodia agent /path/to/your-project "Add a parser test" -p agy --mode edit
```

### Troubleshooting

- **`python` is older than 3.15:** install Python 3.15+ and invoke it explicitly (`py -3.15 -m synodia check` on Windows or `python3.15 -m synodia check` on Linux).
- **`msedge.exe` was not found:** run `python -m synodia ui --open` to open Synodia in your default browser.
- **Ollama is not detected:** start it first (`ollama serve`) and rerun `python -m synodia local-models discover`.

### Providers

| Provider | Official client | Cost | Agent mode | Quota reading |
|---|---|---|:---:|---|
| Claude | Claude Code (`claude`) | Your plan | Yes | Reply events, Claude Code status line, or manual entry |
| Codex | Codex CLI (`codex`) | Your plan | Yes | Automatic |
| Gemini | Antigravity CLI (`agy`) | Your plan | Yes | Automatic |
| Agy Claude | Antigravity CLI (`agy -p agy-claude`) | Your plan | No | Automatic (Antigravity's separate Claude/GPT quota) |
| Local models | [Ollama](https://ollama.com), [LM Studio](https://lmstudio.ai), [`llama.cpp`](https://github.com/ggml-org/llama.cpp) | Free | No | Not needed |

## Safe by default

- **Paid use is opt-in.** Paid providers start disabled. Letting Synodia choose them automatically is a second,
  separate setting.
- **No surprise API bills.** API keys in your environment are removed before a client starts, so work stays on the
  plan you signed in to.
- **Your files stay yours.** Agents work in a copy, and nothing reaches your folder until you apply it.
- **Spending has brakes.** Synodia keeps a 5% quota reserve and allows up to 15 paid calls in 10 minutes. You can
  change both.
- **Private by design.** There is no Synodia server and no telemetry. The app listens only on your own machine, and
  history stays in a local SQLite file. A prompt goes only to the provider you send it to.
- **Work data stays local.** Anything you mark as `work` is never sent to a personal paid plan.

### Respecting every provider's rules

Synodia helps you get more from the plans you pay for, **within each provider's terms and limits**. It uses official
clients only. It never handles your credentials, rotates accounts or works around a quota: when a provider says
stop, Synodia stops. Read the full [provider policy](docs/PROVIDER_POLICY.md).

Synodia is an independent project. It is not affiliated with or endorsed by Anthropic, OpenAI or Google.

## About this project

Synodia is an independent side project, built with the help of the same AIs it coordinates. Claude, Codex and Gemini
write, review and test much of its code. Since the app became usable, that work runs through Synodia itself: it plans
its own changes, makes them in an isolated copy and tests them before they are applied. Every improvement to Synodia
is also a test of Synodia.

It is still very early. Parts of it change from week to week, and some of what this page describes is still evolving.
There are other great options, and more will appear. Synodia isn't here to compete with them — it's here to add
something I couldn't find in one place, built with care and meant to last.

## Project status

| Area | Status |
|---|---|
| Chat, council, audit, plan and agent modes | Working |
| Project memory, quotas, usage metrics, diff review and project export/import | Working |
| Testing and committing an agent's changes from the app | Working |
| English and Spanish interface | Working |
| Guided first run and local models (Ollama, LM Studio, llama.cpp) | Working |
| Standalone installer (beyond `pip install .`) | Next |
| Linux | Unit tests pass in CI; web UI works via `synodia ui` (`synodia app` uses Edge on Windows) |
| macOS | Not tested yet |

## Documentation

| Guide | What it covers |
|---|---|
| [App guide](docs/APP_GUIDE.md) | Using the app, panel by panel |
| [Interface](docs/INTERFACE.md) | How the app maps to the CLI |
| [Token usage](docs/TOKEN_USAGE.md) | What each mode costs and how it was measured |
| [Provider policy](docs/PROVIDER_POLICY.md) | How Synodia respects each provider's rules |

## Contributions

Synodia is open source so that anyone can download it, use it and read how it works. It is developed by its author
alone, so pull requests and other code contributions are not accepted. If something doesn't work or you have an
idea, you're welcome to [open an issue](https://github.com/Tralser/synodia/issues).

## License

Copyright 2026 Tralser. Synodia is licensed under the [Apache License 2.0](LICENSE).

Claude, Codex, Gemini, Ollama and the other names mentioned here are trademarks of their owners. The license does
not grant permission to use the Synodia name or logo to suggest endorsement.
