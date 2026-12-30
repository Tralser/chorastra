# A native window, to try it

A first screen of Chorastra without a page, a browser or a server: it draws its own pixels with
[egui](https://github.com/emilk/egui) and works on the data folder with the program's own code. It shows the chats, the score
and the conversation, sends questions, and writes each answer as it arrives.

```
cd native
cargo run --release
```

Enter sends, and Shift+Enter starts a new line. Below the message is everyone who can answer, with a moon for what is left of
each quota: choose one, leave it to Auto, or press Council to ask several at once. A question goes on by itself, also when
the window closes. `+` starts a chat in a project, and Ctrl+N in the open one.

Press a note to go to its turn, and again to follow the end of the chat. Ctrl+K searches the chats, and Ctrl with the up and
down arrows goes from one to another. The three circles at the bottom are the skies.

One test sends a question to the simulated model, and needs a built program:

```
CHORASTRA_TEST_COMMAND=../rust/target/release/chorastra cargo test -- --ignored
```
