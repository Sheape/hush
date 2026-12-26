# hush

- Use the vendor's own CLI and documented interfaces. Never extract, copy or replay credentials.
- Tests use the Cargo isolation runner. Build child environments with `env_clear`, confine writes to temporary roots, and use the fake SSH and login shell in `crates/hush-fleet/tests/support`. Live tests require explicit approval by name.
- Show a plan before changing a machine. Report measured values only. Git integration ends at branch, worktree, issue and pull request links.
- Keep blocking work off the hub and UI threads. Use `theme.rs` for colors and original harness badges.
- Cover behavior with integration or property tests. Run `mise run verify` or `scripts/verify`. Use `mise run locate <term>` to find related code and tests.

Read [architecture](docs/architecture.md) for cross-crate changes, [app](docs/design/app.md) for UI, and the [adapter guide](docs/design/adapter-guide.md) and relevant [research](docs/research) for harness changes.
