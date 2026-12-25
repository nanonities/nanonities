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
  own; `Alt+Shift+s` keeps it where you are.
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
| `Alt+s` | move between the sidebar and the chat |
| `Alt+Shift+↑` `Alt+Shift+↓` | previous, next chat |
| `Alt+Shift+n` | new prompt |
| `Alt+Shift+s` | stay in this chat |
| `Alt+Shift+x` | close the chat |
| `Alt+Shift+c` | continue a closed chat in a new one |

The bar at the bottom shows the other keys. The same actions exist as commands,
for scripts: see `n8s --help`.

## Configure

Your own settings are in `~/.config/nanonities/config.toml`, a project's in
`.nanonities/config.toml`; the project's win. Every key is optional:

```toml
harness = "claude"   # or "pi", the default
headless = true      # n8s's own input and timeline, not the harness's screen

[budget]
warn = 70000         # tokens
cut = 100000         # 0 turns the cut off

[shift]
same_above = 0.35    # higher opens new chats more often
```

The other keys are described in [`src/domain/config.rs`](src/domain/config.rs).

## Contribute

See [CONTRIBUTING.md](CONTRIBUTING.md).

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option.
