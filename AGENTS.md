# nanonities — rules and decisions

`CLAUDE.md` is a link to this file; every agent reads the same rules.

nanonities (`n8s`) is a tree of short LLM agent sessions. Each node, a
nitty, holds one topic. A nitty starts from a seed and leaves a return,
which is the starting point for continuing. The goal: interactive work
that never drags a long context, without having to remember to `/clear`.

Status: brainstorm, started 2026-12-21. The first version of this file
was written by an agent, so everything in it can be rediscussed.
**Decided** marks what the maintainer said or confirmed in a brainstorm.
**Proposed** marks what an agent suggested and the maintainer has not
confirmed. **Earlier draft** marks text from the first version that was
not discussed again.

Before a session is cleared, everything decided in it must be written
here: a cleared session that finds a decision missing discusses it again.

## Why

Long interactive sessions cost the most. Almost all of their tokens are
cache reads, because every request re-reads the whole context. So cost
grows with the number of requests times the context size. Short sessions
with one topic each attack the context size. Today the split is manual:
notice the new topic, ask for a handoff, clear, paste.

## The model (decided)

1. Each nitty is an independent session of its own harness and lives on
   its own. Nitties are isolated: no context flows between them, or the
   sessions would grow long again.
2. The tree is semantic only. An edge records the flow of thought (where
   an idea came from), not a functional link. A parent may close while
   its children are still open.
3. A seed is self-contained: someone with no history can act on it. It
   either points to where the knowledge is written ("open point 1 in
   `AGENTS.md`") or carries the needed information inline. Writing to a
   file is not needed for every new nitty.
4. Sessions run in parallel, as several terminal columns do today: a
   proof of concept building in one, a brainstorm in another, a
   benchmark in a third. One session at a time is not acceptable.
5. A nitty receives only what its level of the tree needs: from its
   parents a summary, from its siblings nothing.
6. The aim, seen from the user: something that looks like one terminal
   standing still, while underneath it moves to a new nitty at each new
   topic, each time with a small context.
7. How isolated nitties still evolve together is partly open (open point
   1; see "Shared knowledge").

## The slice (decided 2026-12-22)

The model-facing unit is a slice, not a prompt and not an open-ended
thread. A box per line is rejected: a small warm session that already
holds the work is the cheap state.

1. One session holds one subject while its context is still small. It is
   abandoned, not resumed, when the next line is a new subject, or when
   the context has crossed a budget. Compaction inside a slice is the
   harness's own business. It is not the cut: it leaves one transcript
   and no node to branch from.
2. The user does not manage the cut, except to refuse it. Same subject,
   under budget: the line goes to the harness. New subject: the line is
   withheld, one key confirms the new nitty, and the current session
   never receives it. Over budget: the session writes a handoff while
   the context is still cached, then the line goes to the child. One key
   means stay. The default is the cut. The parent stays open either way.
3. The seeds differ. A subject cut's seed is the user's line plus a
   pointer to the parent. A budget cut's seed is the handoff just written
   (files changed, what is left, decisions) plus the user's line.
4. Where you type does not move. The new nitty's pane is swapped into
   the main area. The swap may be visible. A composer that hides the
   harness was not part of this decision; The composer, below, adds it.
5. A live process is 1:1 with a hot slice, never with two threads.
   Resume is allowed only inside the same slice, when the process died.
   Resume across a cut is wrong. A cap on live processes is open point 6,
   not this cut.
6. Writing in the prompt continues the slice, not one session for as
   long as you type (Closing point 2). Topic shift is the product. The
   sidebar without it is a launcher.
7. Order: the withhold on a new subject first (pi), then the meter, then
   the budget cut on that meter's threshold, measured before the number
   is locked (open point 13), then the memory cap.
   Built (nitty 20): the budget cut, for pi and claude. A line judged the
   same subject, sent while the context is at or over `[budget] cut`
   (starting value 70% of the window; 0 turns it off), waits one second
   as a subject cut does (`Alt+Shift+s` stays, also while the handoff is
   written); then n8s types the handoff prompt (`harness::handoff_prompt`,
   never judged), keeps the line in `handoff-wait`, and once the session
   has written `handoff.md` a child of the same nitty opens, seeded with
   the handoff and the line. A subject cut wins over a budget cut. The
   row's `%` turns yellow at `[budget] warn` (starting value 50%), red at
   the cut. The memory cap is not built.

## The composer (decided 2026-12-22)

n8s hides the harness's screen and draws the conversation itself. This
replaces UI point 1's thread panel and its channel/message/thread
mapping in the view. Architecture point 1 still holds: the harness
runs, headless; a harness of our own is a later option.

Decided:

1. The middle is a column of collapsed prompts, one per nitty.
   Expanding one opens it in place, below its prompt: every prompt and
   reply of its session in order, then an input at the end. Writing
   there continues that session; the topic shift still applies. No
   thread panel on the right.
2. One thread is expanded at a time: expanding one collapses the others.
3. The list stays flat, as in Slack. A nitty's children (the cuts made
   from it) are new rows in the list, not rows nested in the expanded
   thread. The tree still records where each thought came from (model
   point 2). Decided (2026-12-22, nitties 13 and 15): collapsed rows show
   their depth with an indent of at most 3 steps, and a `↳5` mark past
   that. The expanded thread moves flush left at full width, whatever its
   depth, with one breadcrumb line above it (`# channel › 4 › 9 › 17`),
   as an outliner zooms into a node. Esc or `←` collapses it back into
   its place. The tree has no depth limit (UI point 2).
4. Channels are groups the embedding makes by similarity, not nitties:
   no session, no seed. The left pane holds only these channels and the
   global stats.
