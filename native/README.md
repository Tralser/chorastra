# The native window

The window that `chorastra app` opens on Windows, without a page or a server: it draws its own pixels with
[egui](https://github.com/emilk/egui) and works on the data folder with the program's own code. It shows the chats, the score
and the conversation, sends questions, and writes each answer as it arrives.

```
cd native
cargo run --release
```

`chorastra app` finds `chorastra-native` in the folder of `chorastra`, where `cargo install` and the installer leave both.

An empty chat offers six ways to begin: a question, several opinions, an answer that somebody else checks, a plan, an agent
that changes files in a copy, or several agents that compete. Enter sends, and Shift+Enter starts a new line. Below the
message, a menu holds the ways to work, Chat, Council, Audit, Plan and Agent, each with when it is worth it. Beside it,
another holds everyone who can answer, with a moon for what is left of each quota: choose one or leave it to Auto. With one chosen, pick also its model, and with a paid one
how much it thinks. A question goes on by itself, also when the window closes. New chat, or Alt+N, starts one in the open
project. What you were writing is still there the next time you open the window.

Before a message goes, Context shows all that goes with it, what it takes and what it costs, and lets you leave parts out. A
long chat can be summed up, and the summary goes in the place of its first turns. With `@` the message names files, changes
or the map of a project.

Attach files and images with the button, by dropping them on the window, or by pasting a screenshot. Choose a folder, and an
agent works in a copy of it: it proposes what to do and waits for your approval, or edits the copy at once. Then review its
changes, block by block. Nothing reaches the folder until you apply it, and what was applied can be undone. Run the tests of
the project on the copy or on the folder, and commit to Git only what the agent changed. The buttons that choose files and
folders, and pasting images, are only on Windows; dropping them works everywhere.

A link in an answer opens in the Web panel, beside the chat. It has back, forward, reload and an address bar, which takes an
address, a local one such as `localhost:3000`, or words to look for. Its pages keep their own profile inside the data folder,
apart from the browser of the user, and cannot open files of the computer. It uses the WebView2 of Windows; on other systems a
link opens in the usual browser.

The clock beside Send keeps a message for later, or until the quota of whoever you chose starts again. It waits in its chat,
where it can go at once or not at all. It leaves while the window is open; if the window was closed at that time, it leaves
the next time you open it. A question that you ask often can be a template, with fields such as `{{plant}}` to fill in.

With Plan, whoever you choose proposes the steps and who does each one. Change them, leave some out, and approve: until then
nothing runs. A step that failed can be tried again without repeating the others. Say whether an answer was helpful, and Auto
will choose better.

Have an answer reviewed by somebody else, who does not know who wrote it, and prepare the correction with one press. Several
answers can also be put together. Edit a message that was sent, or go on from any question in another chat: both open a new
chat, and the first one stays as it is.

The first page of a project says where it stands, lists its chats and has room to begin the next one. Settings chooses who
makes its plans and who does the steps, what agents may do, and from how many tokens to ask first. Its instructions, the files that it knows, its templates and its notes
are there too, with what the models propose to remember, and the chats that were archived or thrown away. So is the command
that tests the project, and whether the plans that you pay for may be used at all. The menu of a chat, also with the right
button, renames it, pins it or puts it away.

In the score each voice is a line: whoever orchestrates is above, and beside each name is what it is doing. Press a note to go
to its turn, a name to read all that one did, and the clef to see the whole chat. The score can be heard and folded, and the
name of the orchestrator changes it. The files and changes that an answer proposes are apart from its text, closed until you
want to read them.

Today gathers what waits for you in every project. The moons beside the chats open what is left of each plan and what was spent.
The same Settings page has the language, the models, the notices, the copies of your data and the health of the program.

Ctrl+K opens every command, F1 the keys, Ctrl+Shift+F searches the chats, and Ctrl with the up and down arrows goes from one to
another. The half circle beside Settings chooses one of the three skies.

Some tests send something to a simulated model, and need a built program and Git:

```
CHORASTRA_TEST_COMMAND=../rust/target/release/chorastra cargo test -- --ignored
```
