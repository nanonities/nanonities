# Remote access from the phone

Status: active        (idea | active | done | dropped)
Topics: n8s

Goal: follow, answer and start chats from a phone, encrypted end to end,
while the laptop does all the work.
Done when: a published app does this over mobile data, and gets a
notification when a chat needs an answer.

What is decided is in the n8s topic's file, open point 26. This file holds
what is left to do. Each part is meant for one chat, or for a talk first
where it says so; the chat that finishes a part ticks it here.

## How it fits together

- **Worker**: `n8s worker`, on the laptop, inside the n8s binary. The code,
  the logins and the harnesses stay there. `.nanonities/` stays the only
  truth.
- **App**: the remote control, in Flutter, in `app/`. It holds its pairing
  key, but no repository and no API keys.
- **Relay**: a small server, in `relay/`. Worker and app both connect out to
  it, so a home router is no obstacle. It passes on messages it cannot read.
- The terminal n8s stays as it is, and works without a worker.

The user needs n8s, tmux and a harness on the laptop, as today, and the app
on the phone, paired once by QR code.

## Release 1: works on the home network

- [ ] 1. **Timed work out of the sidebar.** What its loop starts when due
  (splits, shifts, handoffs, builds, budget relays) and ends when idle
  (`src/ui/sidebar/run.rs`) moves to code that also runs without the window.
  Check: with the workspace closed, a due shift still happens; with sidebar
  and worker both running, a lock lets only one act.
- [ ] 2. **The messages between worker and app.** Talk first. JSON over
  WebSocket: a snapshot, then numbered events. Commands: list, read, start,
  send, answer a permission, stop, close, reopen. Each command has an id, so
  one sent twice runs once. A version number, and room for the terminal
  screens of release 4. Check: written down, with types in Rust and tests
  for resuming and for repeated commands.
- [ ] 3. **`n8s worker`** (after 1, 2). Serves these messages for all
  projects on the laptop, on `localhost` only by default. Check: a test
  client lists chats, sends a line, reads the reply and answers a
  permission, with no n8s window open.
- [ ] 4. **Pairing and encryption** (after 3). A QR code shown by the laptop;
  the Noise protocol through an existing Rust library, never cryptography of
  our own; one key per phone, listed and revocable on the laptop. Listening
  on the home network is turned on by the user. Auto-yes from a phone is off
  by default. Check: an unpaired or revoked key is refused, and a captured
  connection shows no text.
- [ ] 5. **App: connect and read** (after 4). Pairing by camera, list of
  chats, timeline with Markdown. The encryption is the worker's Rust code,
  not a second copy. Check: on a real phone, a running reply is followed
  live.
- [ ] 6. **App: act** (after 5). Prompt, new chat, permission buttons, stop,
  close, reopen. Check: a chat is started, answered and closed from the phone
  alone.

## Release 2: works from anywhere

- [ ] 7. **Relay server** (after 4). Matches a paired phone and laptop and
  passes on encrypted messages. No accounts, no message history. Its address
  is a setting: ours by default, or the user's own. Check: worker and app
  talk through it from two networks, and its logs and memory hold no text.
- [ ] 8. **Reconnecting** (after 6, 7). Lost signal, a changed network, a
  restarted relay, worker or app. Check: a test cuts the connection at every
  step; no event is lost and no command runs twice.
- [ ] 9. **Keeping the laptop awake** during a turn, against idle sleep. A
  closed lid usually still sleeps; the app then says "laptop unreachable
  since ...". Check: a long turn ends on a laptop left alone.
- [ ] 10. **Hosting our relay** (after 7). Server, updates, monitoring,
  limits against abuse, connection logs deleted after a few days, and a page
  on running your own. Check: a second relay is set up from that page alone.

## Release 3: ready for other users

- [ ] 11. **Notifications** (after 8). "A chat needs an answer" and "a chat
  finished", through Apple's and Google's push services, always with generic
  text. Talk first: how someone's own relay sends them, since push keys
  belong to the published app. Check: it arrives with the app closed.
- [ ] 12. **iPhone build** (after 6). Needs a Mac, own or rented. Check: the
  checks of parts 5, 6 and 11 pass on an iPhone.
- [ ] 13. **Outside security review** (after 8, 11) of pairing, encryption,
  worker and relay, and its findings fixed. Nobody else uses remote access
  before this: a mistake there gives someone control of a laptop.
- [ ] 14. **Privacy notice.** Half a page: we cannot read messages; the relay
  sees IP addresses, a random id for each pair, and the time and size of
  messages; how long that is kept. The app says "free for now".
- [ ] 15. **App stores and setup guide** (after 11 to 14). Check: someone who
  never saw n8s pairs a phone from the guide alone.

## Release 4: the harnesses' own screens

For chats with `headless = false`, with any harness and nothing new on the
laptop. Only sessions started from n8s: one started in a normal terminal is
closed there and resumed in n8s.

- [ ] 16. **Worker: tmux screens** (after 8). Reads a chat's pane, sends it
  on, and types what comes back. Check: claude's own screen is used through
  the test client.
- [ ] 17. **App: a terminal** (after 16). Zoom, and keys for Esc, Tab, Ctrl
  and the arrows. The pane is not made narrower for the phone, as that would
  change it on the laptop too. Check: a permission is answered on claude's
  own screen from the phone.

## Later, not promised

- Several laptops in one app.
- Desktop and browser versions.
- Grok and cursor as chats that n8s draws itself. Until then they work from
  the phone only through release 4.

## Open

- Is the maintainer's phone an iPhone? If so, part 12 moves to release 1.
- Where our relay runs, and what it costs each month.
- Who does the security review, and what it costs.
- How many days connection logs are kept.
- Store costs, as known in 2026-12, to check again: Google $25 once, Apple
  $99 a year.
