# Contributing

Issues and pull requests are welcome. For a larger change, open an issue first,
so that we can agree on the direction before you write the code.

## Checks

CI runs these, and a change needs all three to pass:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test
```

The end-to-end tests use a fake agent and a private tmux server: they need
`tmux` (and `ss`, from iproute2, on Linux), and no login. Without those programs
the tests that need them are skipped, but count as passed. The tests that need
the embedding model run with `cargo test -- --ignored`, which downloads it.

One commit only formats the code. To leave it out of `git blame`:

```sh
git config blame.ignoreRevsFile .git-blame-ignore-revs
```

## Where things are

`ARCHITECTURE.md` describes the code: the layers, a chat's states and the main
flows. `AGENTS.md` holds the terms and the rules that hold everywhere;
`nanonities/topics/n8s/AGENTS.md` how n8s is designed, and why. If a change goes
against a decision written there, say so in the issue.

## License

Unless you explicitly state otherwise, any contribution intentionally submitted
for inclusion in the work by you, as defined in the Apache-2.0 license, shall be
dual licensed under MIT and Apache-2.0, without any additional terms or conditions.
