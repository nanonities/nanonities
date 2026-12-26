# nanonities — for tasks

What a chat that builds needs besides the root `AGENTS.md`.

- Code goes in a git worktree of its own, `.nanonities/worktrees/<id>` on
  a branch `w-<subject>`, made from `main`. The files with decisions
  (`AGENTS.md`, `nanonities/`) are edited only in the main working tree
  (Shared knowledge point 1, in the root).
- The main working tree often holds uncommitted changes of others: never
  discard or commit them.
- Before a merge, `cargo fmt --check`, `cargo clippy --all-targets -- -D
  warnings` and `cargo test 2>&1 | tail -20` pass; nothing needs to be
  unset. More about the tests is in the n8s topic's file, "State of the
  code".
- Decided (2026-12-26, nitty 253): whoever merges a branch into `main`
  removes its worktree right after: `git worktree remove <path>`, without
  `--force`, which refuses when something is not committed. The branch
  stays. Each worktree holds gigabytes of `target/`.
- Decided (2026-12-26, nitty 253): a merge does not install the new `n8s`;
  the user does (`cargo install --path . --locked`). Say that it is needed.
- When something is built, say so at its point in the topic's file, and
  update "State of the code" there when a module is added or changes its
  job.
