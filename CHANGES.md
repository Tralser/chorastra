# Changes

## 0.1.0

### Installation and interface

- Chorastra is one native program written in Rust: it starts at once and needs no Python. Install it from GitHub with `cargo install`.
- Use a native window on Windows, which draws itself and needs no browser and no server. Elsewhere the app opens in a browser. The app and CLI offer English and Spanish, with a language selector and guided provider setup.
- Open links and local pages beside the chat, in the built-in browser of the native window.
- Create a desktop shortcut with `chorastra app --shortcut`.
- Chorastra backs up saved agent and plan history before updating the metadata.
- Run `chorastra` alone for an interactive console with menus, live formatted answers, file mentions, and change review.
- Build a Windows installer that needs no administrator rights.
- See each chat as a musical score: every model is a voice with its own line and color, and every turn is a column of notes. Click a note to go to its turn, or listen to the whole chat as music, where every answer belongs to the chord of its moment.
- Choose your sky: Cyanotype, Daylight, or Brass. Quotas appear as waning moons, and each project has its own constellation.
- Start a chat by picking what you want to do. Chats take their title from the first message.
- Open Today (`Alt+T`) to see what waits for you in every project, what is working, and which models answered in the last two weeks.
- Search for several words in any order, or for an exact phrase in quotes, and go straight to the message.
- Restore the daily safety copy of your chats, attached files, memory and projects from Settings or with `chorastra backup`.
- Use the app comfortably in narrow windows: the sidebar becomes a drawer and the chat keeps its width.
- Read every error message, and get the files of a new project, in the language you chose.
- Save settings, review changes, and discard copies on Windows even when another program, such as an antivirus, holds a file for a moment.
- Check the build with `chorastra --version` or in app Settings.

### Chats, reviews, and plans

- Ask one model in Chat or ask several independently in Council. Compare existing answers locally, record a verdict, or explicitly request a critique or synthesis.
- Assign one model to answer and another to review the result in Audit.
- Let Auto spend first the quota that would expire unused, and see which model it would choose, and why, before sending.
- Know before sending when a message is too long for the model you chose. Auto leaves out the models that cannot take it whole.
- Read the earlier answer, at no cost, when you are about to ask something you already asked.
- Leave a message half written: each chat keeps its own draft, also after closing the app. Press ↑ in an empty message to bring back the last one.
- See a turn as interrupted, instead of working forever, when the computer turned off in the middle of an answer.
- Generate a plan with a project-specific orchestrator and executor list. Review the steps before execution. A rate limit, or a model that does not answer, can advance to the next provider in the configured chain. A provider's policy refusal ends the attempt chain.

### Agents and change review

- Get small plans and edits from Claude, Codex and Gemini in a single call when the needed files fit in one message, for a fraction of the tokens. You do not have to name the files: Chorastra finds them, and the model can ask for others.
- Do a plan that was proposed over the work of an agent in that same copy, and keep which files can be run on Linux and macOS.
- Run agents in isolated working copies, inspect file and line diffs, and apply selected changes after review.
- Configure a project test command to run in the agent copy. Review the result before applying and run it again in the project when needed.
- Start a duel: two or three agents do the same task in separate copies, your tests compare them, and you choose which result to apply. The project keeps count of who wins.
- Agree first on what counts as right: another model writes the checks before an agent starts, you keep the ones that are right, and the work is tried once more when one fails. After that, one click hands it to a better model. An agent can say that a check is wrong, and you decide.
- Know when two agents change the same files: whether both fit, whether the tests still pass with both together, and which lines only one of them can have. If your own folder changed meanwhile in other lines, both changes can be kept.
- Read what an agent says without its raw edits, which are in their own review.
- Approve what an agent proposed, and the work keeps the folders that you allowed or left out. When it could not be done, the command says why.
- Let Codex edit its copy on Windows with its full agent, closed in that folder, and its commands without network.
- Undo an applied checkpoint while preserving files edited since the checkpoint. Project permissions control the agent mode and spending confirmation threshold.

### Project memory and context

