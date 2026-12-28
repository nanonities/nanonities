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
`nanonities/topics/n8s/AGENTS.md` (Shared knowledge point 9). A section
or point named here without a file is there.

What only some chats need is in `nanonities/kinds/` (n8s topic, Closing
15 and 18); n8s gives each chat the file of its kind. `talk.md`: why, the
model, shared knowledge from point 2 on, name and repository, the
brainstorm rules, open points 1, 20 and 21. `task.md`: how to build.

## Terms

Decided (2026-12-23, nitties 41 and 43), the words the user sees:

- **chat**: what the user starts with a prompt. "Nitty" stays the
  internal name for it.
- **reply**: a chat placed under another one, whose topic it goes on with.
- **topic**: a group of similar chats, made by n8s, never created by hand
  and never sent text. It replaces "channel".
- **subject**: what one chat holds. "Topic shift" is now "subject shift".
- **switchboard** (decided 2026-12-26, nitty 267): what n8s is, in one
  word: "a switchboard for agent harnesses". A description, always
  lowercase, never a name, because other tools are called Switchboard.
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
- **parent, child, sibling** (decided 2026-12-25, nitty 190): the tree is
  only graphical. A child goes on with its parent's topic; siblings are
  different continuations of one parent. The link never gives a chat any
  context: contexts are isolated (n8s topic, Subject shift, "The tree").
- **kind** (decided 2026-12-25, nitty 153; built in nitty 154): what a chat is
  for, `talk` or `task`, or one a project adds. It selects the
  instructions the chat gets (n8s topic, Closing 14 to 18).
- **proposal**: a nitty with a title and a seed and no session yet.
- **States** (decided): `proposed`, `open`, `closed`. There is no
  `dropped`: a nitty closed without a return is simply closed.
- **reopen** (decided): writing in a closed nitty's prompt. It resumes
  the same session.
- **continue** (decided): a new child of a closed nitty, seeded with its
  return. A small context, instead of resuming the old one.

## Shared knowledge

Point 1; the others are in `nanonities/kinds/talk.md`.

Decided:

1. Files that hold shared decisions (this file and the ones below it)
   are edited only in the main working tree, never in a nitty's
   worktree, so every nitty sees the same version. Code goes in
   worktrees; decisions do not.

Decided (2026-12-27, nitty 283):

- An **epic** is work too large for one chat, with a goal and an end: one
  file, `nanonities/epics/<name>.md`, holding what is left to do. Decisions
  stay in the topic's file. Read an epic only when working on it; a chat
  that finishes a part ticks it there, in the main working tree.
  `grep Status: nanonities/epics/*` lists them.

## Working rules

Decided (2026-12-25, nitty 236): keep reads small. The cost is the bytes
that enter the context, not which tool returned them, so this file names
no tools. The read guard names the knobs when a read is too large (n8s
topic, The slice, point 9). Decided (2026-12-25, nitty 238): the same
rule for every project is in the binary, `src/domain/protocol.md`. n8s
does not copy it into another project's `AGENTS.md` (n8s topic,
Closing).

- Search first, then read a small range. Do not dump a file or a long
  command: that text stays in the context and is reread on every later
  request.
- An agent never pushes, adds a remote, opens a pull request or uploads
  anything by itself. If the user has enabled contributions, n8s may send
  an issue or a pull request from the user's fork, after showing exactly
  what will be published and getting a yes for it (n8s topic,
  Contributions; issues are built, pull requests not yet, so until then
  none is sent). Only the
  maintainer pushes to the main repository.
- No mention of an LLM or an agent in commit messages, no
  `Co-Authored-By`.
- Nothing about the maintainer's employer or work projects goes into this
  repository.
