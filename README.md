# nanonities

nanonities (`n8s`) keeps the sessions of an LLM coding agent short: one
session for each subject, arranged as a tree of chats.

Long sessions are expensive, because every request reads the whole context
again. The usual remedy is manual: notice that the subject changed, ask for a
handoff, clear, paste. n8s does that for you. You type in one place, and a new
subject gets a new session with a small context.

n8s is not an agent. It runs [pi](https://pi.dev) or
[Claude Code](https://claude.com/claude-code) as they are, with your login,
models and tools.

**Status:** early. It is developed and tested on Linux. macOS is untested, and
the network marks and the memory figures need Linux.

## What it does

- **Workspace.** `n8s` opens a sidebar with your chats next to the chat you
  are in. Sessions run in tmux, on a server of its own, so they go on when you
  close the terminal.
- **A new subject opens a new chat.** Each line you write is compared with the
  chat's recent lines by a small embedding model on your machine. When the
  subject looks new, the line waits for a second and then opens a chat of its
  own; `Esc` keeps it where you are.
- **A budget for the context.** Over 100k tokens, the session writes a handoff
  and the work goes on in a new chat that starts from it.
- **Returns.** A closed chat leaves a short text: what was decided, which files
  changed, what is open. A new chat can continue from it.
- **Topics.** Similar chats are grouped by themselves. A topic can be shared
  through git, with an `AGENTS.md` for its decisions.

## Install

You need a recent stable Rust, tmux, and pi or Claude Code, installed and
logged in. From a clone of this repository:

```sh
cargo install --path . --locked
```

The embedding model (`minishlab/blink-8M`) is downloaded from Hugging Face the
first time it is needed.

## Use

In your project's folder:

```sh
n8s
```

The first run creates `.nanonities/`, which holds the chats of this project and
which git ignores. Write your first line; it becomes the first chat.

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
costs nothing. On a harness's own screen the keys above go to the harness; there
`Alt+s` changes pane, and `Alt+Shift` with an arrow, `n`, `x`, `c`, `s` (stay) or
`r` (back to n8s's timeline) works.

The bar at the bottom shows the keys useful at the moment. The same actions
exist as commands, for scripts: see `n8s --help`.

## Configure

Your own settings are in `~/.config/nanonities/config.toml`, a project's in
`.nanonities/config.toml`; the project's win. Every key is optional:

```toml
harness = "claude"   # or "pi", the default
headless = true      # n8s's own input and timeline, not the harness's screen
switch_at_limit = true  # at a usage limit, ask to go on on the other harness;
                     # alt+q ("never ask") sets it to false

[budget]
warn = 70000         # tokens
cut = 100000         # 0 turns the cut off

[fallback]           # not needed for that question: it only names the model
harness = "pi"       # only with `headless = true`
llm = "xai/grok-4.7"

[shift]
same_above = 0.35    # higher opens new chats more often

[keys]               # as tmux names them; "" for no key
find = "M-f"         # Alt+f instead of Ctrl+k

[screen_keys]        # those that work on a harness's own screen
new = "M-Q"          # Alt+Shift+q instead of Alt+Shift+n
```

The names for `[keys]` and `[screen_keys]` are in
[`src/domain/keys.rs`](src/domain/keys.rs).

The other settings are described in [`src/domain/config.rs`](src/domain/config.rs).

## Contribute

See [CONTRIBUTING.md](CONTRIBUTING.md).

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option.
