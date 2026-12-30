# A native window, to try it

A first screen of Chorastra without a page, a browser or a server: it draws its own pixels with
[egui](https://github.com/emilk/egui) and reads the data folder with the program's own code. It shows the chats, the score
and the conversation, follows them while a model works, and changes nothing.

```
cd native
cargo run --release
```

Press a note to go to its turn, and again to follow the end of the chat. Ctrl+K searches the chats, and Ctrl with the up and
down arrows goes from one to another. The three circles at the bottom are the skies.