5. Build order: tmux stays as it is; first a read-only thread view from
   the transcripts (claude's are already parsed, `src/usage.rs`); then
   the headless drive with n8s's own input, claude first, pi second.
   The read-only view is built (nitty 20): `n8s view`, rows in tree
   order, one thread open at a time, flush left under its breadcrumb,
   tool calls folded to one line, claude transcripts only (a pi nitty
   shows its seed and return). Not built: the channels by embedding
   (point 4), the headless drive.

Proposed (nitty 11, not confirmed point by point):

6. Groups stay still: a new top-level nitty joins the nearest channel
   when close enough, or opens a new one; nothing regroups by itself; a
   thread moves by hand (Topic shift proposed point 3). A channel takes
   the title of its first or most central thread until renamed.
7. A closed nitty's thread ends with its return; writing there reopens
   it (Closing point 2).
8. Headless modes: claude `-p --input-format stream-json
   --output-format stream-json` with `--resume`, and
   `--permission-prompts` (listed in claude 2.1.355's help; its values
   not checked); pi `--mode rpc`.
9. What gets simpler: the withhold reads the line before any harness,
   so claude's blocking hook, the ctrl+c and the Alt+Shift+s Enter
   trick go away, one path for every harness; tmux is needed only to
   keep processes alive (open point 11).
10. What becomes n8s's job: Markdown wrapping, tool calls folded to one
    line, streaming, permission prompts, `/` commands, esc, model
    switching, image paste. A fallback key opens the raw harness screen
    for anything not built yet.

## Terms

- **harness**: the agent CLI that nanonities launches (pi, claude, grok,
  cursor).
- **llm**: the provider and model given to the harness.
- **session**: one conversation of a harness: one session id, one
  transcript. Starting it and resuming it are separate runs of the same
  session.
- **nitty** (decided; "tty" is heard in the name: nano-ni-ttys, each
  nitty is a small terminal): a node of the tree, with at most one
  session (1:1). The code says "nitty" too since building started
  (open point 18).
- **seed**: the text a nitty's session starts from. **return**: the text
  it leaves when it closes (decided, files, open points).
- **deepen**: a child on a narrower question. **branch**: a sibling on a
  new topic that came up.
- **proposal**: a nitty with a title and a seed and no session yet.
- **States** (decided): `proposed`, `open`, `closed`. There is no
  `dropped`: a nitty closed without a return is simply closed.
- **reopen** (decided): writing in a closed nitty's prompt. It resumes
  the same session.
- **continue** (decided): a new child of a closed nitty, seeded with its
  return. A small context, instead of resuming the old one.

## Shared knowledge

How isolated nitties still evolve together (open point 1).

Decided:

1. Files that hold shared decisions (this file and the ones below it)
   are edited only in the main working tree, never in a nitty's
   worktree, so every nitty sees the same version. Code goes in
   worktrees; decisions do not.

Proposed:

2. The tree holds the flow of thought; files hold the state. A decision
   that others need is written into a shared file as soon as the
   maintainer confirms it, not when the nitty closes.
3. Notice to a running session: n8s remembers which version of each
   shared file a nitty last saw. When the user sends the next message,
   the hook (claude's `UserPromptSubmit`, pi's `input`) adds a note
   after it: "`AGENTS.md` changed since your last message: <diff>". No
   git, no LLM; nothing is sent while the user is not writing. The note
   goes at the end of the context, so the cache stays valid. A large
   diff becomes "sections X and Y changed; reread them".
4. The same note on reopen, with the diff since the nitty closed.
5. Decided: hierarchical summaries: `AGENTS.md` is the root
   of the tree, and each nitty folder holds its own `AGENTS.md`, a
   summary for everything below it. A nitty reads the files of its
   ancestors and never a sibling's (model point 5). A change notifies
   only the nitties below it. Decided: each level's `AGENTS.md` is
   written by the nitty that made the decision, at the level the
   decision affects, after the maintainer confirms it: a project-wide
   decision goes straight into the root `AGENTS.md`; a decision that
   matters only inside one channel goes into that channel's file and
   stays there, in its history, when the channel closes. Nothing is
   moved up later, so no promoter is needed.
6. Optional, later: `n8s note <nitty> <text>`, a message queued for one
   nitty and delivered by the same hook.

## Topic shift

Decided:

1. A command decides whether a message opens a new topic, and where the
   new nitty goes (child or sibling), so that the flow feels natural.
   The user confirms or overrides with one key.
2. It may use a local embedding or a configured LLM. Both stay options
   (open point 8).
3. Decided (2026-12-22): the cut itself is The slice. The first
   classifier is `model2vec-rs` with `minishlab/blink-8M`: static, no
   key after the download, the same text gives the same vector. A
   larger model waits until this one has been counted on real
   transcripts and cannot tell a new subject from the same one.
4. Decided (2026-12-22): an unsure score offers the cut. No model is
   called to break the tie. A wrong cut is one key to refuse; a missed
   cut is the long session.
5. Decided (2026-12-22): the line is compared to a window of recent
   user lines in this nitty, plus its title. Not to the whole
   transcript, and not to tool output.
6. Decided (2026-12-22): a short line is not classified. The minimum
   length is configuration. The word count and the scores are measured
   on real transcripts before they are locked. Starting values, not a
   measurement: 4 words, cosine 0.55 (`minishlab/blink-8M`), a window
   of 8 user lines. Below 0.55 offers the cut.
7. Decided (2026-12-22): the first withhold is pi only. Claude submits
   are not blocked yet (open point 10). Built for claude the same day,
   as the seed of nitty 2 asked: see open point 10.
8. Decided (2026-12-22): the new nitty is a child of the current one, or
   a sibling if this one is already a thread reply. The one key means
   stay, not a choice of parent. As built: always a child, at any depth
   (the sibling rule went with the depth limit, UI point 2). Decided
   (2026-12-22, nitty 14): placement follows meaning. A new nitty is a
   child or a sibling only when it is one semantically, never because of
   where the user was typing. Decided (2026-12-22, nitty 15): the new
   nitty goes under the most similar nitty on the current path: under
   the current nitty (deepen), under its parent (branch), under a
   higher ancestor, or at the top when nothing is similar enough. Depth
   then follows meaning, not how long the user typed. Built (nitty 20,
   `shift::placement`): each nitty of the path is scored by its title and
   seed; below `[shift] place_above` (starting value 0.40, not measured)
   for all of them, the new nitty is a channel. Without the model it stays
   under the current nitty.
9. Decided (2026-12-22): the confirm is an Alt+Shift key, not a dialog
   inside the harness. The withheld line waits one second. Doing
   nothing opens the child. `Alt+Shift+s` sends the line back into the
   session it was withheld from. The sidebar shows the context fraction
   a pi turn reports, and does not cut on that fraction.
10. Decided (2026-12-22): a session's first line is never judged. It is
   the seed with its `[nanonities]` header and belongs to its own nitty.
   Before this, each new claude nitty cut its own seed again (nitties
   6, 7, 8 and 9, 10 of this project). Built in `shift::judge`, shared by
   both hooks.
11. Decided (2026-12-22, nitty 18): a closing request is never judged.
   It has no subject of its own: nitty 16's "done, write the return"
   (5 words) scored as a new subject and opened nitty 18. As built in
   `classify::is_closing`, called by `shift::judge`: the closing prompt
   n8s types (it starts with `harness::CLOSING_PREFIX`), or a line of at
   most 8 words holding `return`, `close`, `closing` or `done`. The word
   list and the length are starting values, not a measurement.

Proposed:

3. A very similar existing nitty is offered as a jump instead of a new
   nitty (the placement itself is decided point 8).

Earlier draft:

4. A hook on the harness's input (pi's `input` event, claude's
   `UserPromptSubmit`) runs `n8s classify` on the user's message
   **before** it is sent. The embedding is local (model2vec-rs: static
   embeddings, pure Rust, microseconds, no key). A branch's seed is the
   user's own message plus a pointer to the parent; the current session
   never receives the message.
