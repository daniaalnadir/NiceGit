# NiceGit

**A fast Git client for macOS, Windows, and Linux. Free and open source.**

[Website](https://daniaalnadir.github.io/NiceGit/) · [Download](https://github.com/daniaalnadir/NiceGit/releases/latest) · [Feature guide](docs/FEATURES.md)

![NiceGit in the Blossom theme: a commit graph with merged feature branches, tags, a stash, and two coding agents' worktrees, beside the staged and unstaged files](docs/images/nicegit-blossom-light.png)

NiceGit puts your repositories, branches, worktrees, history, and changes in one window.
Follow how commits connect, review and stage changes line by line, keep an eye on the coding
agents working in your worktrees, and rewrite history with confidence: destructive actions
confirm first, check that nothing changed behind your back, and can usually be undone.

There is no account, subscription, or paid tier, and nothing is sent anywhere except by
Git itself and an optional daily check for a new version, which you can turn off in Settings.
Built with Rust, and released under the [MIT License](LICENSE).

> **Preview software:** NiceGit is under active development. Back up important work
> before trying history-changing operations. The current version is 2.14.2.

## Launch speed on macOS

NiceGit took **88 ms** to reach the macOS launch-completion signal in our test.
That’s **80% less time than GitKraken** and **61% less than Sourcetree**, comparing medians.

| Git client | Median launch time | Fastest to slowest |
| --- | ---: | ---: |
| NiceGit 2.14.1 | 88 ms | 82–113 ms |
| Sourcetree 4.2.21 | 224 ms | 212–245 ms |
| GitKraken 12.8.0 | 447 ms | 441–478 ms |

Nine launches per client on one Apple M3 Max with 36 GB of memory and macOS 27.0.1.
Each run used a fresh temporary profile and warm system caches. No repository was opened.
Window rendering and Git operations can take additional time.

[Method and test script](docs/benchmarks/README.md) · [Raw timings](docs/benchmarks/launch.csv)

## Desktop comparison on macOS

We opened separate copies of a **20,400-commit** repository in each app on the same Mac.
All three produced identical file trees for all four commits.

**Exploratory timings, one observation per cell.** Each number includes desktop input
overhead and ends at a Git file write, before any remaining work or screen redraw.
The apps use different buttons, shortcuts and confirmation dialogs. Small differences
are especially sensitive to input overhead.

| Desktop action (ms) | NiceGit | GitKraken | Sourcetree |
| --- | ---: | ---: | ---: |
| Commit 1 file | 37 | 124 | 364 |
| Commit 1 file (repeat) | 32 | 88 | 366 |
| Commit 270 files | 22 | 117 | 404 |
| Undo commit | 41 | 80 | — |
| Redo commit | 142 | 77 | — |
| Stage 1 file | 46 | 61 | 39 |
| Stage 270 files | 80 | 219 | 168 |
| Unstage 20 files | 75 | 97 | 33 |
| Stash 270 staged files | 140 | 260 | 378 |
| Pop stash | 248 | 164 | 446 |
| Switch to feature/001 | 507 | 716 | 1060 |
| Return to main | 546 | 1025 | 1029 |
| Create lightweight tag | 40 | 29 | 322 |
| Open repository | — | — | — |
| Refresh repository | — | — | — |

A dash means we could not time an equivalent action. Sourcetree’s Undo and Redo were
disabled after committing. Opening and refreshing lacked a shared completion signal.
We staged all 270 files before stashing because Sourcetree’s default stash left
untracked files behind. Pop restored the same files with different staging states.

[Desktop method and limitations](docs/benchmarks/README.md#desktop-comparison) · [Raw desktop timings](docs/benchmarks/desktop.csv)

## Performance changes in 2.14.2

In a separate before-and-after test, the median time to redo a 270-file commit fell
from **230 ms to 79 ms**. Unstaging 20 files fell from **98 ms to 69 ms**. Switching
to the feature branch took longer, rising from **548 ms to 594 ms**.

[All 14 before-and-after results](docs/benchmarks/README.md#nicegit-optimization-rerun)
cover 18 measured rounds per build in the headless interface. The desktop table
above uses NiceGit 2.14.1. The [five desktop spot checks](docs/benchmarks/README.md#desktop-spot-checks-after-optimization)
include a slower single-file index write in the local build.

## Everyday Git operations in NiceGit

We ran nine timed rounds on a generated repository with **20,400 commits, 3,000 tracked
files and 200 local branches**. Each action uses real Git. Times run from dispatch
to the updated state in NiceGit’s headless UI, excluding typing, confirmation and
GPU rendering. These timings use a different endpoint from the desktop comparison.

| NiceGit action | Median | Fastest to slowest |
| --- | ---: | ---: |
| Commit 1 staged file | 57.7 ms | 46.1–126.8 ms |
| Commit 270 staged files | 69.1 ms | 63.6–71.2 ms |
| Undo the 270-file commit | 75.2 ms | 70.3–81.1 ms |
| Redo the 270-file commit | 205.8 ms | 193.8–298.1 ms |
| Stage 1 new file | 183.2 ms | 35.7–191.8 ms |
| Stage all 270 files | 97.0 ms | 82.7–134.2 ms |
| Unstage 20 files | 102.2 ms | 73.6–152.1 ms |
| Stash 270 files | 581.6 ms | 519.6–615.4 ms |
| Pop the stash | 254.9 ms | 211.8–303.0 ms |
| Switch to a feature branch | 559.5 ms | 534.1–654.8 ms |
| Switch back to main | 732.0 ms | 700.3–937.4 ms |
| Create a lightweight tag | 110.7 ms | 104.9–137.1 ms |
| Open the repository | 282.9 ms | 203.4–341.3 ms |
| Refresh the repository | 64.1 ms | 58.2–72.0 ms |

Undo restored the original commit and left all 270 files staged. Redo restored the exact
commit ID and a clean working tree in every round. Single-file staging varied widely
and followed a fresh file write. Batch staging followed a stash pop, so these two
workloads differ in more than file count.

[Run the benchmark](docs/benchmarks/README.md#everyday-operations-in-nicegit) · [Raw operation timings](docs/benchmarks/operations.csv)

## Highlights

**Work alongside coding agents**
- Every linked worktree in the sidebar and a toolbar Worktree picker, each with its changes,
  lock, and the agent working in it (Claude Code, Codex, Cursor), refreshed in the background.
- Create a worktree on a new branch from any branch or commit, then lock, move, repair, or
  remove it. Removing one with uncommitted files saves them as a snapshot first.
- The graph marks branches checked out in other worktrees.

**See your history**
- A commit graph with stable lanes and colours, branch and tag labels, author initials,
  and your uncommitted work connected to the commit it builds on. Stashes branch off the
  commit they were saved on, and double-clicking a branch label checks it out.
- Blame any file, browse a file's history across renames, and compare any two commits
  or a commit with your working files, side by side or in one column.
- Search every branch's history by message, author, code change, or commit ID
  (Shift-Command-F), or search file contents at any commit (Option-Command-F).
- Show every branch, only local branches, or just the current branch and its upstream, and
  choose how much context diffs show, up to the whole file.

**Make changes**
- Stage and unstage whole files or individual lines, edit working files in place, and
  keep a separate commit draft for each checkout.
- Stage, unstage, stash, or discard each run of changed lines with the buttons beside it,
  and step through every changed file without leaving the diff.
- Interactive rebase: drag to reorder, and pick, reword, edit, squash, fix up, or drop
  commits. Edit the message of any commit on the branch, or fold staged changes into an
  older commit with Fix up, or absorb staged changes into the unpushed commits that last
  changed their lines.
- Merge, rebase, cherry-pick one or many commits, revert, amend, reset, and resolve
  conflicts, with a preview of which files will conflict before you start.
- Find the commit that introduced a bug with bisect, guided from the graph.

**Stay safe**
- Undo the last commit, merge, rebase, reset, pull, cherry-pick, or branch deletion, and
  undo discarding a file's changes.
- Recover commits left behind by a reset or rebase from **Repository › Recover Lost Work**.
- Every destructive action checks that the branch, commit, or remote you saw is still the
  one it will change, and refuses if it is not.
- Force push with a lease after rewriting pushed commits: the confirmation lists what the
  remote would lose, and the push is refused if someone else pushed since your last fetch.

**Manage repositories**
- Local and remote branches, tags, stashes (including selected files), linked worktrees,
  submodules, remotes, GitFlow, and Git LFS tracking.
- Branch clean-up for merged and inactive branches, identity profiles for work and
  personal email addresses, and commit signature status.
- Browse a stash's files and restore one, delete branches and tags from a remote, push a
  new tag as you create it, and save changes or a commit as a patch or ZIP archive.

**Work quickly**
- A command palette for actions, branches, and repositories (Shift-Command-P).
- An embedded terminal for each checkout (Control-backtick).
- Automatic refresh when files change in other apps, and a background fetch every 15
  minutes (adjustable in Settings).
- Every keyboard shortcut in one list (Command-/).
- See each changed file's added and removed lines, filter a long list of changes, commit
  and push in one step, and drag a folder onto the window to open it.
- Start messages from your commit.template, and add Signed-off-by and Co-authored-by lines
  from a menu.
- Make it yours (Command-comma): light and dark appearance, a Classic theme or five pastel
  themes (Blossom, Mint, Lavender, Peach, Sky) that colour the whole window, and Standard,
  colour-blind safe, Muted, or Pastel graph colours.
- Works with VoiceOver, Narrator, NVDA and Orca: every control and row has a spoken label.
- Available in English, German, French, Spanish, Brazilian Portuguese, Japanese and Simplified Chinese.
- Pull requests and issues, creating pull requests, Open on GitHub, and cloning from your
  repository list, for github.com and GitHub Enterprise hosts, through your existing GitHub CLI
  login. GitLab, Gitea and Forgejo, Bitbucket Cloud, and Azure DevOps pull requests too. A dot
  on each branch with an open pull request shows its checks.

The [feature guide](docs/FEATURES.md) describes each feature's behaviour and safeguards.

## Install

### Download

Download the latest build for your system from
[Releases](https://github.com/daniaalnadir/NiceGit/releases):

| System | File |
| --- | --- |
| macOS 11 or newer (Apple Silicon and Intel) | `NiceGit-…-macos-universal.dmg` |
| Windows 10 or newer, installer | `NiceGit-…-windows-x64.msi` (ARM: `…-windows-arm64.msi`) |
| Windows 10 or newer, portable | `NiceGit-…-windows-x64.zip` (ARM: `…-windows-arm64.zip`) |
| Debian, Ubuntu, and derivatives | `NiceGit-…-linux-amd64.deb` (ARM: `…-linux-arm64.deb`) |
| Fedora, RHEL, and openSUSE | `NiceGit-…-linux-x86_64.rpm` (ARM: `…-linux-aarch64.rpm`) |
| Any Linux, no installation | `NiceGit-…-linux-x86_64.AppImage` (ARM: `…-linux-aarch64.AppImage`) |
| Any Linux, archive | `NiceGit-…-linux-x86_64.tar.gz` (ARM: `…-linux-aarch64.tar.gz`) |

The Linux downloads need glibc 2.35 or newer (Ubuntu 22.04, Debian 12, Fedora 36, or later).

On macOS you can also install with [Homebrew](https://brew.sh):

```sh
brew trust daniaalnadir/nicegit
brew install --cask daniaalnadir/nicegit/nicegit
```

`brew trust` is needed once, because the cask lives in NiceGit's own tap rather than in
Homebrew itself.

NiceGit is written in Rust; its source is in [`rust/`](rust). It includes the commit graph
and inspector, line-by-line staging, interactive rebase, conflict editing, undo, blame,
file history, search, bisect, comparisons, worktrees, submodules, GitFlow, Git LFS, pull
requests and issues, the command palette, and an embedded terminal.
[docs/PARITY.md](docs/PARITY.md) records how each feature of the original Mac app carried
over. Every version needs Git installed and on your `PATH`.

### Build from source

Install [Rust](https://rustup.rs) 1.95 or newer, then:

```sh
cd rust
cargo run --release
```

On Linux, first install the GTK 3, xkbcommon, and Wayland or X11 development
packages (for example `libgtk-3-dev libxkbcommon-dev libwayland-dev`). The AppImage and
tarball also need `libxkbcommon-x11-0` and OpenGL (`libgl1`, `libegl1`) at run time; the
`.deb` and `.rpm` install them for you.

### Optional: GitHub pull requests and issues

Install [GitHub CLI](https://cli.github.com) and sign in:

```sh
gh auth login
```

Then choose a remote under **Pull Requests** or **Issues** in the sidebar. For GitHub
Enterprise Server, list your hosts under **Settings › GitHub Enterprise** and sign in with
`gh auth login --hostname <host>`. NiceGit reuses the CLI's login and stores no token of
its own; ordinary Git operations use your existing Git credentials.

## Development

```sh
cd rust
cargo test --workspace
```

`rust/scripts/test-all.sh` runs the same tests on macOS and Linux at the same time; see
[rust/README.md](rust/README.md).

Tests run against disposable repositories and need no GitHub login. The interface tests
in `rust/crates/nicegit/src/ui_tests*.rs` click and type through the real window. The one
test that reads GitHub is ignored by default, because it needs a GitHub CLI login; run it
with `cargo test -p nicegit -- --ignored github_pull_requests_and_issues_load_from_github`.

| Folder | Contents |
| --- | --- |
| `rust/crates/nicegit-core` | The Git commands, parsers, and commit graph |
| `rust/crates/nicegit-core/tests` | Integration tests against temporary repositories |
| `rust/crates/nicegit` | The interface; `src/tools` holds each feature window |
| `rust/scripts` | Packaging, the test runner, and a demo repository script |

[CONTRIBUTING.md](CONTRIBUTING.md) covers the workflow, and [AGENTS.md](AGENTS.md)
records hard-won rules about Git edge cases that changes must respect.

## Limitations

- Pull requests work with GitHub, GitLab, Gitea and Forgejo, Bitbucket Cloud and Azure DevOps;
  not Bitbucket Server. Review threads and merging are GitHub-only. Pushing and pulling work
  with any Git remote.
- Undo steps back through the last 20 recorded actions in this session; changes made outside
  NiceGit stop the chain.
- NiceGit can download and install a new version itself on macOS, from the Windows installer,
  and as a Linux AppImage; for the Windows zip and the Linux deb, rpm and tarball, download it
  from the Releases page, or upgrade through Homebrew or winget.
- The embedded terminal is a real shell, and Git hooks, filters, and shell startup files
  can run code. Only open repositories you trust.

NiceGit is an independent project and is not affiliated with any other Git client.

## Contributing

Bug reports and focused pull requests are welcome. Please include your operating system
and version, the NiceGit version, and steps to reproduce with a disposable repository, and
remove private paths, repository content, and credentials from screenshots and logs.

- [Contribution guide](CONTRIBUTING.md)
- [Security policy](SECURITY.md)
- [Changelog](CHANGELOG.md)
- [Release checklist](docs/RELEASING.md)

## License

Copyright (c) 2026 Daniaal. Licensed under the [MIT License](LICENSE), which permits use,
modification, redistribution, and commercial use as long as the copyright and license
notices are kept. Dependencies keep their own licenses; see
[Third-Party Notices](THIRD_PARTY_NOTICES.md).
