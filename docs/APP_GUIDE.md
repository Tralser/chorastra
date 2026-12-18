# Synodia App Quick Guide

From a clone of the repository, run `python -m synodia app` (or install locally with `pip install .` and run `synodia app`). On systems without Microsoft Edge, run `python -m synodia ui --open` to open Synodia in your browser. You can switch between English and Spanish in **Settings → Models** or via `python -m synodia settings language en|es`.

The sidebar brings together projects and chats. Each project has its own brief, instructions, and memory shared across its chats.

## Chat, council, and audit

- **Chat.** Open a project, click **New chat** (Chat nuevo), choose a model under **with** (con), and send. You can attach files or images. Open **Context** (Contexto) before sending to see which layers Synodia prepares and how much each one takes.
- **Council.** Under **with** (con), select multiple models. You will receive independent responses. Mark **Best response** (Es la mejor) on the response you prefer. To compare or synthesize afterward, open the corresponding action with **Ctrl+K**.
- **Audit.** In Chat, click **Audit** (Auditar) in the composer bar. Choose a single executor under **with** (con) and another provider under **Auditor** (Auditor); each model is chosen from a list (Codex and local models use their own). When sending, the auditor receives the solution and the context from the first call. If a paid provider is involved, the app asks for confirmation. If the audit fails, the solution remains in the chat.

## Plan, agent, and review

- **Plan.** Switch to **Plan** (Plan), write the goal, and send. Review the proposal in the **Plan** (Plan) panel. When you want to start the steps, click **Approve and run** (Aprobar y ejecutar).
- **Agent.** Switch to **Agent** (Agente), choose the folder under **in …** (en …), and write the task. In edit mode, the agent works in a copy. **Review changes** (Revisar cambios) opens the **Changes** (Cambios) tab in the right panel. Each card starts collapsed with the number of added and removed lines. Expand it to see the green and red lines and select files or hunks. **Apply selection** (Aplicar selección) requires confirmation. Close the panel with **×** or **Ctrl+B**.
- **Proposed changes in chat.** Open the file summary in the turn, in **Threads** (Hilos), or, if the chat does not have an agent copy, in **Changes** (Cambios). Each file appears once. Its **Before** (Antes) and **After** (Después) blocks are shown as diffs and share a total of added and removed lines. **Full file** (Archivo completo) indicates that the model delivered the entire content, without a previous version to compare against.
- **Codex as agent.** Open Synodia from its shortcut (or `python -m synodia app`) and choose **Codex** under **Agent** (Agente). Select **Edit** (Edición) in settings if you want it to write to the copy. In the other modes it delivers a proposal. Choose Codex explicitly to use its quota.
- **Test.** Save the command as a JSON list and the timeout in **Settings → Project tests** (Ajustes → Pruebas del proyecto). You can accept the unittest suggestion when it appears. Click **Test copy** (Probar copia) in **Changes** (Cambios) before applying. After applying, click **Test real folder** (Probar carpeta real) in the turn or in the review. Open **Test output** (Salida de las pruebas) to see the end of the run.
- **Commit.** After applying, open **Commit** (Commit), edit the proposed message, and click **Review commit** (Revisar commit). Review the branch, the files, and the tests before confirming. The commit stays in your local repository.
- **Restart.** If you applied Python changes to Synodia itself, click **Restart** (Reiniciar) in the review. The app tests the real folder and reloads in the same window. If tests fail, you can review their output or confirm **Restart anyway** (Reiniciar de todos modos). To use the supervisor for the first time, reopen Synodia from its shortcut.
- **Permissions.** Open project **Settings** (Ajustes). **Ask** (Preguntar) asks for confirmation per step. **Read** (Lectura) allows inspection. **Edit** (Edición) allows changes in the copy. **Plan** (Plan) only prepares the proposal. There you can also change the orchestrator chain and the executors.

## Quotas, projects, and memory

- **Quotas.** Click the dials in the sidebar. **Read now** (Leer ahora) queries Codex and Antigravity. The age next to the percentage indicates when it was observed.
- **Claude.** Check the figure in **Claude → Settings → Usage**, then click **Update quota** (Corregir cuota) in Synodia. The form asks for the remaining percentage, the window, and, if you know it, the reset date. Auto skips Claude while its quota is unconfirmed. To have Claude Code keep that figure current by itself, turn on its [status line](#claude-code-status-line).
- **Projects.** Use **New project…** (Proyecto nuevo…) in the sidebar. In **Project** (Proyecto) you can change the instructions, review the added knowledge, and open **Where we are** (Dónde estamos).
- **Brief and notes.** **Where we are** (Dónde estamos) lets you edit the project brief, view its versions, and update it with the local model. When a response proposes saving something, use **Remember** (Recordar) or **Discard** (Descartar) below that response.

## Claude Code status line

`synodia statusline claude` prints one line for Claude Code's status bar and saves the 5-hour and weekly quota that Claude Code reports, so **Quotas**, `synodia models` and Auto see them without a call to Claude and without spending tokens:

```text
◉ Synodia · Opus 4.7 · 5 h 66% left · week 88% left · context 22% used
```

Synodia never edits Claude's settings, so you turn it on yourself:

1. Install the command so it works from any folder. Use an editable install, so the status line and the app share the same data folder: run `pip install -e .` in your clone of the repository.
2. Add this to your user settings file for Claude Code (`~/.claude/settings.json`; create the file if it does not exist, and keep any other keys it has):

   ```json
   {
     "statusLine": {
       "type": "command",
       "command": "synodia statusline claude"
     }
   }
   ```

3. Restart Claude Code. The line appears after its first response. Claude Code includes the quota only for Claude.ai subscriptions, and may leave it out until a session's first response; until then the line shows just the model.

Good to know:

- It uses the language of the interface (`synodia settings language en|es`). It respects `NO_COLOR`. Add `--plain` to the command for no color and ASCII symbols only: `synodia statusline claude --plain`.
- A window that is missing or `null` is left out. Without any quota data the line still shows the model, and an unreadable input prints just `Synodia`. It always exits with code 0, so it never breaks Claude Code's bar.
- It reads only what Claude Code sends on standard input and writes only to Synodia's own database. It never opens Claude's settings or credentials. An unchanged reading is stored again at most every two minutes.
- It answers in about 70 ms on the development machine, because it does not load the rest of the command-line interface.
- Try it by hand without touching your quota data: `'{"model":{"display_name":"Test"}}' | synodia statusline claude` (PowerShell).

## Shortcuts

| Keys | Action |
|---|---|
| **Alt+N** | **New chat** (Chat nuevo) |
| **Ctrl+Shift+F** | **Search chats** (Buscar en chats) |
| **Ctrl+K** | **Action palette** (Paleta de acciones) |
| **Ctrl+B** | Open or close the panel |
| **Ctrl+,** | **Project settings** (Ajustes del proyecto) |
| **Enter** / **Shift+Enter** | Send / insert a line break |
| **Esc** | Close a menu or cancel message editing |