5. An embedding model does not generate text, and the same text gives
   the same vector: it is deterministic.
6. Optional: the session's own model may propose up to 3 nitties when it
   sees a fork. Off by default, switched on per project.
7. Short messages ("ok, go") are not classified. The threshold, the
   window and the minimum word count are configuration, measured on real
   pi and claude transcripts before the first release.

## The LLM boundary (earlier draft, reopened)

The first draft said nanonities never calls a model and holds no key; the
only LLM is the one the harness runs inside a session. Decided topic-shift
point 2 reopens this (open point 8).

| Inside a session (LLM) | Outside (deterministic, nanonities) |
|---|---|
| judging that the work is done | the tree, the nitty files, their states |
| writing the return, while the context is still cached | starting, resuming, ending harness processes |
| optional: proposing nitties it notices (off by default) | hooks: reading the input, writing files |
| | the topic-shift check (embedding, or an LLM: open point 8) |
| | the context meter, read from the transcript's usage |
| | the fixed instructions given to every session |
| | editing a seed by hand, creating a nitty by hand, export |

- The return is written by the session itself, while its context is
  still cached.

## Closing

Decided:

1. Closing removes nothing: the story is kept. A closed nitty moves
   back, below the open ones, greyed, with its return; the latest
   activity comes first, as in Slack. There is no separate archive view.
2. A nitty is a terminal with a prompt that is always there. Writing in
   a closed nitty reopens it. Writing in an open one continues the
   current slice, not the same session for as long as you type (The
   slice, 2026-12-22).
3. Keys follow what claude users already know: x sends the closing
   prompt into the session, which writes its return as a normal turn;
   esc interrupts that turn, as it interrupts any turn, and the nitty
   stays open.

4. x pressed twice closes without a return, as ctrl+c pressed twice
   exits claude. Safe, since nothing is deleted.

Proposed:
5. If the session already wrote its return (it judged the work done),
   x closes at once.
6. x is a sidebar key; inside the terminal, keys belong to the harness.
   A slash command (`/close`) can do the same from inside.
7. Behind every trigger, one deterministic step, `n8s close <id>`: store
   the return, set `closed`, end the process through the adapter
   (graceful first, then SIGTERM), release the lock. Only the user's key
   ends a process; a session never ends itself.
8. Decided (2026-12-21): the session writes its return to the nitty's
   `return.md` with its
   normal write tool: no shell needed. A session cannot read an
   environment variable without a shell, and the fixed instructions are
   the same for every nitty, so the path is given in the header of the
   first message (open point 14), and again in the closing prompt.
   `N8S_NITTY` and `N8S_RETURN` are still set, for hooks.
9. When a nitty's process has ended (idle, reboot, closed), its pane
   still shows the last screen and a prompt; writing there resumes the
   session with the message (UI point 2 above).

## UI

Decided:

1. The layout follows Slack, which experts studied deeply, rather than a
   drawn tree, which would make the product hard to use: a sidebar, a
   main area, a thread panel. Replaced in the view by The composer
   (2026-12-22): flat rows, threads expanded in place, channels grouped
   by the embedding.
   - the project is the workspace;
   - a top-level nitty is a channel: the first prompt is the first
     channel, top left, and a new top-level topic is a new channel;
     there can be any number of channels;
   - a child of a channel is a message; its siblings are the other
     messages of the channel;
   - a child of a message is a thread reply.
