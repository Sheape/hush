# hush

Runs coding harnesses on the user's machines and shows them in one app. Read `docs/architecture.md` before changing how
crates work together, `docs/design/app.md` before changing the app, `docs/design/adapter-guide.md` before touching an
adapter, and the page in `docs/research/` for the harness or platform at hand: it records what was tried and measured.

## Never

- **Risk the user's accounts.** Only the vendor's own program and its documented interface. Never read, copy, store or
  replay a credential, never call a vendor API with one, never present hush as something else.
- **Touch the real home or run installed programs from a test.** Not `~/.claude`, `~/.codex`, `~/.config`, …; variables such as `XDG_CONFIG_HOME` lead
  there too. Build the environment from nothing (`env -i`, `Command::env_clear`) and check that paths are inside the
  test's folder before anything is written. A login shell resets `PATH` on macOS and finds the real `npm`: use the shell
  from `fake_ssh.rs`, whose `seal()` shuts a whole test process off.
- **Fake a measurement.** macOS does not say which core a process runs on, so the app does not either.
- **Add git features.** hush shows the branch or worktree and keeps links to issues and pull requests. That is all.
- **Change a machine without a plan the user has seen.**

## Commands

```sh
cargo test -p hush-daemon               # one crate; the whole workspace takes a while
cargo test -p hush-app --features shots # the app's and hush-android's tests need this feature
cargo test -p hush-daemon -- --ignored  # live tests: real accounts, tokens or machines. Ask first.
cargo clippy --workspace --all-targets
cargo fmt --all
```

With [mise](https://mise.jdx.dev), `mise.toml` lets all checkouts and agents on a machine share what they compile (`mbx`).
In a shell without mise, write `mise exec -- cargo …`. A build folder of your own then costs seconds: set
`CARGO_TARGET_DIR`, and delete it when you are done.

## Code

- Simple enough to follow at a glance. No abstraction before its second use, no option nobody asked for.
- Comments say why, once. Documentation is for someone who does not know the project.
- What the user reads is plain and short, in sentence case, and says what to do next.
- Nothing blocks the hub or the app's main thread.
- Colour in the app comes from `palette.rs`. Harness badges are our own drawings, not vendor logos.

## Tests

Integration and property tests. No unit tests that repeat the code. A bug found by hand gets a test that would have found
it. `crates/hush-daemon/tests/support` has a daemon with scripted harnesses, `hush-fleet/tests/support/fake_ssh.rs`
machines without a network.
