# Token usage

Figures in this guide come from one machine in December 2026, with small samples.

## How usage is measured

Usage data comes from `.state/chorastra.db`, which records the token counts reported by each client. You can
regenerate the tables locally with `chorastra usage` or `chorastra usage --by model`. None of
the tables in this section spent extra commercial tokens; the direct-work, permission-mode and cache figures come from
short test calls.

Fixed input per call is calculated as the median reported input minus `prompt / 4`. This estimates the tokens
each client adds on its own (system prompt, tool definitions, and built-in instructions) before your prompt.
Local models spend no commercial quota; their cost is time.

## What each mode costs

The table below shows the eight provider profiles measured on the author's machine (a fresh installation starts
with the official CLIs plus whichever local models you add) and their measured cost per call:

| Provider | Model | Type | Calls (successes) | Fixed input per call | Median input | Median output |
|---|---|---|---|---|---|---|
| `codex` | client choice | paid | 13 (13/13) | ~8,715 | 10,511 | 233 |
| `agy` | `gemini-4-hydrogen` | paid | 64 (49/64) | ~13,322 | 15,438 | 5,794 |
| `agy-claude` | `claude-sonnet-5-5` | paid | 1 (1/1) | ~19,410 | 19,639 | 66 |
| `claude` | `sonnet` | paid | 8 (7/8) | ~2,645 | 4,694 | 4 |
| `ollama` | `qwen3.5:9b` | local | 15 (15/15) | 0 | 35 | 46 |
| `qwen-iq4` | `qwen4-35b-a3b-ud-iq4_xs` | local (on-demand) | 3 (2/3) | 0 | 308 | 112 |
| `qwen-4b` | `qwen3.5:4b` | local | 10 (10/10) | 0 | 121 | 54 |
| `gpt-oss` | `gpt-oss:20b` | local | 3 (3/3) | 0 | 73 | 81 |

Sample sizes are small. Fixed input for `claude` and `codex` counts only calls made in lean mode (2 and 9 calls).
Before lean mode it was ~5,430 for `claude` and ~13,538 for `codex`.

Per call, `claude` adds the least of the commercial providers and `agy-claude` the most, so `agy-claude` stays out
of auto mode. Among the local models, `qwen-iq4` (3 s median) and `qwen-4b` (8 s) are the fastest, and `gpt-oss`
(42 s) is the slowest.

Main findings, from the first round of measurements:

- **Fixed cost dominates.** In `query` with `agy`, ~77% of median input is fixed (12.4K of 16.2K). In
  `delegation` with `agy`, 98% is fixed (12.7K per attempt for 303 prompt tokens). In `chat` with `agy-claude`,
  99% is fixed.
- **Reasoning dominates Antigravity (`agy`) output.** 87% of output in `query` (30,604 of 35,078 tokens) is
  reasoning. With `--effort low`, output dropped 63% (1,206 output tokens instead of 3,289 on a
  bounded question). The most expensive single case (24K output) used `medium` effort.
- **A council costs the sum of fixed costs.** Calling `agy` and `agy-claude` together costs ~31.8K input tokens
  before the first word. In one council, `codex` used its read tools to explore the repository and reached
  66.9K input (63K cached) for a 332-character question.
- **Resuming costs more than a fresh turn.** Resuming a session in `agy` cost 17.5K input tokens versus 13.9K
  for a new query.
- **Chorastra's own context is bounded.** The memory brief weighs ~810 tokens (3,241 characters), layered session
  history uses three explicit budgets (`economic` = 2 recent turns × 1,200 chars + 800-char
  summary + 1 retrieved older turn; `normal` = 4 × 3,000 + 1,500 + 2 retrieved; `deep` = 8 × 8,000 + 3,000 + 4
  retrieved), and `--find` context is capped at 60,000 characters (largest recorded prompt: 22,360 characters).

## What Chorastra does about it