2. No depth limit (decided 2026-12-22, nitty 15; it replaces "at most
   three levels"). The mental load is kept low by the view instead: the
   expanded thread moves flush left with a breadcrumb (composer point
   3), and placement by meaning keeps the tree shallow (Topic shift
   point 8). Channel, message and thread reply name the first three
   levels; deeper nitties are thread replies too.
3. A nitty appears in exactly one place. Every other view (activity,
   search, recent) only links to that place and never opens a copy; a
   running session is never opened twice.
4. An overview of all topics, to switch between them easily, is very
   important.
5. No separate "swap" feature: clicking a nitty in the sidebar shows its
   terminal in the main area, and the other sessions keep running.
6. The first draft's "hand the whole screen to the harness, as git hands
   over to an editor" is dropped: it allows one session at a time
   (model point 4).

Proposed:

7. An Activity view, as in Slack, marking each nitty **waiting for you**
   (its turn ended), **running** or **done** (with its return).
8. tmux first: n8s runs as the sidebar in a left pane, each session lives
   in its own tmux window, and a click joins its pane into the main
   area. Sessions survive closing the terminal window (tmux detaches).
   Cost: tmux becomes a dependency. tui-term comes later, and only if the
   tmux prototype proves the layout and tmux becomes a limit (open point
   11).
9. n8s knows which nitties have a live process and focuses the existing
   pane instead of resuming a second time. Decided (2026-12-21): liveness
   comes from tmux, not from pid files (Milestones, M1).
   Decided (2026-12-21): tmux first; the details are in Milestones, M2.

Earlier draft:

10. Rust: one binary with nothing to install; ratatui for the terminal
    UI.
11. A graphical mind map, if wanted, comes later as a read-only export
    (markmap). Extending a mind-map app (Freeplane, h-m-m) was set aside:
    it gives the drawing, not the hard part, which is running and closing
    sessions. XMind is not open source.

Decided (2026-12-21):

12. `n8s` alone opens the workspace, as `slack` opens Slack: the sidebar
    on the left, the selected nitty's session in the main area, the
    others running underneath. It creates the project's tmux session or
    joins it if it exists; closing the terminal detaches, and `n8s`
    again finds everything as it was.
13. First run: `n8s` in a project without `.nanonities/` creates it and
    shows an empty prompt; what the user types becomes the first channel
    and starts its session (UI point 1). No `init` or `new` by hand.
14. The commands (`open`, `close`, `continue`, ...) stay as the layer the
    sidebar calls and for scripts; the user does not need to type them.

Decided (2026-12-22), the status bar:

15. One line at the bottom of the main area, drawn with tmux's pane
    border (`pane-border-status bottom`); the tmux status line stays
    off. Left: the shown nitty's stats, kept in a pane option, so they
    move with the pane on `swap-pane`. Right: the global stats. The
    sidebar writes these options on its one-second reread; no extra
    process.
16. The shown nitty's stats: harness and model, context size
    (`53k / 200k (27%)`), turns, the session's cache-read tokens (the
    cost, see Why), and how long it has run or been idle.
17. Where the numbers come from. claude: the `usage` of each assistant
    message in the transcript. The context is `input + cache_creation
    + cache_read` of the last one; the cost is the sum of `cache_read`.
    The window comes from the model name: 200k, or 1M for `[1m]`. pi:
    `pi-shift.ts` also writes tokens and window from
    `getContextUsage()`.
18. The global stats on the bar: live processes against open nitties
    (`● 3 live / 7 open`), context tokens held by live sessions, and
    cache-read tokens today. Later: waiting for you (a turn-end hook),
    the memory of live processes (open point 6).
19. The sidebar (left pane) also shows global averages over all
    nitties, for example the average session length, and perhaps
    graphs. Proposed: length as turns and as peak context tokens;
    graphs as one-line sparklines (ratatui `Sparkline`) of the context
    at each turn and of cache reads per day.
20. Build order: the claude usage reader, the bar for the shown nitty,
    the global stats, pi's token counts. All built (nitty 20):
    `src/stats.rs`; the pane options `@n8s_stats` and `@n8s_global`;
    the sidebar's foot shows the average turns and peak context, and a
    sparkline of cache reads per day. pi's hook writes JSON (tokens,
    window, percent, turns, model, curve) to the nitty's `usage` file.

Proposed: no dollar cost (prices differ by model and change); the
budget cut stays open point 13.

## Architecture

Decided:

1. nanonities does not build its own harness: it runs pi, claude and the
   others as they are, with their tools, permissions, models, logins and
   updates.

Proposed:

2. nanonities is a manager next to the harness: it holds the tree,
   starts and resumes harness processes, and installs hooks that call
   `n8s` from inside the harness. The Slack-like sidebar sits on top of
   it.
3. No proxy between the harness and the provider's API: fragile, and it
   breaks whenever a harness changes.

## Harness and LLM (earlier draft)

- Two separate settings, at four levels, each overriding the previous
  one key by key: global (`~/.config/nanonities/config.toml`), project
  (`.nanonities/config.toml`), nitty (its front matter), command line.
  Both can also be switched from the UI for the next session.
- First harness: **pi**; then claude, grok, cursor. One adapter per
  harness: how to start with a session id and the fixed instructions,
  how to resume, where the transcript is, how usage is read, how the
  hook is installed.
- An impossible pair is refused before launch: pi takes any
  `provider/id`; claude only Anthropic models; grok only xAI.
