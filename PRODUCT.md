# Product

<!-- impeccable:product-schema 1 -->

## Platform

desktop

A native desktop application for macOS, Windows, and Linux, written in Rust with egui (eframe). One design language across all three systems; not a web page or a web-wrapped shell.

## Users

Two audiences, with newcomers first:

- **People new to Git** opening their first repository, making a first commit, publishing a branch, or recovering from a mistake. Every flow must be understandable to them: when clarity for a newcomer and density for an expert conflict, clarity wins.
- **Professional developers** who live in the app all day: reviewing and staging changes line by line, following history across many branches, rebasing and resolving conflicts, and working across several repositories and worktrees, often alongside coding agents (Claude Code, Codex, Cursor) running in those worktrees.

## Product Purpose

NiceGit puts a person's repositories, branches, worktrees, history, and changes in one window, so everyday Git work (and the occasional rescue) can be done by seeing and clicking rather than remembering commands. Success is a newcomer completing their first commit and push without outside help, and an experienced developer choosing NiceGit over a paid client for daily work.

## Positioning

- **Free, with no account.** No subscription, paid tier, feature gates, or sign-in. Nothing is sent anywhere except by Git itself and an optional daily check for a new version.
- **Safe by design.** Destructive actions confirm first, check that the branch, commit, or remote shown is still the one they will change, and can usually be undone; lost work can be recovered.
- **Fast and native.** Built in Rust; opens and refreshes quickly even on very large repositories.
- **Built for agent worktrees.** Linked worktrees and the coding agents working in them are first-class: visible in the sidebar and graph, with their changes and locks.

## Operating Context

- Used for long sessions beside an editor, a terminal, and often coding agents; also opened briefly to check state or fix a problem.
- Typical window around 1440 points wide with both sidebars and the Changes panel open, leaving the commit graph under 500 points; must also work in narrow windows (every toolbar button stays visible, shown as an icon when space is short).
- Works with the person's existing Git configuration, remotes (GitHub and other hosts, including Enterprise), external diff and merge tools, and the GitHub CLI for pull requests and issues.
- Includes a built-in terminal, file editor, and conflict editor.

## Capabilities and Constraints

- Full everyday Git workflow: open, clone, create; stage and unstage files or individual lines; commit, amend, stash; branches, tags, remotes, worktrees, submodules, LFS, GitFlow; merge, rebase (including interactive), cherry-pick, revert, reset, bisect; blame and file history; undo and recovery; profiles with their own tabs and commit identity.
- Interface built with egui, an immediate-mode toolkit: everything is drawn by the app, with accessibility through AccessKit. Interaction is verified with egui_kittest interface tests that click and type through the real window.
- Translated into German, French, Spanish, Brazilian Portuguese, Japanese, and Simplified Chinese; every new string needs all six.
- Several colour themes (Classic, Blossom, Mint, Lavender, Peach, Sky) in light and dark, and four graph colour sets including colour-blind safe.
- Correctness and safety rules for Git operations are recorded in `AGENTS.md` and are binding.
- Preview software under active development; not affiliated with GitKraken.

## Brand Commitments

- Name: **NiceGit**.
- Voice: plain and friendly. Plain-English sentences that say what Git will do, no jargon without a reason, a little warmth. Buttons and confirmations name the actual operation and its effect.
- Mascot: **Sprig**, a small green sprout used in the first-run tour, empty states, and themes.
- Open source under the MIT License.

## Evidence on Hand

- Screenshots in `docs/images/` (for example `docs/images/nicegit-blossom-light.png`) and a project website at https://daniaalnadir.github.io/NiceGit/.
- Feature documentation in `README.md` and `docs/FEATURES.md`; GitKraken parity notes in `docs/PARITY.md`.
- No testimonials, user counts, benchmarks, or press to quote; do not invent any.

## Product Principles

1. **Newcomers first, experts never slowed.** Explain in place, and keep power reachable without getting in a beginner's way.
2. **Never surprise someone with their own work.** Say exactly what will change, re-check before acting, and offer a way back.
3. **Show, don't make them remember.** State is visible (branch, changes, what's ahead or behind, why something is unavailable) rather than left for the person to work out.
4. **Calm and fast.** The window stays quiet and responsive during long working sessions; nothing waits on the network unless asked.
5. **Theirs, not ours.** No accounts, no tracking, and no changes to their repositories or Git settings they didn't ask for.

## Accessibility & Inclusion

- Screen reader support through AccessKit; controls need accessible names (interface tests query by them).
- Settings for larger text and reduced motion, a colour-blind safe graph palette, and full keyboard shortcuts (Command on macOS, Ctrl elsewhere).
- Six interface languages, plus system fonts for non-Latin scripts in commit messages and file names.