| Feature or command | What it does | Measured or calculated saving |
|---|---|---|
| `chorastra usage` | Reports usage tables by model and by mode from `.state/chorastra.db`. | Measures spend locally (0 tokens). |
| `ask --estimate` | Shows measured fixed cost plus `prompt / 4` per provider before sending. | Prevents expensive calls by mistake (0 tokens). |
| `ask "p1" --and "p2" --and "p3"` | Sends multiple numbered questions in a single call. | Calculated: `(N−1) × fixed`. Three questions to `agy` save ~24.9K (from ~37.3K fixed to ~12.4K). |
| Router by fixed cost | Under `-p auto`, among commercial providers of equal quality, picks the lowest fixed cost (in thousands), then quota. | Calculated: a short question sent to `claude` instead of `agy` saves ~10.7K fixed tokens. Only acts when `auto_commercial` is `true` (off by default). |
| Direct work (`agent_direct`) | On by default. When the files a task needs fit in one message, one call returns the whole plan or edit instead of a tool loop. `agent --full-agent` skips it. | Measured on small edits, all correct: `claude` 26,743 → 2,395 input tokens per task (4 tasks, −67% reported cost); `agy` 65,622 → 14,600 (2 and 8 tasks); `codex` 46,364 → 8,966 (1 task; 36,815 of the first were read from its cache). |
| No plan mode for `claude` answers | Tools stay denied, but Claude no longer receives plan-mode instructions or answers with a plan nobody asked for. | Measured: fixed input 2,647 → 1,978 (−25%), reported cost −52% on a short question. |
| Five-minute cache for `claude` | A subscription writes its prompt cache for one hour at twice the input price. A single answer never rereads it that late. | Measured with 14K tokens of context: reported cost $0.055 → $0.035 (−36%). |
| Claude lean mode (`claude_lean`) | On by default. Disables slash commands, dynamic system prompt sections, `CLAUDE.md` files, auto memory, git instructions, bundled skills, and the Claude API skill per call. | Measured (1 sample): fixed cost drops from ~5,430 to ~2,640 (−51%), with 649 tokens read from cache. |
| Codex without `AGENTS.md` | Passes `-c project_doc_max_bytes=0` so `codex` does not load repo instructions or explore the repo. | Calculated: ~1K per call minimum; up to ~50K in the council that explored the repo. |
| Lean Codex (`CODEX_LEAN_ARGS`) | On by default. Disables plugins, apps, tool suggestions, sleep tool, subagents, and bundled/system skills per call while keeping shell, images, and reasoning. | Measured locally (0 tokens): prompt drops 18% without user config (47.9K → 39.2K characters) and 30% with it (70.8K → 49.5K), roughly 2–4K tokens per call. |
| Codex for a question | On by default with lean Codex. A question has everything it needs in the message, so Codex goes without its instructions and tools for working on a folder. If a version of Codex does not know one of these settings, the call is repeated without it, at no cost. | Measured: 8,551 → 2,564 input tokens for the shortest message (−70%). |
| Custom Claude prompt (`claude_system_prompt`) | Off by default. Replaces Claude Code's agent prompt with a short custom prompt. | Measured: half the input tokens (2,645 → 1,297) but no lower reported cost, because the default prompt is already read from cache. |

## The web only when it is needed

A model that always carries its web search spends on it in every question. Chorastra tells the model that it can ask for it instead,
and turns it on in the same conversation when it does. Nobody has to say "search": in eight questions that did not, five of them
about things that change, Codex asked for the web in those five and answered the other three at once.

| Codex, a short question | Input tokens |
|---|---:|
| Without the web | 2,747 |
| Able to ask for it | 2,819 |
| With the web always on | 4,151 |

When it is needed, it is used without a limit of ours: a question about prices took 53,173 input tokens, 45,262 of them from the
cache. Gemini always carries its search, so allowing it adds nothing. A local model first says, on your computer, what kind of
question it is: `qwen3.5:9b` and `qwen3.5:4b` were right in 38 of 38, in less than half a second each.

## Questions about a folder

When a project has a folder that Chorastra has read, a question carries the pieces of code that have to do with it and an
index of the parts of those files. A model that needs something else answers with what it wants to see, and gets just that in
the same attempt, up to three times.

Five questions about this repository, asked to Codex on 31 December 2026, by itself and through Chorastra without any local
model:

| | Codex by itself | Through Chorastra |
|---|---:|---:|
| Input tokens, all five | 538,867 | 131,873 |
| Of them, read from the cache | 489,924 | 80,067 |
| Input, counting cached tokens at a tenth | 97,935 | 59,813 |
| Output tokens | 2,874 | 942 |
| Seconds per question | 18 to 33 | 7 to 20 |

It is a small sample, judged by hand: the answers were comparable, and the ones of Codex by itself cited somewhat more
detail in two of them. Without a local model, the right file is in the message or named in it in 40 of 48 questions of our own
test, and with descriptions written once by `qwen3.5:9b`, in 44.