- pi facts, checked in pi 1.9.1 (`pi --help`, `docs/extensions.md`):
  `--session-id` (finds or creates the session in the current folder),
  `--append-system-prompt <text|file>`, `--model provider/id`, `--name`,
  `--mode text|json|rpc`, `-e <extension>`, `-p`/`--print`
  (non-interactive: process the prompt and exit), `--no-session`
  (ephemeral). Extension events include `input` (can rewrite or handle
  the input before the LLM), `agent_end`, `turn_end`,
  `session_shutdown`; the context has `getContextUsage()`, `shutdown()`,
  `ui`; `pi.registerCommand`.
- claude facts, checked in `claude --help` and again on 2026-12-22
  against claude 2.1.355: `--session-id` (must be a UUID), `--resume`,
  `--name`, `--append-system-prompt`, `--model` (an alias or a full
  name), `--settings` (loads hooks), `-p` (print mode), and a positional
  prompt. `--system-prompt-snapshot` records the first request's system
  prompt and reuses it on resume until compaction, so a later launch's
  append is ignored. The protocol is the same text every time, so that
  is fine. Not yet checked: a positional prompt in interactive mode
  (the pi check is open point 16).
- Decided (2026-12-22): Claude models are reached through the `claude`
  CLI, as an optional harness, not through a login inside pi. pi stays
  available. A nitty is pinned to the harness it started on (open point
  15). The launch command is already built. A real claude session has
  not been run through `n8s`.
- Decided (2026-12-22): the default harness is the configured one, pi
  when unset. While a new nitty's message is being typed, `Alt+Shift+h`
  toggles between pi and claude. With no input open it starts that input
  on the other harness, from either pane. Enter starts on the harness
  shown. It does not change a nitty that already has a session.
- Decided (2026-12-22): a new nitty with a Claude model (`anthropic/...`,
  or a bare Claude id or alias such as `opus`) always runs on the claude
  CLI, whatever `harness` says. As built: toggling to pi leaves the
  configured Claude model out, so pi uses its own default model. A
  session already started keeps its harness (open point 15), and a
  Claude model is refused for one started on pi.
- grok and cursor: flags not checked yet; no adapter.

## Parallel work on the same files

Decided:

1. Whether a lock is needed depends on the project. A project with shared
   infrastructure (for example a test pipeline on shared containers)
   must make a second run wait; a simple project works in parallel
   freely.
2. Direction: git worktrees plus locks (details in open point 19).

## Storage

Earlier draft:

- `<project>/.nanonities/`, which ignores itself in git (a `.gitignore`
  holding `*`), so the project's own `.gitignore` is left alone.

