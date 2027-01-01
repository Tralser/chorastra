# Chorastra App Quick Guide

[Install Chorastra](../README.md#quick-start) and run `chorastra app`. On Windows it opens the native window. Elsewhere, or when a port is asked for with `--port`, it opens the same workspace with Edge, Chrome, Chromium or Brave, and `chorastra ui --open` opens it in your usual browser. You can switch between English and Spanish in **Settings → Language and version** or via `chorastra settings language en|es`.

The sidebar brings together projects and chats. Each project has its own brief, instructions, and memory shared across its chats. A new chat offers four starting points (ask, compare opinions, plan, or change files) and takes its title from your first message; use **Rename** in the `⋯` menu to change it. In a narrow window, open the sidebar with the menu button next to the title.

## Today

Click **Today** in the sidebar, or press **Alt+T**. The number next to it counts what waits for you in all your projects:

- plans to approve, agent changes to review, and duels to decide, from the last two weeks;
- answers that failed in the last week, until you continue that chat;
- memory a model proposes, and messages left for later that could not go out.

Each row has one button that takes you to the exact place. **Not now** takes the row off the list and changes nothing else. At the top, every project appears as its constellation: the brighter it is, the more recent its last chat. Click one to open the project. At the bottom, a score shows which models answered on each of the last fourteen days. Everything is read from your own computer, at zero tokens.

## Chat, council, and audit

- **Chat.** Open a project, click **New chat**, choose a model under **with**, and send. Once you choose Claude, Codex or Gemini, the same menu has a **Model** row with the versions each one offers; the list of Codex is the one that its own client keeps. For Claude, the default is always the newest version of its family, and choosing a number keeps that one. Fable is not in the list because a plan may charge it apart. You can attach files or images. Open **Context** before sending to see which layers Chorastra prepares and how much each one takes.
- **Auto.** With nothing chosen under **with**, Chorastra picks the model and shows it there as you write, for example **Auto, Gemini**; hover over it to see why. Among the models you can use now, measured quality decides first. Between equals, it starts with the plan that would lose a quarter or more of its week unused and leaves for last the one that would run out before it renews; then it looks at the measured cost of a call. A model that cannot take the whole message, with its history and files, is left out: Gemini, for example, takes about 24,000 characters. If you chose that model yourself, the composer tells you before you send. Paid models take part only if you turned on `auto_commercial`.
- **Council.** Under **with**, select multiple models to get independent responses. Click **Best answer** on the response you prefer, or use the direct **Compare**, **Critique**, and **Synthesize** buttons on the council card (also available with **Ctrl+K**).
- **Already asked.** When you write a question that you asked before, in this project or another, the composer says when and which model answered. **Read that answer** takes you there without spending anything. You can also ignore the notice and send. It compares the words on your computer, and a different number, name or "not" counts as a different question.
- **Drafts.** Each chat keeps what you were writing, with its attachments, when you change chats or close the app. The sidebar marks chats with a **draft**. In an empty message, **↑** brings back the last one you sent.
- **Checked answers.** As each answer arrives, Chorastra works out its sums and the totals of its tables, looks for the text it quotes in what you sent and, when it knows the folder of the project, for the files and lines it names. It spends no tokens. What is wrong is told below the answer, with the right value when there is one; the rest is only counted. It stays quiet when it cannot tell, and it does not check whether a fact is true. With **Settings → Chorastra → Check the links of the answers**, which is off until you want it, your computer also visits the links of each answer once it has arrived, and tells you which ones lead nowhere. Those sites see your connection, as if you had opened them. Addresses of your own network, links with a question or a long code inside, and chats with work data are never visited.
- **Bring a chat.** In the menu of a project (**⋯**), **Bring a chat** lists the conversations that Codex and Claude Code keep on this computer. The one you choose is copied into the project, with your questions and the last answer to each one, without keys or personal folders, and you go on with any model. The original does not change. If you go on there too, bring it again to add what is new. From the command line: `chorastra bring`, and then `chorastra bring <id> --project <name>`.
- **Search.** Write several words in any order, or an exact phrase in quotes. The result opens the chat at that message.
- **From other programs.** In **Settings → Chorastra** it can stay beside the clock when you close its window, so that messages left for later still go. There you also choose the keys that bring it to the front from anywhere; the same keys put it away. To end it, press its icon with the right button and choose **Quit**.
- **Connections.** Claude, Codex, Gemini and the models of this computer can use one of its programs while they answer, if it has an MCP server. Add it in **Project → Connections**: Roblox Studio has its own button when it is installed, and any other takes the command that starts its server. Then click its name under the message (or **Connections**, when there are several); it stays on for that chat until you click it again or close the app.
  - **Only looks** gives the tools that say they change nothing. **Looks and changes** gives the others too. What a model does there is done at once, without a copy to review, and it can reach anything you can open in that program: keep a copy of what matters.
  - Every tool adds its description to each step of an answer, so the page shows what they weigh and you choose which ones to give. Chorastra starts with the 16 that matter for building in Roblox Studio (12 when it only looks), of 49.
  - Each answer says which tools it used, also when it failed or you stopped it. Hover over the line to see on what.
  - In Roblox Studio, first open **Assistant → … → Manage MCP Servers** and turn on **Studio as MCP server**.
  - Gemini answers through Antigravity, which only starts the programs of its own settings. If the program is there too, Gemini can use it, and only the tools you chose, in that message alone. If it is not, Chorastra says how to add it and changes nothing there.
  - A server on the web needs a program that reaches it, such as `npx mcp-remote <address>`. Keys are not kept: a server that needs one has to read it from its own settings.
  - A model of this computer needs to know how to use tools, as Qwen 3.5 does. Chorastra uses them for it, without spending any quota, and gives it only the tools you chose. Auto takes one only if you ask for local models.
  - An agent can use them too, also from the phone. What it does in those programs is not in its copy, so it is there before you review anything. One that only proposes a plan only looks. Duels, plans in steps and messages left for later do not use connections.
- **Skills.** Press **+** under the message and choose **Skills**, or write `@skill:` and its name, to say how it has to be done: look for bugs, find a cause, write tests, decide, make a text clear or explain something. It also works in Council, Audit, Plan and Agent. Only the skill you name is sent. In **Settings → Chorastra → Skills** you can read them, write yours or change one of these.
- **The web.** Nobody has to ask for it: when a good answer depends on something that changes, such as a price, a version or who holds a post, the model looks it up and links what it used. While it does, the chat says **Looking it up on the web…**. Claude, Codex and Gemini use the web search of their own clients. A local model has none, so on Windows the window reads the pages for it, in a private browser apart from yours that keeps nothing. Questions marked as work data never go to the web.
- **Long messages.** A message of more than 20,000 characters becomes an attached file as soon as you paste it. It goes whole, and it stays for the next messages of the chat until you remove it from under the text. Agents and plans take no files, so their tasks have to be shorter.
- **Dictate.** On Windows, press the microphone under the message, or **Ctrl D**, and speak. Press it again to write what you said where the cursor is, or **Esc** to drop it. The first time it asks to download a free speech model, Parakeet v3 from NVIDIA (CC BY 4.0), which knows 25 languages, and sherpa-onnx (Apache 2.0), which runs it. After that it works without internet, your voice never leaves the computer and no quota is spent. You can remove it in **Settings → Chorastra**. Names and words of another language are where it errs most, so look at the text before you send it.
- **Read aloud.** In the menu of an answer (**⋯**), **Read aloud** says it with a voice of Windows, a different one for each AI. **Stop reading** is there too, and at the top of the chat. In **Settings → Chorastra** you can have every answer of the open chat read when it arrives. To add voices in other languages, open the Windows settings for speech. For voices that sound like a person, download them once in **Settings → Chorastra → Reading aloud**: Supertonic 3 from Supertone (OpenRAIL-M, which forbids imitating a person without permission), in Spanish and English, with sherpa-onnx (Apache 2.0). They work without internet, and you can remove them there.
- **From your phone.** Connect it in **Settings → Chorastra** to ask from an Android phone and get the answer there, also with the app closed. It works with one or more computers. A phone asks and looks; tick **It directs agents and applies changes** to let it also send agents, review their changes and apply them. See [Chorastra on your phone](PHONE.md).
- **Send later.** Write the message, click the clock next to the send button, and choose a time or **When … renews**. The message waits in the chat, where you can send it now or cancel it, and the sidebar lists everything that is waiting. Chorastra must be open: a message that came due while it was closed goes out when you open it, for up to 24 hours. If the plan still has no quota at that time, the message keeps waiting for the next renewal. **With what … would lose** leaves it for the last day of the week of that plan: it goes out only if a quarter or more would be left over, one message at a time, and only while half of the 5 hour window stays free for you. If nothing is left over, it waits for the next week.
- **Audit.** In Chat, click **Audit** in the composer bar. Choose a single executor under **with** and another provider under **Auditor**; each model is chosen from a list (Codex and local models use their own). When you send, the auditor receives the solution and the context from the first call. If a paid provider is involved, the app asks for confirmation. If the audit fails, the solution remains in the chat.

## Plan, agent, and review

- **Plan.** Switch to **Plan**, write the goal, and send. Review the proposal in the **Plan** panel. When you want to start the steps, click **Approve and run**.
- **Agent.** Switch to **Agent**, choose the folder under **in …**, and write the task. In edit mode, the agent works in a copy. **Review changes** opens the **Changes** tab in the right panel. Each card starts collapsed with the number of added and removed lines. Expand it to see the green and red lines and select files or blocks. **Apply selection** requires confirmation. Close the panel with **×** or **Ctrl+B**.
- **It's a deal.** In **Agent**, open **with** and tick **Agree first on what counts as right**. Another model reads the task and writes between three and eight checks, each one a plain sentence with code behind it. Untick the ones that are wrong, look at the code if you want, and press **It's a deal**. The agent works in its copy knowing what has to be true, but not how it is checked, and then Chorastra runs the checks on your computer. If one fails, the agent tries once more. If it still fails, **Try with a better model** hands over what failed to one of your paid agents at its best, which corrects it in the same copy; you see the quota that each one has left, and nothing is spent until you accept. An agent can also say that a check is wrong: it is marked with its reason, and you decide. A failed check informs you and never blocks **Apply**. The checks are written in Python or JavaScript, so one of them has to be installed. Chorastra leaves out the ones that start programs, use the network or delete files, but this is a filter and not a sandbox: the code runs with your permissions, so look at it when the task or the folder is not yours. From the command line: `--checks-by <model>`, and later `chorastra approve-plan <task> --without-check 2` or `chorastra try-again <task> -p codex --effort high`.
- **Duel.** In **Agent**, open **with** and choose **Duel**, then two or three agents. Each one does the whole task in its own copy, so a duel spends quota on every one of them. The card compares tests, files, lines, tokens and time. With a test command set, Chorastra suggests the smallest change that passes. **Choose this one** records your choice and opens its changes; nothing reaches your folder until you apply them.
- **Proposed changes in chat.** Open the file summary in the turn, in **Threads**, or — if the chat does not have an agent copy — in **Changes**. Each file appears once. Its **Before** and **After** blocks are shown as diffs and share a total of added and removed lines. **Full file** indicates that the model delivered the entire content, without a previous version to compare against.
- **Codex as agent.** Open Chorastra (`chorastra app`, or create a Windows shortcut with `chorastra app --shortcut`) and choose **Codex** under **Agent**. Select **Edit** in settings if you want it to write to the copy; in the other modes it delivers a proposal. Choose Codex explicitly to use its quota.
- **Test.** Save the command as a JSON list and the timeout in **Settings → Project tests**. You can accept the unittest suggestion when it appears. Click **Test copy** in **Changes** before applying. After applying, click **Test real folder** in the turn or in the review. Open **Test output** to see the end of the run.
- **Agents in the same folder.** When two agents change the same files, the review of each one says whether both fit or whether they change the same lines. With a test command set, Chorastra also joins them in a temporary copy and tells you if the tests fail only when they are together. If your folder changed since an agent began, in other lines, **Apply** keeps both changes; in the same lines, that file is not touched. From the command line, `chorastra apply <task> --join --yes`.
- **Commit.** After applying, open **Commit**, edit the proposed message, and click **Review commit**. Review the branch, the files, and the tests before confirming. The commit stays local; Chorastra never pushes.
- **Direct work.** When the files a task needs fit in one message, Claude, Codex and Gemini answer with the whole plan or edit in a single call, which spends far fewer tokens than exploring the folder. If that is not enough, the turn explains why, and sending the task again uses the full agent. From the command line, `--full-agent` starts with it. Set `"agent_direct": false` in `config.json` to always use the full agent.
- **Permissions.** Open **Settings** (`Ctrl+,`). **Ask** asks for confirmation per step. **Read** allows inspection. **Edit** allows changes in the copy. **Plan** only prepares the proposal. There you can also change the orchestrator chain and the executors.

## Quotas, projects, and memory

- **Quotas.** Click the moons in the sidebar. While the app or the console is open, Chorastra reads Claude every minute and Codex and Antigravity every five, at zero tokens. **Check now** reads all three at once. The age under the windows of each plan tells when they were read, and a failed reading shows its reason. Set `quota_auto_s` in `config.json` to change the interval, or to `0` to turn automatic reading off.
- **Pace.** The mark on each bar shows where an even pace would be now. When a plan would run out well before it renews, the panel says when. For weekly quota it also says how much would expire unused. New chats show the same advice when it matters.
- **Claude.** Chorastra asks the official client with its own `/usage` command, which covers everything you spend on the plan, other devices included. If your version of Claude Code cannot answer it without spending tokens, Chorastra stops asking and Auto skips Claude until there is a recent figure: update Claude Code, turn on its [status line](#claude-code-status-line), or type the figure with **Update quota**.
- **Signed out or without a plan.** Chorastra asks each official client whether it is signed in, at zero tokens. A paid model without a session or a plan shows **signed out** or **no active plan**, and Auto, the orchestrator chain and the plan executors skip it. Your saved lists stay as they are, and the model is used again once its client reports it is ready. After a refusal for lack of a plan, Chorastra waits up to an hour before trying it again by itself; choose the model yourself to try it sooner.
- **Projects.** Use **New project…** in the sidebar. In **Project home** you can link a folder (with integrated `init` diagnosis), edit instructions, manage knowledge files, export or import a sanitized `.zip` bundle, and open **Where we are**.
- **From zero.** When the folder of a project is new, its page asks what you are going to make: a web page, Python, Node.js, Rust, data analysis, texts or something else. It then shows the first files and why each one is there. Leave out what you do not want and choose **Create**. What is already in the folder stays as it is, and no model is used.
- **Inside the folder.** In **Project home**, **Understand this folder** reads it on your computer: what it is, how it runs, where to start, and its areas as a small sky. Choose a star to see its files. With a local model each file also gets a description, once; it goes on while you work, and **stop** ends it. Files with private names are not read, and keys inside other files are taken out. **read again** lights up when something changed. The chats of the project can use the folder from the moment you link it, without choosing anything: the model is told which files there are, and receives the ones it asks for, images included, also while it works with another program.
- **Brief and notes.** **Where we are** lets you edit the project brief, view its versions, and update it with the local model. When a response proposes notes for the project, one line below it says how many. Open it to **Remember** or **Discard** each one, or all of them.

## Safety copies

While it is open, Chorastra copies your chats, memory, project instructions and knowledge files once a day, when something changed. Images and files attached to messages are saved too, once each, in `backups/attachments`, and stay there while a copy needs them. It keeps the last seven days and one copy a week for a month, in `backups/copies` inside its data folder. The copies stay on your computer and contain your chats, so treat them as private.

In **Settings → Chorastra → Safety copies** you can make one now or go back to an earlier one. Restoring copies the present state first, so you can return to it, and it waits until no model is working. Attached images and files that are gone come back with the copy. Agent copies and `config.json` are not part of it. From the command line: `chorastra backup`, `chorastra backup now` and `chorastra backup restore <copy> --yes`.

## Claude Code status line

`chorastra statusline claude` prints one line for Claude Code's status bar and saves the 5-hour and weekly quota that Claude Code reports, so **Quotas**, `chorastra models` and Auto see them without a call to Claude and without spending tokens:

```text
◉ Chorastra · Opus 4.7 · 5 h 66% left · week 88% left · context 22% used
```

Chorastra never edits Claude's settings, so you turn it on yourself:

1. [Install Chorastra](../README.md#quick-start), so that the `chorastra` command works from any folder.
2. Add this to your user settings file for Claude Code (`~/.claude/settings.json`; create the file if it does not exist, and keep any other keys it has):

   ```json
   {
     "statusLine": {
       "type": "command",
       "command": "chorastra statusline claude"
     }
   }
   ```

3. Restart Claude Code. The line appears after its first response. Claude Code includes the quota only for Claude.ai subscriptions, and may leave it out until a session's first response; until then the line shows just the model.

Good to know:

- It uses the language of the interface (`chorastra settings language en|es`). It respects `NO_COLOR`. Add `--plain` to the command for no color and ASCII symbols only: `chorastra statusline claude --plain`.
- A window that is missing or `null` is left out. Without any quota data the line still shows the model, and an unreadable input prints just `Chorastra`. It always exits with code 0, so it never breaks Claude Code's bar.
- It reads only what Claude Code sends on standard input and writes only to Chorastra's own database. It never opens Claude's settings or credentials. An unchanged reading is stored again at most every two minutes.
- It answers in about 70 ms on the development machine, because it does not load the rest of the command-line interface.
- Try it by hand without touching your quota data: `'{"model":{"display_name":"Test"}}' | chorastra statusline claude` (PowerShell).

## Shortcuts

| Keys | Action |
|---|---|
| **Alt+N** | **New chat** |
| **Alt+T** | **Today** |
| **↑** | In an empty message, bring back the last one |
| **Ctrl+Shift+F** | **Search chats** |
| **Ctrl+K** | **Action palette** |
| **Ctrl+B** | Open or close the panel |
| **Ctrl+,** | **Settings** |
| **Enter** / **Shift+Enter** | Send / insert a line break |
| **Esc** | Close a menu or cancel message editing |
