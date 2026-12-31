# Chorastra on your phone

An Android app to ask from wherever you are and get the answer on your phone. Your computer does the work, with the models and the plans
that it already has; the files and the history stay there. If you use more than one, at home and at work, the app knows them all and keeps
their chats apart.

## Connect a computer

1. In the window of the computer, open **Settings → Chorastra → From your phone** and press **Connect a phone**. If Windows asks whether
   to let Chorastra through, private networks are enough.
2. In the app, press **Connect a computer** and point the camera at the code. It serves for one phone and for three minutes.
3. Choose what you call that computer. For another one, press **+** and do the same there.

The app opens with the last computer you used. To go to another one, touch its name at the top; there you also change a name or remove a
computer. To stop a phone from calling, press **Remove** beside it on the computer.

The computer has to be on, with Chorastra open; it can stay beside the clock. The phone has to be in the same network. From anywhere else
it works through a private network such as [Tailscale](https://tailscale.com) on both devices. On a computer that is not yours, ask
whoever runs it before you connect a phone.

## What it can do

- Ask as soon as it opens, in a new chat or in one that you had. Choose who answers, or leave it to Chorastra, and stop an answer.
- Get the answer in a notice, also with the app closed, and reply from that notice.
- Get the answer of what you asked at the computer, when it was still at work the last time you looked at the app.
- See your chats, what works now, what waits for you and what is left of each plan.
- The rules of the computer apply: the plans that are off, the limits on spending and the data that stays on it.

It cannot read files, change settings, start agents or run programs. A chat of a project can be started once that project has one; new
projects are made at the computer. There is no server that could wake the phone up, so while an answer is on its way the app stays
connected, with a quiet notice that says so, and then it ends.

## How it is protected

- Nothing listens until you connect a phone, and nothing listens again once you remove the last one.
- The computer only hears addresses of private networks and of Tailscale. It never opens a way in from the internet, and there is no
  server in between.
- The code on the screen holds a secret of 128 bits that is used once. With it the phone gets a key of 256 bits of its own.
- Every connection makes new X25519 keys and mixes them with the key of the phone. What is said goes with AES-256-GCM, with a key for each
  direction. A recording is of no use even to somebody who takes the key later.
- Whoever does not have a key gets no answer, not even that this is Chorastra.
- On the lock screen a notice only says that there is an answer. To read it or to reply, the phone has to be unlocked.
- Windows keeps the keys closed for your user (DPAPI), and the phone closes them with a key of its Keystore. The app is not part of the
  backups of the phone.

If you lose the phone, remove it on each computer. The code is in [`native/src/channel.rs`](../native/src/channel.rs) and
[`native/src/phone.rs`](../native/src/phone.rs). It has tests, and nobody outside the project has reviewed it yet.

## Build it

It needs Android 13 or later on the phone, and a JDK 17 and the Android SDK on the computer. It uses no libraries.

```
python packaging/android/build.py
```

That leaves `dist/Chorastra.apk`. Copy it to the phone and open it there; Android asks for permission to install apps from that place.