Agents work the same way: when a task does not say which files it is about, they get the ones that have to do with it, and can
ask for others. Two small changes to this repository, done by Codex on the same day:

| | Full agent | Single call |
|---|---:|---:|
| Input, counting cached tokens at a tenth: first change | 16,149 | 6,969 |
| Second change, which also touches the documentation | 17,036 | 12,328 |
| Seconds | 22 and 32 | 9 and 20 |

Both ways made the right changes. The full agent also corrected a test in the second one, which the single call did not, so
let Chorastra run the tests before you accept.

## The same jobs, with Codex alone and with Chorastra

Six jobs in a project of 38 files of real code: two faults to correct, three things to add and a change in two files. No job says
where to look. Each one starts from a clean copy, and a check that no model sees says whether it was done and nothing else broke.
On 31 December 2026 each job was done twice by the Codex client alone and twice by the same Codex inside Chorastra:

| | Codex alone | Codex in Chorastra | |
|---|---:|---:|---:|
| Jobs done right | 12 of 12 | 12 of 12 | |
| Input tokens | 1,108,056 | 214,966 | −81 % |
| Input tokens, counting at a tenth those that were read before | 185,805 | 118,710 | −36 % |
| Output tokens | 9,834 | 3,335 | −66 % |
| Seconds, one job after another | 373 | 167 | −55 % |

The client looks for the code by itself, with one call for each step, and every call reads again all that came before. Chorastra
finds the code on this computer, sends it with the job and applies what comes back, usually with one or two calls. In long jobs that
need to run programs while they are done, the client alone may do better: `--full-agent` leaves the work to it.

You can repeat it with your own account, and it spends some 25 calls of your plan:

```
python scripts/compare.py --chorastra rust/target/release/chorastra.exe
```

## Logs and data

Programs repeat themselves, and a model reads every line. Before a long log leaves this computer, Chorastra keeps the lines
that are strange, with the three before and after each one, and of every line that repeats only the first, the last and those
with the highest numbers, with the count of all of them. A long JSON file goes without the space between its parts. No model
takes part. A CSV file, code and short texts are not touched, and lines named by their numbers go as they are.

The same question to Codex with the whole file and with what Chorastra sends, on 31 December 2026, once each. Both files were
made for this, so the right answers were known, and the four answers were right:

| | Whole | Sent now | |
|---|---:|---:|---:|
| Find the cause of a failure and the slowest request in a log of 853 lines | 27,869 | 4,728 | −83 % |
| Look for three things in a JSON file of 160 sensors | 12,932 | 8,516 | −34 % |

## Answers without repetition

What a model writes costs more than what it reads. The rules that go with a chat ask it to say each thing once and to stop. Five
questions to Codex on the same day, before and after that change: 3,580 output tokens against 2,007 (−44 %), and 92 seconds
against 61. We read the answers of both: the review still found the four planted bugs, and nothing that was asked was missing.

## Skills

The official clients describe to the model every skill they know, in every conversation. Chorastra sends none until a message
names one, and then only its text: about 100 tokens for each of the six it brings.

A skill can also save. The same review of a file with four planted bugs, by Codex on 31 December 2026, once each:

| | Without a skill | With `@skill:review` |
|---|---:|---:|
| Planted bugs found | 4 of 4 | 4 of 4 |
| Input tokens | 2,912 | 3,006 |
| Output tokens | 1,919 | 496 |
| Seconds | 42 | 13 |

## How to spend less

- **Use local models for bounded tasks.** `ollama` (`qwen3.5:9b`, 21 s median) and `qwen-4b` (8 s median) spend
  hundreds of tokens and no commercial quota.
- **Check estimates first.** Run `ask --estimate` before large commercial calls and `chorastra usage` to see
  where quota goes.
- **Group related questions.** Use `--and` to pay the fixed input cost once for several questions.
- **Lower effort on bounded questions.** Pass `--effort low` to `agy` when deep reasoning is not needed.
- **Prefer fresh queries over resuming.** In `agy`, starting a new query is cheaper than `--continue`.
- **Skip resending context when not needed.** Use `follow --no-context` for critique or synthesis when the
  previous response is enough.
- **Keep lean modes enabled.** `claude_lean` and lean Codex are on by default; reserve `agy-claude` (~19.4K
  fixed cost) for explicit fallback when needed.
- **Keep prompts focused.** Chorastra already caps memory briefs, session history, and `--find` context, so
  fixed client overhead is the main driver of commercial spend.