- See what does not match in an answer: its sums, the totals of its tables, the text it quotes, and the files and lines it names are checked on your computer, at zero tokens. If you want, its links are visited too, to tell you which ones lead nowhere.
- Bring a conversation of Codex or Claude Code into a project and go on with any model, from the menu of the project or with `chorastra bring`.
- Get answers about what changes, such as prices, versions or who holds a post: every model, the local ones included on Windows, looks it up on the web when it needs to, without being told, and links what it used. Agents can too.
- Ask from an Android phone and get the answer there in a notice, also with the app closed, and reply from the notice. It works with as many computers as you use, talks to each one directly and encrypted, and nothing listens until you connect it.
- From the phone, also see Today and the quotas, find and bring chats, send pictures and see them in the chat, let an answer use a program of the computer, send councils, plans and messages for later, listen to a chat, and keep the moons on the home screen. With your leave on the computer, send agents, review their changes and apply them with your fingerprint.
- A long reason why something was refused is shown whole.
- Reach Chorastra from any program: it can stay beside the clock when its window is closed, and the keys you choose bring it and put it away. Opening it twice brings the window that was already there.
- The settings of a project and those of all Chorastra are now apart, each in its own page.
- Dictate a message on Windows, with a free speech model that runs on the computer: nothing you say leaves it and no quota is spent.
- Hear an answer: **Read aloud** in its menu, or every answer of the open chat with an option in the settings. Each AI has its own voice, and code is left out. The voices are those of Windows, or more natural ones that you can download once, so nothing leaves the computer and nothing is spent.
- Find the code of a question better: a function whose name is in the question goes first, and the explanations of Python functions count.
- Repeat the comparison between Codex alone and Codex inside Chorastra with `scripts/compare.py`.
- Attach or paste a long log and only what matters goes: the strange lines with what was around them, and of the ones that repeat, the first, the last, the highest and how many there were. A long JSON file goes without its empty space. Name some lines (`app.log:100-200`) to send them as they are.
- Answers say each thing once: no summary at the end, no tests or alternatives that nobody asked for.
- Let Claude, Codex, Gemini, your local models and agents use a program of your computer, through its MCP server: Roblox Studio with one click, or any other by its command, also with `chorastra connections`. They only look until you let them change things, they get only the tools you choose, and every answer records what it used.
- Say how something has to be done with a skill: choose one under the message or write `@skill:review`. Only the one you name is sent. Six come with Chorastra, you can write yours in the settings, and the ones you already have in `.agents/skills`, `.claude/skills` and `.gemini/skills` work too.
- Estimate what a message will cost from the last ones, without counting those that needed several calls.
- Start a project from zero: choose what you are going to make, and Chorastra shows the first files, with the reason of each one, and creates the ones you want. Also with `chorastra init <folder> --kind <kind>`. It uses no model.
- Prepare an existing folder with fewer suggestions: no example task, and no moved documents where there is no code.
- Let Chorastra read the folder of a project on your computer, from its page or with `chorastra understand`. Each question then carries only the code it needs, and a model that needs more asks for it. No local model is required.
- Send questions to Codex without the instructions and tools it only needs to work on a folder: about 6,000 fewer input tokens in each one.
- See what each message really spent when a conversation of Codex goes on, instead of the sum of all of it.
- Keep chats, instructions, notes, project briefs, and knowledge files in local project state. Search chat history and export or import project bundles with secret and personal-path filtering.
- Save project prompt templates with fields, reuse them in the app or CLI, and include them in project transfers.
- Compact a long chat on request and preview the per-message token estimate. A local model can summarize the history. The original turns stay available.
- Review the context breakdown before sending and exclude individual context sources. Resolve `@diff`, `@staged`, `@file`, and `@map` locally.
- Attach text files and send images to supported vision providers.

### Providers and usage

- Connect official Claude Code, Codex, and Antigravity clients, or configure local endpoints for Ollama, LM Studio, and llama.cpp.
- Remember model selections per project and mode. The app shows when a saved model is unavailable and lets you clear the preference.
- See what is left of your Claude, Codex, and Antigravity plans update by itself in the app and under the console prompt, at zero tokens.
- Chorastra detects by itself which paid clients are signed in and have a plan. It skips the ones that cannot be used and brings them back when they can, without changing your project settings.
- See whether each plan lasts until it renews at the current pace, and get a suggestion when weekly quota is about to expire unused.
- Send a message later, at a set time, when a plan renews, or on the last day of its week with what it would lose. It goes out once while Chorastra is open.
- Inspect recorded input, cache, and output usage, available quota readings, and recent activity. Estimate context cost before sending and configure spending thresholds.
