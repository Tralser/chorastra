# Chorastra on your phone

An Android app to ask from wherever you are and get the answer on your phone. Your computer does the work, with the models and the plans
that it already has; the files and the history stay there. If you use more than one, at home and at work, the app knows them all and keeps
their chats apart.

<p align="center">
  <img src="assets/phone.png" alt="Four pages of the Android app: Ask, with the quotas as moons on a musical staff; a chat; Today, with what waits for the user; and Quotas (example data)." width="100%">
</p>

## Connect a computer

1. In the window of the computer, open **Settings → Chorastra → From your phone** and press **Connect a phone**. If Windows asks whether
   to let Chorastra through, private networks are enough.
2. In the app, press **Connect a computer** and point the camera at the code. It serves for one phone and for three minutes.
3. Choose what you call that computer. For another one, press **+** and do the same there.

The app opens with the last computer you used. To go to another one, press the three dots at the top; there you also change a name or
remove a computer. To stop a phone from calling, press **Remove** beside it on the computer.

The computer has to be on, with Chorastra open; it can stay beside the clock. The phone has to be in the same network. From anywhere else
it works through a private network such as [Tailscale](https://tailscale.com) on both devices. On a computer that is not yours, ask
whoever runs it before you connect a phone.

## What it can do

- Ask as soon as it opens, in a new chat or in one that you had. Choose who answers, or leave it to Chorastra, and stop an answer.
- Ask several at once in a council, or for a plan in steps. Send a message later, at an hour or when a quota comes back.
- Send a picture of the phone or a photo that you take then. From another app, share a text or an image, or select some words, and
  ask about it. The pictures stay in the chat; press one to see it whole.
- Let the answer use a program of the computer that its project already has, such as Roblox Studio: it is under **+**. One that can
  change things needs the leave below.
- Get the answer in a notice, also with the app closed, and reply from that notice.
- Get the answer of what you asked at the computer, when it was still at work the last time you looked at the app.
- Find a chat by any word said in it, pin it, rename it, put it away, or bring one from Codex or Claude Code.
- See Today, with what works now, what waits for you and who answered in two weeks, and the quota of each plan with its pace.
- Read what Chorastra checked in an answer, have it read aloud, share it, say whether it was right, or ask another AI to check it.
- Listen to a chat as music, and choose the sky: Cyanotype, Daylight, Brass or the one of the phone.
- Keep the moons on the home screen, in a widget that has no word of any chat.
- The rules of the computer apply: the plans that are off, the limits on spending and the data that stays on it.

### With your leave

A phone that you connect can ask and look. To direct agents from it, tick **It directs agents and applies changes** beside that phone in
**Settings → Chorastra → From your phone**. Then it can also:

- Send an agent to the folder that its project already has, and agree before on what is right.
- Let an answer change things in a program of the computer, if you allowed that in **Project → Connections**.
- Approve the plan of an agent, or run the steps of a plan.
- Read each change line by line, with the tests and with what clashes with another agent, and then test, apply, discard or undo it.

Before it applies or undoes changes, the phone asks for your fingerprint or its PIN, if it has one. Folders are chosen only at the
computer.

It cannot open other files, change settings or type commands. A chat of a project can be started once that project has one; new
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
- Each phone has its own leave to direct agents, off until you give it, and the computer checks it every time.
- A message of a phone holds 3 MB at most, and 4 KB until the phone has shown its key.
- On the lock screen a notice only says that there is an answer. To read it or to reply, the phone has to be unlocked.
- Windows keeps the keys closed for your user (DPAPI), and the phone closes them with a key of its Keystore. The app is not part of the
  backups of the phone.

If you lose the phone, remove it on each computer. The code is in [`native/src/channel.rs`](../native/src/channel.rs),
[`native/src/phone.rs`](../native/src/phone.rs) and [`native/src/afar.rs`](../native/src/afar.rs). It has tests, and nobody outside the project has reviewed it yet.

## Build it

It needs Android 13 or later on the phone, and a JDK 17 and the Android SDK on the computer. It uses no libraries.

```
python packaging/android/build.py
```

That leaves `dist/Chorastra.apk`. Copy it to the phone and open it there; Android asks for permission to install apps from that place.
