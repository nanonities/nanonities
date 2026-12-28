# nanonities — for talks

What a chat of kind `talk` needs besides the root `AGENTS.md`, moved out of
it on 2026-12-25 (nitty 154). The marks **Decided**, **Proposed** and
**Earlier draft** mean what the root says. A section or point named here
without a file is in this file, in the root, or in the n8s topic's file,
`nanonities/topics/n8s/AGENTS.md`.

## Why

Long interactive sessions cost the most. Almost all of their tokens are
cache reads, because every request re-reads the whole context. So cost
grows with the number of requests times the context size. Short sessions
with one subject each attack the context size. Today the split is manual:
notice the new subject, ask for a handoff, clear, paste.

## The model (decided)

1. Each nitty is an independent session of its own harness and lives on
   its own. Nitties are isolated: no context flows between them, or the
   sessions would grow long again.
2. The tree is only graphical (2026-12-25, nitty 190): a parent decides
   what is shown above a chat, never what the chat knows. A child goes on
   with its parent's topic; siblings are different continuations of the
   same parent. A chat knows only the shared files, its seed, and the
   conversations n8s points it to (n8s topic, Subject shift, "The tree").
   A parent may close while its children are still open.
3. A seed is self-contained: someone with no history can act on it. It
   either points to where the knowledge is written ("open point 1 in
   `AGENTS.md`") or carries the needed information inline. Writing to a
   file is not needed for every new nitty.
4. Sessions run in parallel, as several terminal columns do today: a
   proof of concept building in one, a brainstorm in another, a
   benchmark in a third. One session at a time is not acceptable.
5. A nitty receives nothing through its place in the tree (point 2).
   Decided (2026-12-24, nitty 98): it gets a summary of the chats its line
   was typed in, and may read their conversations when a line refers back
   to them (n8s topic, The composer, point 19).
6. The aim, seen from the user: something that looks like one terminal
   standing still, while underneath it moves to a new nitty at each new
   subject, each time with a small context.
7. How isolated nitties still evolve together: see "Shared knowledge".

## Shared knowledge

How isolated nitties still evolve together (open point 1).

Point 1 is in the root `AGENTS.md`.

Proposed:

2. The tree holds the flow of thought; files hold the state. A decision
   that others need is written into a shared file as soon as the
   maintainer confirms it, not when the nitty closes.

Decided (2026-12-22, nitty 25; built in nitty 24, `src/store/notice.rs`):

3. Notice to a running session. A nitty watches the root `AGENTS.md`,
   its topic's file and its kind's files, never another chat's (built).
   `seen.json` in the nitty's folder keeps each file's text as the
   session last saw it, recorded when the session starts. When a line
   goes through to the session, the hook adds a note after it, starting
   with `[n8s notice]`, holding the diff; each change is noted once.
   claude: extra context from the `UserPromptSubmit` hook; pi: the
   `input` hook appends it to the line. No git, no LLM; nothing is sent
   while the user is not writing, and the note goes at the end of the
   context, so the cache stays valid. Over 40 changed lines in a file
   (a starting value, not a measurement), the note lists the changed
   sections and asks the session to reread them.
4. The same note on reopen or resume, added to the message sent, so it
   covers the time the nitty was closed or ended.
   Built (nitty 58): a chat's own edit of
   a watched file does not come back as a notice; what others changed in
   it still does. An edit that cannot be placed for certain is noted, as
   are edits through shell commands and by subagents. Reopened or
   resumed without a message, the notice waits for the next line.
5. (Replaced on 2026-12-25, nitty 190: an `AGENTS.md` in each nitty's
   folder, read by the chats below it. The levels are now those of point
   8.) Still decided: each level's `AGENTS.md` is
   written by the nitty that made the decision, at the level the
   decision affects, after the maintainer confirms it: a project-wide
   decision goes straight into the root `AGENTS.md`; a decision that
   matters only inside one topic goes into that topic's file and
   stays there, in its history, when the topic closes. Nothing is
   moved up later, so no promoter is needed.
6. Built (nitty 58, `src/store/note.rs`):
   `n8s note <chat> <text>` queues a message for one chat. The hook adds
   it once after the chat's next line, marked `[n8s note]`, after the
   notice and in the order queued. Nothing is sent while the user is not
   writing.

Decided (2026-12-22, nitties 30 and 31):

7. No links between `AGENTS.md` files ("see also"): which files a
   nitty reads would then depend on similarity at run time, and the set
   would grow, as a long context does. The topic's file does the
   connecting: a topic groups similar nitties (composer point 6), so
   its file holds what they share. A topic is a group, not a nitty
   folder. Decided (2026-12-22, nitty 32): its file is tracked by git,
   at `nanonities/topics/<name>/AGENTS.md` from the repository's root,
   not under `.nanonities/`, which git ignores: shared decisions keep
   their history. Decided (2026-12-22, nitty 33): `topics.toml` moves
   there too, to `nanonities/topics/topics.toml`, so a fresh clone
   knows which topic each id is; the grouping is a shared decision.
   Built (nitty 34): the first message lists the topic's file when it
   exists, the notice watches it, and `topics.toml` moved (an old
   `.nanonities/channels.toml` is moved on first load; so is the
   old `nanonities/channels/` folder).
   Changed (2026-12-25, nitty 165; built in nitty 166): a shared
   topic's id is its folder's name, and `topics.toml` left git for
   `.nanonities/` (n8s topic, Storage).
8. Two levels: the root holds project-wide decisions, the topic's
   file holds one topic's decisions. A decision goes into
   the narrowest file that already exists and covers it; no file is
   created just because a nitty decided something. A nitty reads the
   root and its topic's file, never its parents' (nitty 190; not built
   yet: the first message still lists the parents' files that exist).
9. The root is split once, as an exception to point 5's "nothing is
   moved later": a short project file (the model, terms, working rules)
   and the n8s topic's file (how n8s is built: milestones, the state of
   the code, checked flags). Decided (2026-12-22, nitty 33): the order
   is a) build point 7 (the first message and the notice point to the
   topic's file, `topics.toml` moved), then b) split right away,
   without waiting for a second topic, and rename topic 1 to `n8s`
   (`n8s topic rename`). Done (nitty 34): the root keeps the model,
   terms, shared knowledge, name and repository, working rules and open
   points 1, 20, 21; everything else moved to
   `nanonities/topics/n8s/AGENTS.md`.
   Split again (2026-12-25, nitty 154; n8s topic, Closing 18): the root
   keeps the terms, point 1 and the working rules for every chat; the
   rest of what it held is in this file.

## Name and repository (earlier draft)

- `nanonities` ("nano entities"), binary `n8s`. Free on crates.io and
  GitHub on 2026-12-21. `nanonetes` was dropped: an organization already
  holds it on GitHub.
- Decided (2026-12-25, nitty 161): the code's final home is
  `github.com/nanonities/nanonities`, in the organization the maintainer
  holds. It replaces `humanetes-com/nanonities` of the earlier draft, so
  the organization no longer needs a profile README that points elsewhere.
- Decided (2026-12-25, nitty 168): the licence is MIT OR Apache-2.0, as
  in `Cargo.toml`: both, the user picks one. The licence files are
  written in step 12 of the refactoring plan.
- Decided (2026-12-28, nitty 320): both `nanonities` and `n8s` are published
  on crates.io (both free that day), from this repository. `nanonities` holds
  the code; `n8s` is a few lines that call `nanonities::cli::main()`, pinned to
  the same version, because crates.io bars crates that only hold a name. Both
  install the binary `n8s`; the README names only `cargo install n8s --locked`.
  A release publishes `nanonities` first, then `n8s`. The packages hold no
  internal files (decisions, topics, scripts). Only the maintainer publishes.
  Built in nitty 321: `crates/n8s` is a workspace member that a plain `cargo
  build` leaves out; `include` in the root `Cargo.toml` lists what is packed.
- Decided (2026-12-28, nitty 329; built): `publish.sh` raises the version
  itself (patch, or `minor`, `major`, `<x.y.z>` as its argument) and commits
  it. After a release that stopped halfway, a run without an argument
  publishes what is missing and raises nothing.

## Working rules

Those for every chat are in the root `AGENTS.md`.

- Brainstorm before building. On 2026-12-21 the maintainer decided the
  brainstorm is far enough to start building; the remaining open points
  are settled while building, and any new decision is written here.
- In a brainstorm, number every point of every answer, so the maintainer
  can reply point by point.

## Open points

Numbers are kept stable; a settled point says where it went.

### Fundamental

1. **How isolated nitties evolve together.** Settled: see Shared
   knowledge, and for size (2026-12-25, nitty 170; the hint is built in
   nitty 257): soft limits of 8 KB for the root
   `AGENTS.md` and 40 KB for a topic's file. Above them n8s shows a hint,
   a grey line above the sidebar's foot (`n8s/AGENTS.md: 106 of 40 KB`),
   and the user starts an ordinary chat that moves history to
   `HISTORY.md` and shows the diff. No automatic shrinker: it could
   silently lose a decision. No promoter (Shared knowledge point 5).

### Project

20. Settled (2026-12-25, nitty 170): no Developer Certificate of Origin.
    `CONTRIBUTING.md` (step 12 of the refactoring plan) gets the usual
    Rust sentence: contributions are under both licences. 0.1.0 goes to
    crates.io soon after the first push, once a clean install has been
    tested.
21. Settled (2026-12-25, nitty 161): no `nanonities/.github` profile README
    is needed to point elsewhere; see "Name and repository".
