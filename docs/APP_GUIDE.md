# Synodia App Quick Guide

From the repository, open `synodia app`. The sidebar brings together projects and chats. Each project has its own card, instructions, and memory shared across its chats.

## Chat, council, and audit

- **Chat.** Open a project, click **Chat nuevo** (New chat), choose a model under **con** (with), and send. You can attach files or images. Open **Contexto** (Context) before sending to see which layers Synodia prepares and how much each one takes.
- **Council.** Under **con** (with), select multiple models. You will receive independent responses. Mark **Es la mejor** (Best response) on the response you prefer. To compare or synthesize afterward, open the corresponding action with **Ctrl+K**.
- **Audit.** In Chat, click **Auditar** (Audit) in the composer bar. Choose a single executor under **con** (with) and another provider under **Auditor** (Auditor); each model is chosen from a list (Codex and local models use their own). When sending, the auditor receives the solution and the context from the first call. If a paid provider is involved, the app asks for confirmation. If the audit fails, the solution remains in the chat.

## Plan, agent, and review

- **Plan.** Switch to **Plan** (Plan), write the goal, and send. Review the proposal in the **Plan** (Plan) panel. When you want to start the steps, click **Aprobar y ejecutar** (Approve and run).
- **Agent.** Switch to **Agente** (Agent), choose the folder under **en …** (in …), and write the task. In edit mode, the agent works in a copy. **Revisar cambios** (Review changes) opens the **Cambios** (Changes) tab in the right panel. Each card starts collapsed with the number of added and removed lines. Expand it to see the green and red lines and select files or hunks. **Aplicar selección** (Apply selection) requires confirmation. Close the panel with **×** or **Ctrl+B**.
- **Proposed changes in chat.** Open the file summary in the turn, in **Hilos** (Threads), or, if the chat does not have an agent copy, in **Cambios** (Changes). Each file appears once. Its **Antes** (Before) and **Después** (After) blocks are shown as diffs and share a total of added and removed lines. **Archivo completo** (Full file) indicates that the model delivered the entire content, without a previous version to compare against.
- **Codex as agent.** Open it from the Synodia shortcut and choose **Codex** under **Agente** (Agent). Select **Edición** (Edit) in settings if you want it to write to the copy. In the other modes it delivers a proposal. Choose Codex explicitly to use its quota.
- **Test.** Save the command as a JSON list and the timeout in **Ajustes → Pruebas del proyecto** (Settings → Project tests). You can accept the unittest suggestion when it appears. Click **Probar copia** (Test copy) in **Cambios** (Changes) before applying. After applying, click **Probar carpeta real** (Test real folder) in the turn or in the review. Open **Salida de las pruebas** (Test output) to see the end of the run.
- **Commit.** After applying, open **Commit** (Commit), edit the proposed message, and click **Revisar commit** (Review commit). Review the branch, the files, and the tests before confirming. The commit stays in your local repository.
- **Restart.** If you applied Python changes to Synodia itself, click **Reiniciar** (Restart) in the review. The app tests the real folder and reloads in the same window. If tests fail, you can review their output or confirm **Reiniciar de todos modos** (Restart anyway). To use the supervisor for the first time, reopen Synodia from its shortcut.
- **Permissions.** Open project **Ajustes** (Settings). **Preguntar** (Ask) asks for confirmation per step. **Lectura** (Read) allows inspection. **Edición** (Edit) allows changes in the copy. **Plan** (Plan) only prepares the proposal. There you can also change the orchestrator chain and the executors.

## Quotas, projects, and memory

- **Quotas.** Click the dials in the sidebar. **Leer ahora** (Read now) queries Codex and Antigravity. The age next to the percentage indicates when it was observed.
- **Claude.** Check the figure in **Claude → Ajustes → Uso** (Claude → Settings → Usage), then click **Corregir cuota** (Correct quota) in Synodia. The form asks for the **restante** (remaining) percentage, the window, and, if you know it, the reset date. Auto skips Claude while its quota is unconfirmed.
- **Projects.** Use **Proyecto nuevo…** (New project…) in the sidebar. In **Proyecto** (Project) you can change the instructions, review the added knowledge, and open **Dónde estamos** (Where we are).
- **Card and notes.** **Dónde estamos** (Where we are) lets you edit the card, view its versions, and update it with the local model. When a response proposes saving something, use **Recordar** (Remember) or **Descartar** (Discard) below that response.

## Shortcuts

| Keys | Action |
|---|---|
| **Alt+N** | **Chat nuevo** (New chat) |
| **Ctrl+Shift+F** | **Buscar en chats** (Search in chats) |
| **Ctrl+K** | **Paleta de acciones** (Action palette) |
| **Ctrl+B** | Open or close the panel |
| **Ctrl+,** | **Ajustes del proyecto** (Project settings) |
| **Enter** / **Shift+Enter** | Send / insert a line break |
| **Esc** | Close a menu or cancel message editing |
