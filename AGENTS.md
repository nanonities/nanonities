# nanonities — rules and decisions

`CLAUDE.md` is a link to this file; every agent reads the same rules.

nanonities (`n8s`) is a tree of short LLM agent sessions. Each node, a
nitty, holds one subject. A nitty starts from a seed and leaves a return,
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

How n8s is designed and built (the slice, the composer, subject shift,
closing, UI, architecture, harnesses, storage, the state of the code,
milestones, and most open points) is in the n8s topic's file,
`nanonities/topics/1/AGENTS.md` (Shared knowledge point 9). A section
or point named here without a file is there.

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
   parents a summary, from its siblings nothing. Decided (2026-12-24,
   nitty 98): it also gets a summary of the chats it came from, and may
   read their conversations when a line refers back to them (n8s topic,
   The composer, point 19).
6. The aim, seen from the user: something that looks like one terminal
   standing still, while underneath it moves to a new nitty at each new
   subject, each time with a small context.
7. How isolated nitties still evolve together is partly open (open point
   1; see "Shared knowledge").

## Terms

Decided (2026-12-23, nitties 41 and 43), the words the user sees:

- **chat**: what the user starts with a prompt. "Nitty" stays the
  internal name for it.
- **reply**: a chat that came out of another one, shown indented under it.
- **topic**: a group of similar chats, made by n8s, never created by hand
  and never sent text. It replaces "channel".
- **subject**: what one chat holds. "Topic shift" is now "subject shift".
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
  new subject that came up.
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

Decided (2026-12-22, nitty 25; built in nitty 24, `src/notice.rs`):

3. Notice to a running session. A nitty watches the root `AGENTS.md`
   and the `AGENTS.md` of each ancestor, never a sibling's or its own.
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
5. Decided: hierarchical summaries: `AGENTS.md` is the root
   of the tree, and each nitty folder holds its own `AGENTS.md`, a
   summary for everything below it. A nitty reads the files of its
   ancestors and never a sibling's (model point 5). A change notifies
   only the nitties below it. Decided: each level's `AGENTS.md` is
   written by the nitty that made the decision, at the level the
   decision affects, after the maintainer confirms it: a project-wide
   decision goes straight into the root `AGENTS.md`; a decision that
   matters only inside one topic goes into that topic's file and
   stays there, in its history, when the topic closes. Nothing is
   moved up later, so no promoter is needed.
6. Built (nitty 58, `src/note.rs`):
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
   at `nanonities/topics/<id>/AGENTS.md` from the repository's root,
   not under `.nanonities/`, which git ignores: shared decisions keep
   their history. Decided (2026-12-22, nitty 33): `topics.toml` moves
   there too, to `nanonities/topics/topics.toml`, so a fresh clone
   knows which topic each id is; the grouping is a shared decision.
   Built (nitty 34): the first message lists the topic's file when it
   exists, the notice watches it, and `topics.toml` moved (an old
   `.nanonities/channels.toml` is moved on first load; so is the
   old `nanonities/channels/` folder).
8. Three levels: the root holds project-wide decisions, the topic's
   file holds one topic's decisions, and a nitty's own file exists
   only when its subtree has decisions of its own. A decision goes into
   the narrowest file that already exists and covers it; no file is
   created just because a nitty decided something. A nitty reads the
   root, its topic's file and its ancestors' files that exist.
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
   `nanonities/topics/1/AGENTS.md`.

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

## Open points

Numbers are kept stable; a settled point says where it went.

### Fundamental

1. **How isolated nitties evolve together.** Partly settled: see Shared
   knowledge. Still open: how long each level's `AGENTS.md` may grow
   (point 5 there). Ideas: a shrinker that
   periodically condenses an `AGENTS.md`; a promoter that moves a
   level's knowledge up to the root (see open point 22).

### Project

20. Contributions: the Developer Certificate of Origin or not; publishing
    to crates.io, and when.
21. The `nanonities/.github` profile README.
