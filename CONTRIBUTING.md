# Contributing to Ahjo

Ideas and contributions are welcome, and so are people who share the
enthusiasm for this kind of work. Please reach out.

- **Say hello or share an idea** in
  [Discussions](https://github.com/Ahjo-AI/ahjo/discussions).
- **Report a bug or ask for something** in
  [Issues](https://github.com/Ahjo-AI/ahjo/issues). Say what you did, what
  you expected and what happened, and the version `ahjo version` prints.
- **Send a change** as a pull request. For anything larger than a fix, open
  a Discussion or an Issue first, so we can talk about it before you build.
- **Report a security problem privately**, through
  [the repository's security advisories](https://github.com/Ahjo-AI/ahjo/security/advisories/new),
  not in a public Issue.

## Making a change

Build Ahjo from source as the [README](README.md#build-from-source) says.
For changes confined to the top-level prose listed in
[CI](.github/workflows/ci.yml), read the result in context and check its
claims and links. For other changes, check the crates you changed before opening
a pull request. CI runs the rest:

```sh
cargo fmt --check
cargo clippy -p <crate> --all-targets -- -D warnings
cargo nextest run --profile check -p <crate>
```

The tests start their own tmux servers and Ahjo nodes, so they never touch
your sessions. They need Rust and tmux, and
[cargo-nextest](https://nexte.st).

[`VISION.md`](VISION.md) says what Ahjo Swarm is for,
[`DESIGN.md`](DESIGN.md) what good looks like in the app,
[`ARCHITECTURE.md`](ARCHITECTURE.md) how it is built and
[`CODING_STANDARDS.md`](CODING_STANDARDS.md) what a review holds a change
to. A change that crosses a boundary `ARCHITECTURE.md` lists is best
discussed first.

By sending a change you agree that it is released under the
[MIT licence](LICENSE), as the rest of Ahjo is.
