# Agent contribution guide

GitGrove is a Rust 2021 Linux/WSL TUI with zero external crates. The system Git CLI is the source of truth. `src/kitty.rs` renders pixel graphs using the Kitty graphics protocol; use theme indices on modern Kitty and queried ANSI colours on older versions. `src/terminal.rs` handles ANSI text and input; `src/app.rs` owns layout and state; `src/model.rs` handles trees and diffs; `src/git.rs` owns Git operations. Do not shell-evaluate user input or silently discard changes.

## Before changing code

1. Read README.md, then the relevant module in `src/`.
2. Run `cargo test --locked --all-targets` and `cargo build --locked`.
3. Run `python3 tests/tui_smoke.py target/debug/gitgrove` and `python3 tests/kitty_smoke.py target/debug/gitgrove` on Linux. Never use the user's working repository for automated tests.

## Feature testing contract

- Git behaviour: extend `tests/git_integration.rs` with a temporary local repository fixture. Assert actual Git state (HEAD, refs, stash, index, working tree), not just application messages.
- Graph/diff changes: test pure parsing and transformations with deterministic inputs. Include a root, merge, rename or binary case when applicable.
- Input or UI behaviour: extend the PTY test with key or mouse sequences and assert rendered content plus resulting Git state. Full frames are delimited by synchronized output end (`ESC[?2026l`). Avoid timing sleeps except when testing timing itself.
- Mutating operations: test failure paths and dirty/staged/untracked changes. Never introduce implicit force push, hard reset, clean or destructive branch deletion.
- Preserve `cargo build --locked`, update the lockfile when dependencies change, and document new shortcuts and palette commands in README.md.
- Run packaging with `bash scripts/build-deb.sh` and inspect `dpkg-deb --info dist/*.deb`. In a disposable Linux runner install it with `sudo apt install ./dist/*.deb` and run `gitgrove --version`.
- Run `cargo fmt` when Rust tooling is available; keep patches focused and avoid unrelated changes.

## Definition of done

All Rust tests and both PTY smoke tests pass; Debian package builds and installs on a supported Linux runner; new features have tests and documentation. If tooling is unavailable, explicitly report what was not executed; do not claim that code is verified. CI is the release gate. Increment the Cargo package version, update Cargo.lock, and create a matching version tag for a release.