Decided (replaces the draft's flat `.nanonities/crumbs/<id>-<slug>.md`):

- One folder per nitty, nested as the tree, as Kafka stores a topic as
  folders of files: the folder depth is the level, with no limit (UI
  point 2).
- A folder is named by its id: a sequence number for the whole project,
  like a Kafka offset: short, ordered by creation, easy to type
  (`n8s open 42`), and unchanged when the title changes. A hash is only
  needed when several machines create ids at once.
- Each folder: `nitty.md` (title, seed, state, harness, session id, in
  front matter), `AGENTS.md` (the summary for everything below, Shared
  knowledge point 5), `return.md`, and `log.md`, which is only appended
  to (seed, returns, events) and keeps the story.

Decided (as built, 2026-12-21):

- `nitty.md` holds title, state, created, harness, llm and session in
  TOML front matter; the seed is its body, so it edits by hand as plain
  Markdown. The id and the parent are not stored: they are the folder's
  name and its parent folder, so they cannot drift.
- Creating a nitty takes a lock on `.nanonities/lock`, since ids are
  unique across the whole tree.
- Closing copies `return.md` into `log.md`; `return.md` stays while the
  nitty is closed (the sidebar shows it). Reopening removes it, so while
  a nitty is open, a `return.md` means the session has written a new
  return (Closing point 5).
- Continue makes a child seeded with the return, at any depth (decided
  2026-12-22, nitty 15; built in nitty 17).

```
AGENTS.md                 root of the tree: the whole project
.nanonities/
  nitties/
    1/                    a channel
      nitty.md  AGENTS.md  return.md  log.md
      4/                  a message in channel 1
        9/                a thread reply under message 4
```

## Name and repository (earlier draft)

- `nanonities` ("nano entities"), binary `n8s`. Free on crates.io and
  GitHub on 2026-12-21. `nanonetes` was dropped: an organization already
  holds it on GitHub.
- Code at `github.com/humanetes-com/nanonities`. The maintainer holds
  `github.com/nanonities`, which only points there, through a profile
  README: a repository `nanonities/.github` with `profile/README.md`.
  GitHub cannot forward an organization; redirects exist only for
  renamed or transferred repositories.
- Licence: MIT OR Apache-2.0, as in `Cargo.toml` (proposed; licence
  files not written yet).

## Working rules

- Only the maintainer pushes. An agent never pushes, adds a remote, opens
  a pull request or uploads anything.
- No mention of an LLM or an agent in commit messages, no
  `Co-Authored-By`.
- Brainstorm before building. On 2026-12-21 the maintainer decided the
  brainstorm is far enough to start building; the remaining open points
  are settled while building, and any new decision is written here.
- In a brainstorm, number every point of every answer, so the maintainer
  can reply point by point.
- Nothing about the maintainer's employer or work projects goes into this
  repository.

## State of the code (not committed)

Revised to the decided model on 2026-12-21, then M1 and M2 built the
same day. On 2026-12-22 the topic shift was built for pi, then for
claude: it is no longer left out. Nitty 20 built placement by meaning,
the status bar, the budget cut and `n8s view`. `cargo test` passes (52
unit tests, `tests/m1.rs`, `tests/m2.rs`, `tests/shift.rs`; two tests
that need `minishlab/blink-8M` run with `cargo test -- --ignored`).

- `src/lib.rs` holds the modules; `src/main.rs` is the `n8s` binary:
  alone, the workspace; `init`, `new <title> [--under <id>] [--seed
  <text>]`, `list` (`*` marks a running session), `open <id>
  [--detached] [--harness] [--llm]`, `close <id> [--now]`, `continue
  <id> [--title]`, `view`; hidden, `sidebar`, `pane [<id>] [-- <command>]`,
  `classify <id>` (pi's hook), `offer <id> [--budget]` and `claude-submit`
  (claude's hook).
- `src/run.rs`: `workspace`, `prepare` (the harness command and the
  state moved on), `open`, `show`, `close`.
- `src/tmux.rs` and `src/tmux.conf`: n8s's server, the workspace
  window, the pane tags, `swap-pane`, `send-keys`. The server starts
  with `-f /dev/null`; n8s writes its settings to
  `.nanonities/tmux.conf` and sources them each time it opens the
  workspace.
- `src/pane.rs`: `n8s pane`: the harness as a child, the card, the
  prompt (in raw mode, so ctrl+c cannot end the pane), the blank main
  area.
- `src/sidebar.rs`: the pure model (order, marks, keys to actions), the
  ratatui rendering (indent of at most 3 steps, then `↳N`), the event
  loop.
- `src/nitty.rs`: the store: the nested folders (no depth limit: `n`,
  continue and the cut always make a child), global ids, states
  `proposed`/`open`/`closed`, `create`, `start`, `close`, `reopen`,
  `continue_from`, the append-only log, the first message.
- `src/clock.rs`: UTC dates and times without a date crate.
- `src/config.rs`: the layers and their merging; `focus_key`;
  `N8S_CONFIG` names the global file.
- `src/classify.rs`: the verdict, the window, the cosine of
  `minishlab/blink-8M`.
- `src/shift.rs`: the subject cut: `judge` (shared by both hooks),
  `offer`, `stay`, `commit`, the `shift` and `shift-pass` files, the
  context fraction pi writes; claude's hook (`claude_submit`, the user
  lines of a claude transcript) and its settings file,
  `.nanonities/claude-settings.json`, given with `--settings` at each
  claude launch. A hook call takes about 50 ms once the model is cached.
- `src/usage.rs`: a session's numbers from its harness's files: for
  claude, the transcript's `usage` (one count per message id,
  `<synthetic>` skipped), turns, cache reads, the window; cached by the
  file's size and time. The sidebar row's `%` uses it for claude nitties.
- `src/stats.rs`: the status bar's two lines, the sidebar's averages.
- `src/thread.rs`: a nitty's prompts, replies and folded tool calls,
  from its claude transcript. `src/view.rs`: `n8s view`.
- `src/pi-shift.ts`: pi's hook, written to `.nanonities/pi-shift.ts`
  and given with `-e`.
- `src/harness.rs`: the pi and claude launch commands, the protocol,
  `N8S_NITTY`/`N8S_RETURN`; a resume may carry a message.
- `src/protocol.md`: the fixed instructions.
- `tests/common/mod.rs`: a private tmux server and a fake harness, which
  logs every line it reads (`INT` for ctrl+c). Every
  pane gets `N8S_TMUX_SOCKET` (a server other than `-L n8s`) and
  `N8S_CONFIG`, so `n8s` inside a pane reaches the same server and
  configuration.

## Milestones

Decided (2026-12-21):

1. **M1, sessions from the command line, with pi and tmux.** Done when
   three nitties run in parallel, one closes with a return, a new one
   continues from it, and another reopens its session, all through `n8s`.
   - `n8s open <id>`: starts a proposal's session or resumes a closed
     or ended one, in a tmux window named after the nitty, in one tmux
     session per project; a live window is focused, never started twice.
   - Liveness comes from tmux (`list-windows`), not from pid files: it
     is derived, never stored (open point 5).
   - `n8s close <id>`: types the closing prompt into the pane with
     `tmux send-keys`, which works for any harness without hooks;
     `n8s close --now <id>` closes without a return; the window is ended
     after the state is saved.
   - `n8s continue <id>`.
   - The pi adapter only; claude next.
   - Left out: the sidebar, topic shift, hooks and notices, worktrees,
     the Activity view, the context meter, idle processes.
2. **M2, the sidebar**: `n8s` alone opens the workspace (UI points
   12-14); the ratatui list in a left tmux pane: channels, messages,
   threads, states; Enter shows the nitty's pane in the main area; n,
   x (twice: without a return) and continue as keys. Plan, decided
   2026-12-21 (point B in that brainstorm):
   - `n8s` with no arguments creates or joins the project's session and
     attaches to its `workspace` window: the sidebar on the left (30
     columns), the main area on the right. Every other nitty's pane
     waits in its own hidden window; closing the terminal detaches.
   - Showing a nitty swaps its pane with the main area's (`swap-pane`):
     sizes are kept, the other sessions keep running.
   - Every nitty runs inside `n8s pane <id>`, which runs the harness as
     its child and sets the pane option `@n8s_state` (running, ended).
     When the harness exits, a prompt appears under its last screen;
     writing there resumes the session with that message (Closing
     point 9). A closed nitty or a proposal shows a card (title, seed or
     return) with the same prompt: writing reopens or starts it (Closing
     point 2). A card is created only when its nitty is selected.
   - The sidebar: `# channel`, messages indented below, threads below
     them; within a parent, open first, closed below and greyed; latest
     activity first (tmux `pane_last_output_time`, else the last log
     event; `window_activity` counted the sidebar's own redraws for the
     shown nitty). While the cursor moves, and 5 s after, the rows keep
     their order: a shown nitty redraws and would jump under the cursor
     (proposed, 2026-12-22).
     Marks: `○` proposal, `●` running, `◌` ended, `↩` return written,
     grey for closed. A key hint line at the bottom, where an input
     opens when needed. It rereads the store and tmux every second and
     holds no state of its own.
   - Keys in the sidebar: `↑↓`/`jk` move and show the nitty in the
     main area, the focus staying in the sidebar; Enter or `→` shows it
     and focuses it; `N` a new channel from a typed message (title: its
     first line, seed: all of it), started at once, as on first run;
     `n` a child of the selected nitty, at any depth; `x` the
     closing prompt, or closes at once if the return is written, twice
     within 1 s closes without a return, refused on a channel
     (open point 3); `c` continue; `q` detaches.
   - `Alt+s`, bound in tmux without a prefix, moves the focus between
     the sidebar and the main area (pi does not bind it; configurable);
     a mouse click does the same.
   - Decided (2026-12-22, after the first try): keys that work from both
     panes, bound in tmux without a prefix. In the main area every
     other key belongs to the harness, and plain arrows are pi's own.
     pi 1.9.1 binds Alt+arrows and many Alt and Ctrl letters, but no
     Alt+Shift key, so the family is Alt+Shift:
     `Alt+Shift+←/→` focus the sidebar or the main area;
     `Alt+Shift+↑/↓` show the previous or next nitty, the focus staying
     where it is; `Alt+Shift+n/x/c` do what `n`/`x`/`c` do, on the
     nitty in the main area (`n` moves the focus to the sidebar's
     input). Alt+Shift+n can't stand for both `n` and `N`, so pressed
     again before anything is typed it turns the new message into a new
     channel (as x twice). The hint lines show them. `Alt+s` stays.
     Decided (2026-12-22): `Alt+Shift+h` toggles the new nitty's harness
     between pi and claude (Harness and LLM).
   - `n8s open <id>` from the command line also shows the nitty in the
     main area: one place per nitty (UI point 3).
   - Left out: the "waiting for you" mark (needs M3's hooks), renaming,
     search, the context meter, topic shift (the last two built after
     M2, on 2026-12-22).
   - Tests: the sidebar's model (tree order, key to action) is pure and
     unit-tested; rendering through ratatui's `TestBackend`;
     `tests/m2.rs` end to end on a private tmux socket with the fake
     harness.
3. **M3, claude, and the notice hook** (Shared knowledge point 3).

M1 status: built and tested with a fake harness. Run with the real pi
on 2026-12-21: the seed arrives as the first message and the session
answers (open point 16). Not yet checked with the real pi: `n8s close`
twice (the return written, then the window ended).

M2 status: built and tested with a fake harness on 2026-12-21. Not yet
checked by hand: `n8s` attached in a real terminal, Alt+s, the
Alt+Shift keys (Konsole) and mouse clicks, the sidebar's width after a resize, nesting inside the user's
tmux, and whether pi takes a positional message on resume (the card's
prompt depends on it).

Decided (2026-12-21; built in M1, revised for M2):

4. The tmux session is `n8s-<folder>-<hash of the path>`, so two
   projects with the same folder name do not share one. Each nitty's
   pane is tagged with the pane option `@n8s` (its id): a pane moves
   between its window and the main area, and a window option would stay
   behind. Liveness comes from `list-panes -s` and `@n8s_state`.
5. `n8s open` on a closed nitty reopens it (resumes the same session); on
   an open nitty whose process ended, it resumes; on a live one, it
   shows it in the main area and attaches to the workspace.
6. `n8s close` with no return written types the closing prompt; run
   again once `return.md` exists, it closes. `--now` stands for x pressed
   twice; the sidebar times the double press. A written return is kept
   even with `--now`.
7. The process is ended with `tmux kill-pane` (SIGHUP); a graceful exit
   per adapter is still open point 7.
8. `--harness` that differs from a started nitty's harness is refused
   (open point 15, now decided).
9. n8s runs its own tmux server, `tmux -L n8s`, one for all projects;
   the user's `~/.tmux.conf` is never read (`-f /dev/null`), n8s sources
   its own settings instead (`src/tmux.conf`). They
   set `extended-keys on` (modified Enter keys reach pi),
   `escape-time 10` (esc reaches the harness at once), `mouse on`, no
   status bar (the sidebar replaces it), and `prefix None`: pi 1.9.1
   binds `ctrl+b`, tmux's default prefix, so every key but `Alt+s` and
   the Alt+Shift keys goes to the harness. Inside the user's own tmux, n8s runs nested, as
   ssh does; without a prefix nothing collides.

## Open points

Numbers are kept stable; a settled point says where it went.

### Fundamental

1. **How isolated nitties evolve together.** Partly settled: see Shared
   knowledge. Still open: the notice (point 3 there), the hierarchical
   summaries (point 5 there): how long each level's `AGENTS.md` may
   grow. Ideas: a shrinker that
   periodically condenses an `AGENTS.md`; a promoter that moves a
   level's knowledge up to the root (see open point 22).

### Closing and persistence

2. **The x.** Settled: see Closing.
3. **Closing a parent with open children.** Decided: a channel is not
   closed with x, as in Slack; removing a channel is a deliberate,
   costly action. A message with open threads closes, and stays in its
   place, greyed, as the heading of its threads; closing never touches
   the children or their processes (decided).
4. **The archive.** Settled: no separate archive; closed nitties move
   back in the same list (Closing point 1). Still open: search over
   titles, seeds and returns, and later transcripts.
5. **Closing everything and reopening.** Slack keeps everything. Proposed:
   the files in `.nanonities/` are the only truth and the UI is a view of
   them; quitting the UI closes no nitty; one tmux session per project,
   and `n8s` joins it if it exists; after a reboot, a nitty without a
   live process shows as interrupted; "interrupted" and "asleep" are
   derived, never stored; processes start lazily, when the user writes.
6. **Idle processes.** Each harness process holds memory. Proposed: end
   the process after N minutes idle (its turn ended, no keystroke), plus
   a cap on live processes; never end one waiting on a permission
   prompt. Once the provider's cache has expired, resuming costs no
   extra tokens, only startup time. To measure first: the memory of an
   idle pi and claude process, and whether resume restores the model and
   the permission mode.
7. **What "close" means.** Mostly settled: see Closing. Still open: the
   exact sentences, and how each adapter ends its process. Decided
   (2026-12-22): the closing prompt and the budget prompt are different.
   Closing asks for decisions, files, and what is left. The budget
   prompt asks for a handoff: files changed, what failed, what to do
   next. A "done" return is not a handoff.

### Topic shift

8. **Embedding, LLM, or both.** Partly settled (2026-12-22): see Topic
   shift points 3–6. No key of n8s's own, and no `/login`, for
   this. The first classifier is `minishlab/blink-8M`. If a model is
   used at all, it is `claude -p` of the claude CLI, not a login inside
   pi, and not on every line. Not decided yet: whether that fallback is
   built.
9. The two scores. Settled (2026-12-22): the comparison is a window of
   recent user lines plus the title, not a centroid of the whole
   session. The model is point 8. The scores stay open until measured.
10. What the hook does on a shift. Partly settled (2026-12-22): see
    The slice and Topic shift point 7. pi's `input` event can withhold
    the line. Built for claude (2026-12-22): claude's `UserPromptSubmit`
    hook refuses the submit, n8s keeps the line, the new nitty is
    created, and Alt+Shift+s sends that same line into the old session.
    Checked with claude 2.1.355: a blocked prompt shows "operation
    blocked by hook", the reason and the original prompt, is not written
    to the transcript, and stays in the input. So for claude Alt+Shift+s
    presses Enter instead of typing the line, and a cut sends ctrl+c to
    the old pane, which empties that input. Not yet run by hand through
    `n8s` with a real claude.

### UI

11. **tmux or tui-term.** tmux is a separate program that runs inside any
    terminal (Konsole included); n8s only sends it commands and never
    sees inside the panes. tui-term is a ratatui widget: with
    `portable-pty` and a VT parser, n8s itself becomes the multiplexer.
    Its power: n8s owns the screen and every byte (live state per nitty,
    the sidebar beside the sessions). Its risk: n8s must be a correct
    terminal emulator for full-screen apps (escape sequences, colours,
    mouse, alternate screen, resize, paste, keyboard protocols, Unicode
    widths, scrollback, fast redraws) and must decide which keys belong
    to whom. Proposed: tmux first (UI point 8). With The composer, tmux
    no longer shows a harness; it may only keep processes alive, and a
    small background process could do that instead.
12. The Activity view: what it shows, its order, and the marks in the
    sidebar.
13. The context meter. Decided (2026-12-22): shown on the nitty's row
    in the sidebar, not in the harness status line. Two marks, a warning
    and the budget cut at a higher fraction. pi reports the fraction
    when a turn ends. The first build shows it and does not cut. The
    fractions are measured before they are locked. Claude's number is
    settled (2026-12-22): the transcript's `usage` (UI point 17).

### Sessions and harness

14. Seed as the first user message, instructions in the system prompt.
    The appended system prompt is the same fixed text for every nitty
    (the nitty id goes in the variable `N8S_NITTY`). An identical prefix
    can be cached across nitties; the seed varies, so it goes in the
    first message, with the ancestors' summaries (Shared knowledge
    point 5). Decided (2026-12-21): the first message is a `[nanonities]`
    header (id, title, return file), the paths of the ancestors'
    `AGENTS.md` to read first (pointed to, not copied in), then the seed.
15. Decided (2026-12-21): a session is pinned to its harness. Once
    started, a nitty keeps its harness; only the llm may change on
    resume, if the harness allows it.
16. Settled (2026-12-21): pi sends a positional message in interactive
    mode, checked with pi 1.9.1. A seed starting with `@` is no longer a
    problem: the first message starts with the `[nanonities]` header.

### Files

17. TOML front matter (`+++`) rather than YAML: one parser for both the
    configuration and the nitties.
18. Renaming crumb to nitty. Settled: renamed in the code too on
    2026-12-21, when building started.
19. **Worktrees and locks.** Proposed:
    - a worktree per nitty that changes code, optional; talk-only
      nitties need none. A fresh worktree has no dependencies or build
      output, so its first build is slow (in Rust, its own `target/`; a
      shared `CARGO_TARGET_DIR` avoids the rebuild, but cargo's lock
      then serialises the builds);
    - nanonities does not own locks by default: a project with shared
      infrastructure locks in its own scripts;
    - optionally `n8s lock <name> -- <command>`, so the sidebar can show
      "waiting for lock `<name>`";
    - enforcing locks through hooks (claude's `PreToolUse`, pi's tool
      events) is possible but not needed at first.

### Project

20. Contributions: the Developer Certificate of Origin or not; publishing
    to crates.io, and when.
21. The `nanonities/.github` profile README.

### Extensions

22. **Plugins**, as pi has extensions: what a plugin can hook into. The
    first candidates are the `AGENTS.md` shrinker and promoter (open
    point 1). Proposed: such a task may simply be a nitty with a fixed
    seed, started periodically, so it needs no plugin API.
