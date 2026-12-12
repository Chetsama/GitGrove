# GitGrove

A Git client for your terminal, inspired by GitKraken, serie and k9s. Browse your commit history, compare changes and switch branches without leaving the command line.

**Version 0.2.2 · Linux / WSL · Rust**

## Getting started

If you already have GitGrove installed, build and install the new package to update it. Otherwise, install the tools needed to build it:

```bash
sudo apt update
sudo apt install git cargo build-essential dpkg-dev
```

You need Rust 1.70 or newer. Check with `rustc --version`. Older Ubuntu versions may need a newer approved Rust toolchain.

From the GitGrove source folder:

```bash
cargo test --locked
bash scripts/build-deb.sh
sudo apt install ./dist/gitgrove_0.2.2_$(dpkg --print-architecture).deb
```

Now open any Git repository:

```bash
cd ~/projects/my-repo
gitgrove
```

Or give GitGrove the path directly:

```bash
gitgrove ~/projects/my-repo
```

Prefer Cargo? Run `cargo install --path . --locked` instead of building the Debian package. Make sure `~/.cargo/bin` is on your PATH.

GitGrove isn't on a public APT repository or crates.io yet. You can install a locally built `.deb` using APT, or download the matching package from a release once one has been published. Follow your workplace's software approval rules.

## Using GitGrove

The screen is split into two panes. The left shows your commit graph, with branch names, commit messages, authors, dates and hashes. The right shows the selected commit and the files it changed.

- Use **↑ / ↓** to move through commits.
- Press **→** to move to the file tree.
- Select a file and press **Enter** to see its before-and-after diff on the left.
- Press **→** to choose another file, or **Esc** to return to the graph.

Folders in the file tree can be expanded or collapsed with Enter or a click. A wider terminal gives you more columns and room for branch names. GitGrove starts with up to 500 commits; use `:more` to load more.

### Comparing two commits

Select the first commit and press **Space** to pin it. Navigate to another commit and the file tree will show the differences between the two. Alternatively, select the first commit and **Ctrl+click** the second one.

The pinned commit is always the *before* version. The highlighted commit is the *after* version. Press **c** to clear the comparison. Without a pinned commit, changes are shown against the first parent (or an empty tree for the first commit).

### Switching branches

Select a commit with a local branch pointing to it and press **Alt+Enter** (or **b**). You can also double-click the commit row. The switch happens immediately, without a popup. The bottom status bar reports the result. If several local branches point to the same commit, use `:switch <branch>` to choose explicitly; GitGrove will not guess or detach HEAD. Use `:output` to inspect checkout output or errors.

GitGrove saves staged, unstaged and untracked changes in a Git stash before switching to a different branch. It cancels the switch if the working tree is still dirty, or if a merge, rebase or similar operation is underway. Ignored files are not stashed and Git is instructed not to overwrite them.

Stash commits are hidden from the main history graph to keep it focused on branch history. They remain available through `:stash list`.

**Your stash is not automatically restored.** When you return to the original branch, use `:stash list` to check your stashes and `:stash pop` to restore the latest one (including the staged state). Stash restoration can conflict, just like normal Git.

## Kitty graphics and themes

GitGrove automatically checks whether your terminal supports the Kitty graphics protocol. If it does, the history graph uses smooth pixel-drawn curves and circular nodes rather than text characters. No special font or Nerd Font is needed.

- **Kitty 0.50 or newer:** graph colours follow the active terminal palette automatically, including when you change themes.
- **Older compatible Kitty versions:** GitGrove reads the theme's colours when it starts. Press `r` to refresh them after changing your theme.
- **Other terminals:** the Unicode graph works without image support and uses your terminal's normal colours.

The rest of the interface always follows your terminal theme. The graphical background is transparent. Graph cell dimensions are queried from the terminal, so resizing normally keeps the graph aligned with the commit rows.

You can choose a renderer explicitly:

```bash
gitgrove --graph auto       # Default: detect what works
gitgrove --graph kitty      # Request graphics; fall back safely if unavailable
gitgrove --graph unicode    # Never use graphics
```

The title says `Kitty graph` when the pixel renderer is active. If it says `commit graph`, the Unicode renderer is active. Very wide/clipped graphs, unusual multi-parent connectors and open menus use the Unicode fallback. Some terminal multiplexers or remote connections may block graphics or theme queries; try a direct Kitty session or `--graph unicode` if needed.

## Keyboard shortcuts

| Key | Action |
| --- | --- |
| ↑ / ↓ | Move through commits, files or diff lines |
| ← / → | Move between panes |
| Enter | Open a diff or expand/collapse a folder |
| Space | Pin a commit for comparison |
| Ctrl+click | Compare commits |
| c | Clear comparison |
| Alt+Enter / b | Switch local branch, with auto-stash |
| Esc | Return to history or close a menu |
| Page Up / Down, Home / End | Navigate faster |
| h / l | Scroll the diff horizontally |
| [ / ] | Scroll the commit description |
| r | Refresh repository and terminal theme |
| : | Open command palette |
| ? | Show help |
| q / Ctrl+C | Quit |

The mouse wheel scrolls the pane under your pointer.

## Command palette

Press **:**, type a command and press Enter. Use the arrow keys to browse suggestions and Tab or → to complete them. Put paths and messages containing spaces in quotes.

| Command | What it does |
| --- | --- |
| `:status` | Show the working-tree status |
| `:branches` | List local and remote branches |
| `:switch feature/foo` | Switch branches, saving changes in a stash |
| `:output` | Show the last checkout output or error |
| `:branch feature/foo` | Create a branch |
| `:fetch` | Fetch all remotes |
| `:pull` | Pull, but only if it can fast-forward |
| `:push` | Push the current branch |
| `:stage "src/my file.rs"` | Stage a file |
| `:stage-all` | Stage all changes |
| `:unstage path` | Unstage a file |
| `:commit "Fix validation"` | Commit staged changes |
| `:stash` | Save changes, including untracked files |
| `:stash list` | List saved stashes |
| `:stash pop` | Restore the latest stash |
| `:refresh` | Reload Git history |
| `:more` | Load 500 more commits |
| `:help` / `:quit` | Show help or quit |

Network commands use your existing Git configuration and credentials. If credentials or conflict resolution need attention, use regular Git outside GitGrove.

## Development and testing

The project uses Rust and the installed Git executable. There are no external Rust crates. To run from source:

```bash
cargo run --release -- /path/to/repo
```

Before committing changes, run:

```bash
cargo test --locked --all-targets
cargo build --locked
python3 tests/tui_smoke.py target/debug/gitgrove
python3 tests/kitty_smoke.py target/debug/gitgrove
```

The tests create temporary Git repositories rather than touching your own. The Kitty test simulates terminal replies, checks the actual image data and exercises the fallback. It doesn't require Kitty or a desktop. A real Kitty session is still needed to check visual quality.

GitHub Actions and Azure DevOps pipelines run the tests and build a Debian package. A matching Git tag (e.g. `v0.2.2`) triggers the GitHub release workflow. See [AGENTS.md](AGENTS.md) for contribution rules and the code structure.

## What's next?

GitGrove is still early in development. Planned features include a branch sidebar, a working-tree view, interactive staging, syntax-highlighted diffs and merge/rebase tools. Binary files currently show Git metadata rather than their contents; paths must be UTF-8. Large histories and diffs may be slow, and the text renderer has approximate Unicode character widths.

The v0.2.2 changes have not yet been compiled or visually tested in Kitty in the creation environment. Run the tests and try it in a disposable repository before installing it for work.
