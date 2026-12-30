# nanonities

nanonities (`n8s`) is a switchboard for agent harnesses: you type in one
place, and each subject goes to its own short session. The reins stay in your
hands.

Long sessions are expensive, because every request reads the whole context
again. The usual remedy is manual: notice that the subject changed, ask for a
handoff, clear, paste. n8s does that for you: a new subject gets a new session
with a small context, and the sessions are arranged as a tree of chats.

Building with an agent is a continuous brainstorm. We compared the prompts of
our own conversations by meaning, with embeddings, and they have the shape of a
mind map: some prompts go on from the one before, some branch off beside it,
some start a subject of their own. So n8s is a mind map that draws itself. You
never say whether the next node is a child or a sibling: before a prompt is
sent, a small embedding model on your machine (currently Qwen3) finds where it
belongs, and the context stays small.

n8s is not an agent. It runs [pi](https://pi.dev),
[Claude Code](https://claude.com/claude-code) or
[Codex](https://github.com/openai/codex) as they are, with your login, models
and tools. Codex support is new, and works best with `headless = true`.

**Status:** early. It is developed and tested on Linux. macOS is untested, and
the network marks and the memory figures need Linux.

## What it does

- **Workspace.** `n8s` opens a sidebar with your chats next to the chat you
  are in. Sessions run in tmux, on a server of its own, so they go on when you
  close the terminal.
- **A new subject opens a new chat.** An embedding model on your machine
  compares each line you write with its own conversation and with your other
  chats. When the subject looks new, the line waits for a second and then opens
  a chat of its own; `Esc` keeps it where you are.
- **A budget for the context.** Over 100k tokens, the session writes a handoff
  and the work goes on in a new chat that starts from it.
- **Returns.** A closed chat leaves a short text: what was decided, which files
  changed, what is open. A new chat can continue from it.
- **Topics.** Similar chats are grouped by themselves. A topic can be shared
  through git, with an `AGENTS.md` for its decisions.
- **Talk, then build.** A chat is a talk or a task. When a talk has settled
  something to build, n8s starts the build in a reply under it, with only the
  task as its context; independent parts are built side by side.
- **Usage limits.** When one harness reaches its usage limit, n8s asks whether to
  go on with the other one (only with `headless = true`, see below).

## Install

You need a recent stable Rust, tmux, and pi, Claude Code or Codex, installed and
logged in.

```sh
cargo install n8s --locked
```

Or, from a clone of this repository, `cargo install --path . --locked`.

The embedding model (Qwen3-Embedding-0.6B, 640 MB) is downloaded from Hugging
Face the first time it is needed; until it is there, no line opens a new chat
by its subject. One background process holds it for all your projects: it takes
about 1.2 GB of memory and ends after 10 minutes without use.
`N8S_SIMILARITY=off` turns it off.

## Use

In your project's folder:

```sh
n8s
```

The first run creates `.nanonities/`, which holds the chats of this project and
which git ignores. Write your first line; it becomes the first chat.

A chat is shown in one of two ways:

- **The harness's own screen**, the default. The keys you type go to the harness;
  n8s takes only `Alt+s`, which changes pane, and `Alt+Shift` with an arrow, `n`,
  `x`, `c`, `s` (stay) or `r` (back to n8s's timeline, with `headless`).
- **n8s's own input and timeline**, with `headless = true` in the
  [configuration](#configure). All the keys below work there.

| Key | |
| --- | --- |
| `Tab` | the other pane: the chats on the left, the input on the right |
| `Alt+↑` `Alt+↓` | the chat above, below |
| `Alt+←` `Alt+→` | back and forward through the chats you visited |
| `Alt+w` | the next chat that waits for you |
| `Ctrl+k` | find a chat; on the left, just type |
| `Ctrl+n` | new chat |
| `Alt+x` | close the chat |
| `Alt+c` | continue a closed chat in a new one |
| `Esc` | keep a line in this chat while it is being moved; interrupt a turn; go back |
| `?` | on the left or in an empty input: a menu of everything, with its keys |

Everything is in the `?` menu, so a key that your terminal takes for itself
costs nothing.

With `headless = true`, n8s also asks for the harness's permissions: `Alt+y` is
yes, `Alt+n` no, `Alt+g` yes to this kind of command from now on. `n8s approvals`
lists the kinds you allowed and removes them. And a line that starts with `/` is
a command: `/login`, `/logout`, `/model`, `/compact`, `/clear`, `/close`, `/help`
and `/feedback`.

The bar at the bottom shows the keys useful at the moment. The same actions
exist as commands, for scripts: see `n8s --help`.

## Configure

Your own settings are in `~/.config/nanonities/config.toml`, a project's in
`.nanonities/config.toml`; the project's win. Every key is optional:

```toml
harness = "claude"   # or "codex", or "pi", the default
headless = true      # n8s's own input and timeline, not the harness's screen;
                     # false is the default
switch_at_limit = true  # at a usage limit, ask to go on on the other harness;
                     # alt+q ("never ask") sets it to false

[budget]
warn = 70000         # tokens
cut = 100000         # 0 turns the cut off
cold = 50000         # a cold chat this large suggests a new one; 0: never

[fallback]           # not needed for that question: it only names the model
harness = "pi"       # only with `headless = true`
llm = "xai/grok-4.7"

[shift]
same_above = 0.57    # under it a line leaves for a chat it is more like
other_margin = 0.08  # more like by so much; lower opens new chats more often
unlike_below = 0.35  # under it a line leaves anyway

[keys]               # as tmux names them; "" for no key
find = "M-f"         # Alt+f instead of Ctrl+k

[screen_keys]        # those that work on a harness's own screen
new = "M-Q"          # Alt+Shift+q instead of Alt+Shift+n
```

The names for `[keys]` and `[screen_keys]` are in
[`src/domain/keys.rs`](src/domain/keys.rs).

The other settings are described in [`src/domain/config.rs`](src/domain/config.rs).

## Privacy

- The model that compares your lines runs on your machine. What you write to a
  chat goes to the harness, and from there to the provider you use with it.
- The chats of a project stay in its `.nanonities/` folder, which git ignores,
  and in the harness's own transcripts. A topic is in git only if you share it.
- n8s can send a suggestion about n8s itself as a GitHub issue. This is off by
  default, and each issue is shown to you in full and needs its own yes.

## Contribute

See [CONTRIBUTING.md](CONTRIBUTING.md), and [ARCHITECTURE.md](ARCHITECTURE.md)
for how the code is arranged.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option.
