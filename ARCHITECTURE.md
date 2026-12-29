# Architecture

How the code of nanonities (`n8s`) is laid out, for someone who opens it for
the first time. What the program does is in `README.md`; why it is designed
this way is in `nanonities/topics/n8s/AGENTS.md`.

The code calls a chat a **nitty**: a node of the tree, with at most one session
of a **harness** (pi or Claude Code). Its **seed** is the text its session
starts from, its **return** the text it leaves when it closes.

## Processes

n8s runs its own tmux server (`tmux -L n8s`) with one tmux
session per project, and every part is the same binary under another command:

- the sidebar, on the left. Its loop also does whatever is due by time or by
  the end of a turn, so those things happen only while the workspace is open;
- one pane per running chat, with the harness and its own screen. The chat you
  look at is swapped into the right side, the others wait in hidden windows;
- with `headless = true`, `n8s drive` runs the harness in that pane without a
  screen, and the right side is n8s's own timeline and prompt;
- short calls from the harness's hooks;
- one background process for all projects, which holds the embedding model. It
  starts when a line is first compared, answers over a socket in
  `~/.cache/nanonities`, and ends after 10 minutes without use. Without it, or
  when it is too slow, a line stays where it was typed.

They share no memory. Apart from that socket, what one tells another is a file
in `.nanonities/`, which is the only truth: the panes read it again and draw it.

## Layers

A module uses its own layer and the ones above it in this table;
`tests/layers.rs` fails otherwise.

| Layer | What it holds |
| --- | --- |
| `domain` | Types and rules: a nitty and its states, a held line, the relay, the verdict on a line, the configuration's layers, the shortcuts (`keys.rs`). It runs nothing. |
| `store` | The files under `.nanonities/`, read into the domain's types, and the local embedding model with its process. |
| `harness` | What is particular to pi and Claude Code: launch commands, hooks, transcripts, token counts, and driving them without a screen. |
| `app` | What the user can do: open, send, close, move. It joins the store, tmux and the harnesses. |
| `ui` | The panes. In the big ones the state, `input.rs`, `draw.rs` and the loop in `run.rs` are apart. |
| `cli` | The command line, which the binary `n8s` calls: arguments, one function per command, Claude Code's hooks. |

## A chat's states

`Lifecycle`, in `src/domain/nitty.rs`:

```
Proposed --start--> Open(session) --close--> Closed(session)
                         ^                         |
                         +---------reopen----------+
```

Each state holds only what is valid in it. A transition consumes the nitty and
returns the new one, or `WrongState`. Reopening resumes the same session.

A chat is a folder, `.nanonities/nitties/1/4/9/` for chat 9 under 4 under 1.
Its `nitty.md` has the metadata and the seed; the header of
`src/domain/nitty.rs` lists the other files. The position in the tree is for
the user: it does not put a parent's context into its child.

## The main flows

### A line is sent

In a harness's own screen, its submit hook judges the line (for Claude Code,
`shift::claude_submit`). n8s's own prompt calls `submit` in
`src/app/submit.rs`:

1. `/feedback` opens its popup.
2. A new prompt opens a chat, or several when it holds several subjects
   (`shift::new_prompt`).
3. If the chat's harness shows its own screen, the line is pasted there, and
   the hook judges it when it is submitted.
4. Otherwise `shift::judge` compares it with its own conversation and with the
   other chats (`src/app/alike.rs`). `Same` sends it to the
   harness; `Shift`, `Split` and `Budget` hold it back.

A chat without a screen is driven by `src/harness/drive.rs`. It reads what the
user asks for from `drive.in` and writes the running turn to `drive.json`,
which the timeline shows. A `Driver` per harness translates its protocol.
A line for a chat whose driver runs an older build waits in `drive.next` until
`n8s renew` has replaced that driver, in the same session.

### The subject changes

1. `shift::offer` writes the line to the chat's folder, as a `SubjectShift`
   (`src/domain/shift.rs`, `src/store/held.rs`).
2. It waits for one second. In that time `esc` sends it to the chat it
   was written for (`shift::keep_here`).
3. Then the sidebar calls `shift::accept`, which opens a new chat with it, or
   one for each new subject in it.

### The context is over budget, between turns

The line is on the same subject, but the context is too long. It waits as
above; then the session is asked for a handoff, and the line goes on waiting.
Once `handoff.md` is written, `shift::commit_handoff` opens a child seeded with
the handoff and the line. The parent stays open.

### The context is over budget, inside a turn

This is the relay (`src/app/relay.rs`, with its states in
`src/domain/relay.rs`), built on Claude Code's tool hooks:

1. After a tool call over `[budget] relay` tokens, the session is asked, once a
   turn, to commit and write a handoff.
2. Over `[budget] stop`, every tool that those two steps do not need is refused.
3. When the turn ends and the handoff leaves work, the sidebar calls
   `relay::start`: a child goes on with it, in the same worktree if there is
   one.

Before a tool runs, the read guard (`src/app/read_guard.rs`) refuses a large
file read or a command that would dump a lot of text, and tells the model to
read a small part. Claude's `PreToolUse` hook denies it, including a
subagent's call. Pi blocks on `tool_call`, which is before the text exists.
The sizes are a starting value, not a measurement (The slice, point 9).

### A harness is at its usage limit

`src/app/fallback.rs` offers to go on on the other one, from claude to pi and
from pi to claude. No configuration is needed; `[fallback]` only names the model.

1. The driver keeps the usage limit that a turn failed on (`Live.limit`;
   `src/domain/limit.rs`). A short error, such as an overload, is not one.
2. The timeline asks once for all chats, unless both harnesses are at a limit.
   The answer is kept in `.nanonities/fallback.json`: for claude until the
   reset, for pi for the stopped turns only. "Never ask" sets
   `switch_at_limit = false` in the user's own file.
3. On a yes, n8s asks the other harness whether it has a login
   (`src/app/login.rs`). Without one, the harness's own login opens in a popup
   (`src/ui/login_popup.rs`), and the yes counts once that is done.
4. The sidebar then opens, for each stopped chat, a child on the other harness
   in the same worktree. Its seed is made without a model, as the one at its
   limit cannot answer. After claude's limit, new chats start on pi until the
   reset.

Only headless chats are covered: on a harness's own screen no driver sees the
limit.

### A chat closes, and a build starts

`submit::ask_close` closes a chat (with `headless`, the whole conversation it is
in); while a turn runs it asks to be called again. For each chat, `run::end`
collects the return from the transcript unless the session wrote one, closes
the nitty and ends the harness.

A return the session wrote with a last section `## Next` holds a task the user
agreed to. When that turn ends, the sidebar finds it (`closing::builds_ready`)
and calls `closing::start_build`: it closes the chat and opens a child, seeded
with the return and the task.

## Tests

`cargo test` needs tmux but no real harness: `tests/common/` has a fake one and
a private tmux server. Unit tests are beside the code. `tests/formats.rs` loads
sample files in today's format, so a change that would break existing projects
fails there.
