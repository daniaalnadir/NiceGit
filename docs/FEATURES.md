# NiceGit Feature Guide

NiceGit is a free Git client for macOS, Windows, and Linux, built with Rust. The goal is to make the everyday GitKraken-style workflow available without paid seats or feature gates.

**Status: 2.14.0 preview.** A working desktop client under active development, not
a drop-in replacement for every GitKraken feature. Back up important work before
trying history-changing operations. NiceGit is an independent project and is not
affiliated with GitKraken.

## Requirements

- Downloads are available for macOS 11 or newer, Windows 10 or newer (64-bit), and
  x86_64 Linux. See the [README](../README.md#download).
- Building from source needs Rust 1.95 or newer, and on Linux the development packages
  listed in the [README](../README.md#build-from-source).
- Git available on your PATH. GitHub CLI (`gh`) is optional, needed only for the
  GitHub pull-request and issue sidebar; sign in using `gh auth login` yourself.
- Cargo downloads dependencies on the first build. NiceGit has no paid tier.

Start from a clone of this repository and run the commands below from its `rust/`
folder. Keyboard shortcuts written with Command use Ctrl on Windows and Linux.
See [Contributing](../CONTRIBUTING.md), [Security](../SECURITY.md), and
[Publishing](RELEASING.md) for development and release guidance.

## Current Features

- Open any local Git repository.
- With no repository open, a welcome screen offers Open repository, Clone repository, and
  Create repository, the same as the Repository menu; it lists up to eight recent repositories
  whose folders still exist, which open on a click, and says that folders can be dropped onto
  the window. A tip card shows one of NiceGit's tips, and Next tip cycles through them. The
  command palette's Show a tip shows the next tip as a notice.
- Find repositories in a folder, from the Repository menu or the command palette, to add many
  at once, as Sourcetree's folder scan does. The search runs in the background with a Cancel
  button. It looks up to five folders deep, skips hidden folders, node_modules, target, and
  similar build folders, and never follows symbolic links; a repository's own folders are not
  searched for more repositories. It lists up to 1000 repositories, all checked, as paths
  relative to the folder. Add to Recent adds the checked ones (at most the 30 Recent keeps), and
  Also open them as tabs opens them too. Dropping a folder that is not a repository offers to
  look inside it.
- Initialize repositories with a chosen first branch name, an optional README, and an optional
  first commit. A folder that is already a repository is refused rather than reinitialized, so
  open it instead.
- Configure a repository-local commit identity.
- Add remotes through Repository Settings.
- Read, add, edit, and remove this repository's own Git settings from Repository > Git settings
  (also in the command palette). Keys with several values are shown read-only, and a change is
  refused if the setting changed after it was shown. Global settings are shown read-only.
- Clone repositories from a remote URL or local path.
- Clones go into a default folder: set it under Clone into in Settings, or let NiceGit remember the parent folder of your first clone. The Clone dialog then fills in the destination from the repository's name.
- Pick one of your GitHub repositories when cloning, through the GitHub CLI (`gh`), including GitHub Enterprise hosts listed in Settings.
- The Clone dialog's Options section clones only the latest commits (a number you choose), downloads file contents only when they are needed (a partial clone), or checks out only the folders you list. The defaults are a plain full clone. A shallow checkout offers Fetch full history, and a sparse one offers Show all folders, in the Repository menu.
- Run Git operations in the background with a busy indicator.
- View local and remote branches.
- Browse linked worktree folders and branches, and open another checkout from the sidebar.
- Open a worktree, show it in the file manager, or copy its path from the worktree context menu.
- Create a linked worktree for an existing local branch from its context menu, on a new branch from any branch or commit ("New worktree from here…", "Create worktree here…"), or at a detached commit.
- Start a coding agent from Agents (Repository menu, command palette, or the Worktrees window):
  describe a task, choose Claude Code (`claude`), Codex (`codex`) or Cursor (`cursor-agent`), and
  the branch or commit to start from. NiceGit creates a worktree on a new `agent/…` branch named
  after the task, opens it, and runs the agent in a new tab of the built-in terminal, through a
  login shell so your PATH applies; the task reaches the agent exactly as typed. When the agent
  exits, the tab keeps a shell. The task is saved in the worktree's own Git folder, so it is
  removed with the worktree. The window lists every agent worktree, newest first, with its task,
  uncommitted files, and the commits, files and lines it has added since its starting branch,
  and offers Open, Review changes, Merge into the current branch, Create pull request, and
  Discard, which removes the worktree after saving its uncommitted files as a snapshot.
- See every worktree's state at a glance: the sidebar shows each worktree's changed-file count, a lock, and a robot for worktrees made by coding agents (Claude Code, Codex, Cursor); the Worktrees window adds the HEAD commit, staged, changed, untracked and conflicted counts, and ahead/behind. The status refreshes in the background every few seconds.
- Switch worktrees from the toolbar's Worktree picker or the command palette ("Open worktree …"). Branches checked out in another worktree carry a folder mark on the graph, and a detached worktree's commit is labelled with its folder.
- Lock a worktree (with a reason) and unlock it, move it to another folder, and repair its links, from the Worktrees window or the sidebar.
- Keep separate commit-message drafts for each checkout across app restarts, stored in local preferences (not sent to a server).
- Filter local branches, remote branches, and tags by name in the sidebar.
- See commit history with a parent-linked branch and merge graph.
- See the working tree connected to its actual HEAD in the graph, even when another branch has newer commits.
- Browse changed files as an expandable folder tree or a flat path list. A folder's right-click
  menu stages, unstages, or discards everything in it.
- Load older history and search loaded commits by message, author, hash, or reference.
- Choose which branches the graph shows from the "Branches shown" menu in the history header:
  all branches (the default), local branches only, or the current branch and its upstream. A
  note above the graph says what is shown, with a link back to all branches. Searching all
  history still covers every branch. Individual branches can also be hidden from the graph
  from their right-click menu, in the sidebar or on the graph's branch label. Commits that
  other shown branches reach still appear, and hidden branches are remembered for each
  repository. "Show only this branch" in the same menus shows one branch and HEAD alone,
  ignoring the branches menu and hidden branches; the note above the graph names it, with a
  link back to the whole graph. The choice is remembered for each repository.
- Filter the commit history from the header's Filter menu by author, or by a file or folder
  in the repository, or both. The author is matched as plain text, without regard to case,
  against the author's name or email. The path is matched as `git log -- <path>` matches it, so
  the commits that touch it are shown, with Git's default history simplification. The graph
  shows only the matching commits, and a note above it says what is filtered, with "Clear
  filters" to show everything again. HEAD stays in the graph only when it matches. The filter
  applies whatever the branches shown are, and it is not remembered across restarts.
- Choose what the graph draws from the header's Show menu, which changes nothing in Git. "Remote
  branch labels" hides labels such as `origin/main`; a local branch that tracks one keeps its
  label, and the commits stay in the graph. "Tag labels" hides tag labels. "Stashes", on by
  default, draws each stash as a row directly above the commit it was made on, when that commit
  is loaded: an amber tile joined to that commit by a curved line, with its short hash and its
  message ("WIP on main" for a stash saved without one). Clicking the row selects the stash, as the
  sidebar does, and lists its files in the inspector. Stashes are not drawn while a filter is
  on, and Up and Down skip them. The choices are remembered across restarts.
- Review staged and unstaged file changes.
- Filter changed files by path in the Changes panel once there are more than a few: type a few words, or press Command-Shift-L, and both lists show only matching files. Stage all and the other bulk buttons still act on every file, and say so while a filter is on.
- Inspect color-highlighted diffs for staged, unstaged, and untracked files.
- Open a changed file in the diff tool Git is set to use (`diff.tool`) from its Changes panel menu, as `git difftool` does. The tool opens beside NiceGit, which does not wait for it. Without one, the item is disabled and says how to set one.
- Search diffs with previous/next matching-line navigation and Command-F.
- Select a commit to inspect its metadata, changed files, and patches in a persistent side panel. The inspector also lists the branches that contain the commit, the first tag that includes it, and any Git notes attached to the commit.
- Read the complete commit message, including multiline descriptions, in the inspector.
- Issue references in commit and stash messages are links: `#123` opens the issue on the origin remote's host (GitHub, GitHub Enterprise, GitLab, or Bitbucket), GitLab's `!123` opens the merge request, and Azure DevOps' `AB#123` opens the work item. Settings > Issue links turns these off, and adds custom rules: a regular expression, and an address with `$0` to `$9` for its matches, such as `https://example.atlassian.net/browse/$1` for `JIRA-7`. A rule can apply only to repositories whose remote address contains some text. Links are underlined; hovering shows the address, and a click opens it in the browser.
- Browse every file in a commit's tree from the inspector's All files view, as a folder tree. Choose a file to read it as it was at that commit, read-only, with its lines numbered; binary files show their size, and files over 2 MB wait for Open anyway. A file's menu offers its history, blame at the commit, opening it on GitHub or GitLab, saving a copy, and copying its path. Changed files returns to the commit's changes.
- Restore a file from a commit's changed-file list to that commit's version, or to its
  version before the commit, then review and commit the staged result.
- Amend the last commit with staged changes from the commit panel, with a warning when it
  is already on a remote.
- Add trailers from the commit box's menu: Signed-off-by from your Git identity, and
  Co-authored-by from recent authors (the current user and bots left out). The menu edits
  the description text, so the exact lines show before you commit.
- Conventional Commits help above the summary: a type menu (feat, fix, and nine more, each
  with a one-line description), a scope field, and a Breaking toggle. They write the prefix
  into the summary itself, so the summary stays the only copy of the message. Settings, under
  Committing, sets it to Off, Automatic (the default, on when at least five of the last
  twenty non-merge commits use the convention), or Always. Automatic also hints that the
  repository uses the convention while a summary has no type.
- The summary shows a character count past 50 characters, in a warning colour past 72, and
  never blocks a commit.
- Skip Git hooks for a commit from the commit box's options menu (the gear beside Add
  trailers). The note under the Commit button shows while it is on, and it resets after each
  commit. Skipping passes `--no-verify` to the commit, amend, or Commit and push, and also
  skips the pre-push hook for Commit and push. When a pre-commit or commit-msg hook stops a
  commit, the notice shows Git's output and offers Commit without hooks, which makes the same
  commit once with hooks skipped if the branch and HEAD have not changed.
- Sign or leave unsigned a single commit with "Sign this commit" in the same options menu. It
  appears only when the repository has a signing setup (a signing key, `gpg.format`, or
  `commit.gpgSign`), starts from `commit.gpgSign`, and resets after each commit. It applies to
  the commit, amend, Stage all and commit, and Commit and push. When Git cannot sign a commit,
  nothing is made and the notice explains the signing setup, with Git's message below it.
- An empty commit message starts from the repository's commit.template, with comment
  lines removed. As with Git, an unedited template cannot be committed.
- Show diffs side by side (old left, new right, long lines wrapped) or in one column; the
  choice is remembered.
- See what a merge or rebase would do before confirming it: already up to date, a
  fast-forward, a clean merge with the number of files that would change, or the files
  expected to conflict. Rebase predictions are marked as estimates.
- Refresh automatically when files, staging, branches, or tags change outside NiceGit,
  such as edits in another app or commits and fetches in a terminal (Settings to turn off).
- Resize the repositories column and the branches sidebar by dragging their dividers;
  double-click a divider to restore its default width. Widths are remembered.
- Undo steps back through the last 20 NiceGit actions that moved the current branch (commit,
  amend, reset, merge, rebase, cherry-pick, revert, or pull), deleted branches, or deleted
  stashes, and Redo steps forward again, from the toolbar or the command palette. The arrow
  beside Undo lists the steps it will take back. A restored stash comes back as the newest one.
- Clean up branches (Repository > Clean Up Branches): delete local branches merged into the
  current branch, and optionally unmerged ones with no recent commits, as one undoable step.
- Search file contents (Option-Command-F, or "Search files in this commit" in the graph):
  find literal text in tracked files at any commit or in the working files, and open blame at
  a match.
- Find the commit that introduced a bug with bisect: start from a known-good commit in the
  graph, then mark each checked-out commit good, bad, or skipped until NiceGit names the
  first bad commit.
- Save commit identities as profiles (name, email, optional signing key) and apply one to
  a repository from Repository Settings or the command palette.
- A repository's Identity menu lists its saved profiles, marks the one its commits use, and
  applies a chosen profile the same way Repository Settings' Apply does; Manage identities opens
  the Saved profiles section. The commit box shows "Committing as" with the author it will use,
  or warns when no identity is set.
- Settings (Command-comma): System, Light, or Dark appearance; a Classic theme or one of five
  pastel themes (Blossom, Mint, Lavender, Peach, Sky), each with light and dark variants, shown
  as miniature windows to choose from. A pastel theme paints the window behind the cards in a
  soft gradient between two hues, tints every surface and the accent, and recolours Sprig.
  Graph colours are Standard, colour-blind safe, Muted, or Pastel, whose first line takes the
  pastel theme's own hue. Settings also holds the default diff options.
- Choose how NiceGit handles updates in **Settings → General**. When checks are enabled,
  NiceGit checks GitHub daily for a newer stable release. **Check now** also works when
  scheduled checks are off. Checking alone never requests an immediate installation.
  - **Notify me** shows a notice before downloading a package.
  - **Automatically download** fetches the package in the background. You decide when
    to install it. NiceGit clears its temporary download cache on exit.
  - **Automatically install on quit** prepares the update in the background and
    installs it when you quit. This is the default for new installations. Older
    preferences keep notification mode and respect disabled checks.
  - Direct macOS downloads use Sparkle on macOS 12 and later. Sparkle checks the
    signed NiceGit feed and verifies the download before extraction. **Check now**
    opens Sparkle’s native window. On macOS 11, use the releases page.
  - Windows MSI and Linux AppImage installations use NiceGit’s built-in updater.
    It checks SHA256SUMS.txt after download and rechecks the file before installing.
    Homebrew, portable and distribution-managed installations keep their manual paths.
- **What’s New** opens from the small notice after an upgrade, the Help menu, Settings or
  the command palette. Highlights and release notes are bundled with the running version.
  Opening or dismissing the notice acknowledges that version.
- Settings also links Report a problem, which opens a new bug report with NiceGit's version, your operating
  system and its architecture, and the template's sections filled in, and Request a feature.
  Both are in the command palette too. Neither includes repository paths or names.
- Desktop notifications: while the NiceGit window is not focused, an action you started that
  took at least two seconds says it finished or failed, with the repository's name and the first
  line of any error. A background fetch that brings commits onto the current branch's upstream
  says how many, and a finished clone names its folder. Turn this off under Settings > General.
- GitFlow (Repository > GitFlow): set up, start feature, release, and hotfix branches, and
  finish them with no-fast-forward merges and version tags, compatible with git-flow.
- Git LFS (Repository > Git LFS): see tracked patterns and LFS files, including files whose
  content has not been downloaded, and track or untrack patterns.
- Git LFS locks: the Git LFS window lists the locks the remote holds, with each owner and
  age, and unlocks your own. A lock another person holds can be force unlocked after a
  confirmation. Files that a tracked pattern stores with LFS get Lock file (LFS) and Unlock
  file (LFS) in the Changes panel and commit file menus. Locks need Git LFS installed and a
  remote whose LFS server supports locking.
- Move through the commit graph with the Up and Down arrow keys; Escape clears the
  selection. Home and End jump to the top and bottom of the loaded history, and Go to HEAD
  (Shift-Command-H) selects the checked-out commit from anywhere; the command palette also
  has Go to upstream, which selects the current branch's upstream commit when it is loaded.
- Drag a branch (from the sidebar or a graph label) onto the current branch in the sidebar
  to merge it in or rebase onto it, after confirming.
- Command-click commits in the graph to select several, then cherry-pick them together,
  oldest first. Squash… and Drop… open the interactive rebase window with the selected
  commits arranged, so you can review them before clicking Rewrite commits. Revert… undoes
  them with new commits, newest first, in one sequence.
- Drag a commit (or the marked commits, when the dragged one is marked) from the graph onto a
  local branch to cherry-pick it. Dropped on the current branch, after the usual confirmation;
  commits it already has are left out. Dropped on another local branch, NiceGit confirms the
  checkout first, then asks to cherry-pick once the branch is checked out. Remote branches and
  tags are not drop targets.
- Undo a discard from the Changes panel: the file's staged and unstaged versions are
  saved before discarding and restored exactly, until the file changes again.
- See submodules in the sidebar with their state (not checked out, at the recorded commit,
  or on another commit, and whether they have uncommitted changes); open one, or check out
  its recorded commit.
- Manage submodules in the Submodules window (toolbar or command palette): add one from a
  URL at a path inside the repository, optionally on a branch; update all to their recorded
  commits; sync their URLs from .gitmodules; or remove one. Adding and removing stage the
  .gitmodules and gitlink changes for commit. Removal deletes the checkout, keeps the module's
  Git data in .git/modules, and is refused while the checkout has uncommitted or ignored files.
- See whether a commit's GPG or SSH signature is verified, untrusted, bad, or cannot be
  checked on this computer, in the commit inspector.
- Hide whitespace-only changes in any diff; the choice is remembered.
- Colour the code in diffs by its language, from the file's extension (or its shebang line
  when it has none), with the colours of a light or dark theme. Added and removed lines keep
  their tint. Turn it off under Settings > Diffs > Syntax highlighting. Diffs over 10,000 lines,
  and files over 1 MB, stay plain.
- Choose 3, 10, or 25 context lines, or the whole file, for every diff; line staging works with
  each. File history, blame, and compare follow the setting too.
- Compare changed images side by side with their dimensions and file sizes.
- Recover lost work from Repository > Recover Lost Work: every position HEAD has had,
  with commits on no branch marked, and a branch can be created at any of them.
- Tip history from a branch's menu (sidebar or graph label) lists every commit that branch has
  pointed to, newest first, from its own reflog. A branch can be created at any entry, and for
  the current branch an entry can be reset to, with the usual reset confirmation.
- Insights from Repository > Insights (also in the command palette) is a read-only window
  on the history: commits over time as a bar chart (by day for 30 days, by ISO week otherwise),
  authors with commits, lines added and removed, and last activity (mailmap merges one person's
  addresses), the most changed files, which follow renames to their newest name, and the top-level
  folders. The period is 30 days, 90 days, 1 year (the default), or all time, and the read covers
  this branch or every branch. It reads in the background with a Cancel, and it covers the newest
  20,000 commits at most.
- Stash only selected files (including untracked ones) from the Stashes window.
- Remove a linked worktree, optionally deleting its merged branch. A worktree with changes is removed only after NiceGit saves its files as a snapshot (Repository, Snapshots), and only if its files still match what the confirmation showed. Forget worktrees whose folders were deleted.
- Command palette (Shift-Command-P) for repository actions, branch switching, and recent
  repositories, with fuzzy matching.
- Go to file (Command-P, Control-P elsewhere) finds a tracked file by name, with fuzzy matching
  and file names ranked first. Enter opens its file history, Command-Enter its blame, and
  Option-Enter (Alt-Enter elsewhere) the built-in editor. Up and Down move through the matches,
  and Escape closes the finder. The right-click menu also reveals the file or copies its path.
- Search every branch's history by message, author, or code change (Shift-Command-F),
  including commits not yet loaded in the graph, or paste a commit ID.
- Interactive rebase from a commit's context menu: drag to reorder, and pick, reword,
  edit, squash, fix up, or drop each commit, with a warning for commits already on a remote.
  Edit stops the rebase after that commit so you can change its files; Continue folds in
  what you have staged. A row whose choice is not Pick says what that choice does.
- Split commit from a commit's context menu on the current branch: check the changes (whole
  files or single hunks) that go into the first of two new commits, give each commit its own
  message, and Split rewrites the commit and the commits after it. The working tree and index
  are not touched, the original author and date are kept, and Undo puts the branch back. A
  commit already on a remote is flagged, since splitting it means a force-push. Merge commits
  cannot be split.
- Compare any commit with the working files, or two commits with each other (mark one,
  then compare from another), with a changed-file list and per-file diffs. A branch's
  right-click menu compares it with the checked-out branch: the commits only each side has,
  and Changed files… lists what merging the branch would change.
- Blame a file (working version or at a commit), with author, age tinting, an
  ignore-whitespace option, and each line's commit change one click away. Commits listed in
  `.git-blame-ignore-revs` are skipped by default. A line's
  right-click menu blames the file before that line's change ("Blame before this change"),
  and Back returns to the newer blame. "History of these lines" lists every commit that
  changed a group of consecutive lines from one commit, each with its change to just those
  lines.
- Rename or remove remotes and edit their fetch URL in Repository Settings. A separate push URL
  can be set, changed, or cleared so pushes use the fetch URL.
- Push a tag to a remote, or delete it from a remote, from the tag's context menu.
- Push all local branches to a remote from the remote's right-click menu in the sidebar ("Push
  all branches to <remote>…"). A confirmation lists each branch with its short tip. Each branch goes to the
  branch of the same name on the remote; a remote branch is only fast-forwarded, never forced,
  and tags are not pushed. A branch the remote refuses is named, and the others still go.
- Ignore untracked files from the Changes panel: the exact path or its extension in
  `.gitignore`, or only on this computer via `info/exclude`.
- Show a file's history, following renames, from a changed file's context menu in the
  commit inspector or the Changes panel; review each commit's change to it and restore
  an earlier version.
- Stage, unstage, and commit changes.
- Create and checkout local branches.
- Rename branches and delete merged branches from their context menu. Deleting the checked-out
  branch switches to main (or master, trunk, develop, or another local branch) first, and only
  when the branch is merged into it.
- Double-click a branch label in the graph, or a branch in the sidebar, to check it out.
- Command-click local branches in the sidebar to select several, then delete them together
  from the context menu. Escape clears the selection; the current branch cannot be chosen.
- Create local tags from commits, inspect their targets, and delete local tags.
- Create local tracking branches from remote branches.
- Publish new branches to a chosen remote and set their upstream.
- Fetch, pull, push, and refresh from the toolbar. The toolbar spans the top of the window and
  always shows every button, with labels while there is room and as icons in a narrow window.
  It starts with the Profile picker, also shown when no repository is open.
- Fetch a single remote from its right-click menu in the sidebar, instead of every remote.
- Pull brings the upstream's commits in by the strategy Settings chooses: Follow Git's settings
  (the default, which reads `branch.<name>.rebase`, `pull.rebase`, and `pull.ff`, and only
  fast-forwards when none is set), Fast-forward only, Merge, or Rebase. The Fetch and Pull menu
  also has Pull (merge) and Pull (rebase), each run once. Merges and rebases that conflict stop
  for resolution, and Continue or Abort finish or cancel them. Undo reverses a completed pull.
- With fast-forward only, when the branch and its upstream have both moved on, Pull explains
  why it stopped and offers Merge or rebase… to integrate the upstream's commits.
- Show outgoing and incoming commit counts against the configured upstream.
- Keep recently opened repositories in the Repositories column, under Recent repositories. It
  lists the 30 most recent that are not open as tabs, newest first, each with its parent folder
  and when it was last opened. Click a row to open it. A folder that is gone, or is no longer a
  Git repository, is greyed with "Folder not found" and cannot be opened. Hovering a row shows
  a × to remove it from the list, and its right-click menu also removes it, copies its path, or
  shows it in the file manager. Remove missing forgets every missing folder, and Clear all…
  asks first. Removing only forgets the entry; no folder is deleted. Repositories whose folder
  is gone, or is no longer a Git repository, are forgotten automatically when NiceGit starts and
  whenever the list is shown. The section collapses under its header, and the choice is kept
  between launches. With the Repositories column hidden, the button at the top left of the
  branches sidebar shows it again, and the repository menu's Recent repositories submenu opens
  a recent repository directly.
- Refresh repository state when returning to the app, unless an operation or review dialog is active.
- Save, apply, pop, and delete stashes, including untracked files. Pop removes the
  saved stash only after applying succeeds; failed applies retain it. The Stash dialog can
  keep staged changes in place (Keep staged changes) and leave untracked files out (Include
  untracked files, on by default); both choices are remembered. Stash only staged changes
  saves just the staged changes, leaving unstaged and untracked changes in place; it is
  refused while nothing is staged, and while a file has both staged and unstaged changes,
  since Git cannot stash only the staged part of such a file. Create branch from stash…
  in a stash's right-click menu makes a branch at the commit the stash was made on, applies
  the stash there, and removes it once it applies.
- Rename a stash from its right-click menu or the Stashes window. The stash keeps its commit
  and changes, and moves to the top of the list.
- Stash selected lines of an unstaged file, or one change from its hover button (Stash this
  change), with an optional message. Only those lines leave the file; its other changes and
  the index stay as they were, and the stash holds just that file. Added and deleted files
  are stashed whole. Git refuses Apply and Pop over a file that still has other unstaged
  changes; the notice then offers Apply into my changes, which puts the stashed lines back on
  top of them, and removes the stash for Pop. It is refused if the lines no longer fit the file.
- Preview a stash's tracked and untracked changes before applying it. Selecting a stash lists
  its files in the inspector; click one to see just its changes, or restore that file from the
  stash.
- Merge or rebase from branch context menus; cherry-pick from commit context menus.
- The Merge confirmation can always create a merge commit, or squash the branch's changes into
  the staged changes so you can commit them as one new commit. A squash that would conflict is
  refused, so you can merge normally and resolve the conflicts.
- Continue or abort interrupted operations after resolving and staging conflicts.
- Edit UTF-8 text conflicts in-app, with marker checks and external-edit protection.
- Compare base, current, and incoming conflict versions alongside the editable result.
- Resolve whole-file conflicts by keeping either side or deleting the file, including binary files.
- Take either side of a conflicted file from its right-click menu in the Changes panel, or of
  every conflicted file at once from the Resolve all menu beside Continue and Abort.
- Resolve a conflicted file in the merge tool Git is set to use (`merge.tool`), from its Changes panel menu or the conflict editor. NiceGit refreshes when the tool closes, and it refuses while the built-in editor has unsaved text. Without a merge tool, the item is disabled and says how to set one.
- Remember conflict resolutions (Git's `rerere`): the conflict editor's checkbox turns it on or off for the repository, and the command palette has the same toggle. When Git reuses a recorded resolution, the file is marked "Resolved from memory" in the Changes panel, the editor asks you to check it, and the notice after a stopped merge or rebase says how many were reused. Git leaves such files unmerged until you stage them. A file whose markers you removed by hand, and have not staged, is also marked.
- Custom actions: add your own commands in Settings under Custom actions (or Repository > Manage custom actions…), each with a name, a program, arguments, and a scope. Repository actions appear in the Repository menu and the command palette, commit actions in a commit's right-click menu, and file actions in the Changes panel and an inspected commit's file menu. Arguments are split like a shell splits them, with quotes and backslash escapes, but no shell runs: the program starts directly in the repository folder, and placeholders such as `{branch}`, `{sha}`, `{short_sha}`, `{file}`, and `{file_path}` fill in one argument each, so a file name with spaces or `;` stays one argument. Each action can show its output in a window and ask for confirmation first, which shows the exact command. The repository refreshes afterwards, and a notice says whether the action finished or what it reported on failure.

## Run

```sh
cd rust
cargo run -p nicegit --release
```

## Tests

```sh
cd rust
cargo test --workspace
```

`rust/scripts/test-all.sh` runs the same tests on macOS and Linux at the same time. See
[rust/README.md](../rust/README.md).

## Behavior and Limitations

- Trust prompt for repositories with their own Git settings. A repository's local
  configuration can name programs that Git runs during its automatic reads (for example
  `core.fsmonitor`, which runs on every status check, or `core.sshCommand` and diff drivers).
  NiceGit reads those settings before it reads the repository, and when it finds any, it asks
  "Trust this repository?" and lists them with the file that sets each one. Nothing runs until
  you choose "Trust and open"; "Don't open" closes the tab and leaves Recent unchanged. Dismissing
  the prompt counts as "Don't open". A trusted repository is remembered with those exact settings,
  so it opens without asking again, and a change to them asks again. The standard Git LFS filters
  and a boolean `core.fsmonitor` are not reported. Your global and system settings are never
  reported.

The toolbar's Undo and Redo cover the actions listed under Current Features and step through
the last 20 of them in turn. A new action ends the redo steps, and a change made outside
NiceGit stops the chain: the next Undo is refused, and the older steps are dropped. For a
commit, Undo uses soft reset and preserves the index and working files; Redo restores that
commit.
Both confirm before changing local history and reject a changed branch or HEAD. This is
not a general undo stack for all Git operations, and it does not persist across restarts.

Restoring a file from a commit replaces only that path, in both the index and the
working tree, and never moves HEAD or changes other files. The confirmation says
whether the file will be replaced or deleted (when it does not exist in the chosen
version); any staged or unstaged changes to that file are lost. NiceGit rejects the
restore when the branch or HEAD changed after the dialog opened, while an operation
such as a merge is unfinished, while the file has unresolved conflicts, when an
untracked or ignored local file or a folder occupies the path, and for submodules.
It verifies afterwards that the file matches the chosen version.

Interactive rebase lists the commits from the chosen commit through HEAD on the
current branch, newest first. Squash and fixup combine a commit into the nearest kept
commit below it; squash keeps both messages. NiceGit writes Git's rebase instructions
itself and stores new messages as Git objects, so a rebase that stops for a conflict
resumes with Continue and can be undone with Abort. It refuses to start with
uncommitted tracked changes, during another operation, when the branch or HEAD changed
since the editor opened, or when the range contains a merge commit. It does not move
other branches, stash automatically, or reorder commits on its own. Apply fixups is the
one exception, and only when clicked: it moves each commit whose subject starts with
fixup! or squash! directly after the earlier commit that subject names, and sets it to
Fixup or Squash, as Git's autosquash does. A commit that names nothing stays where it is,
a commit set to Drop stays dropped, and an amend! commit is left unchanged. The plan changes only until Rewrite commits is
clicked.

Amending checks that the branch and HEAD still match the moment amend was switched on,
and refuses during an unfinished operation. Stashing selected files verifies that only
those files changed. Worktree removal never forces: Git refuses a worktree with
uncommitted or untracked files, and the main worktree and the open checkout cannot be
removed.

Undo is available for the last 20 discards of individual files; renames, conflicts,
folders, and submodules are discarded without undo, and the confirmation says so. Saved
contents are kept as unreferenced Git objects, which Git's routine cleanup removes after
its usual grace period. Checking out a submodule's recorded commit uses Git's normal
submodule update, which refuses to overwrite uncommitted changes and keeps Git's default
protection against local-file transport.

Profiles apply repository-local settings only. A profile with a signing key also turns on
commit signing for that repository; one without a key leaves signing settings unchanged.
Finishing a GitFlow branch deletes it only after every merge succeeds; if a merge stops for
a conflict, resolve and continue it, then check out the branch and finish again, and
completed steps are skipped. Git LFS tracking requires git-lfs to be installed, because
without it Git would commit matching files in full; NiceGit refuses to track until it is.

Undo is offered only while the branch still points where the action left it. Commits and
amends undo softly, keeping their changes staged; soft and mixed resets undo in kind; other
actions undo with `git reset --keep`, which keeps unrelated local edits and refuses to
overwrite any. Edits discarded by a hard reset cannot be restored. Deleted branches come back
at their old commits with their upstream settings, and only if no branch has taken the name.
Branch clean-up never lists the current branch or branches checked out in other worktrees,
selects merged branches only by default, and deletes unmerged ones only after a separate
choice, each atomically against the tip that was listed.

Deleting several selected branches is one undo step. Its confirmation names them and says which
are not merged into the current branch. Nothing is deleted if the checkout has an operation in
progress or any selected branch has moved since it was selected; otherwise a failure stops the
rest and Undo restores the branches already deleted.

Merge previews use Git's in-memory merge and never change files, the index, or refs.
Automatic refresh waits about a second after the last change, skips changes NiceGit's own
actions already refreshed, defers while a review dialog is open, and ignores Git's object
storage, logs, and lock files. NiceGit runs Git with `GIT_OPTIONAL_LOCKS=0` so read-only
commands do not rewrite the index. Bisect checks out commits with a detached HEAD, needs a
clean working tree to start, and returns to the original checkout when it ends.

Signature checks run locally with your Git signing setup and never contact a key server.
NiceGit only asks Git to verify commits whose objects carry a signature; if your Git
configuration prevents verification, the inspector says the signature cannot be checked.
Ignoring whitespace affects what diffs display, never how lines are staged.

Blame, history search, and compare are read-only. Commit search matches text
literally; message and author searches ignore case, and code-change search finds
commits that add or remove the exact text. Comparisons with working files include
staged and unstaged edits to tracked files but not untracked files.

Remote edits, tag pushes, and branch pushes check that the remote's addresses still match what was
shown. Tags are pushed with an explicit refspec and never replace a different tag of
the same name on the remote; deleting a remote tag succeeds only while it still matches
the local tag. A push of all branches refuses if any branch has moved since its confirmation
listed it, naming that branch, and it never forces a branch on the remote.

File history lists up to 200 commits reachable from the current checkout that changed
the file, newest first, and follows renames. Commits recorded under an earlier name
show that name; restoring from them is unavailable because Git restores by path. A
staged rename shows the history of its original path until it is committed.

Open tabs have their own collapsible leftmost repository sidebar, separate from
the branch and remote navigation panel. Its collapsed state persists on restart.
Switch or close individual repository tabs without deleting files or saved commit
drafts. Closing the active tab selects a neighbour; closing the last tab returns
to the repository picker. Open tabs and the last active repository restore on
launch; closing a tab removes it from the saved session.

Workspaces group repositories that open together. The Workspaces menu in the
repositories column saves the open tabs, in tab order, under a name; opening a
workspace adds its folders as tabs, skipping those already open and reporting
missing folders in one notice. Manage workspaces renames or deletes saved
workspaces, asking first before a delete; neither touches folders on disk. The
command palette lists each as Open workspace, followed by its name.

The repository sidebar includes a repository switcher and collapsible Local,
Remote, Worktrees, Tags, Stashes, Pull Requests, and Issues sections. Counts for
local Git data come from the repository. Pull Requests and Issues load open items
on demand from a selected GitHub remote using an installed, signed-in GitHub
CLI (gh). NiceGit reuses that authentication and does not store a separate token.
The sections support open/closed/all state selection (plus merged PRs), filtering
loaded titles/authors/numbers, refresh, cancellation, links to GitHub, and loading up to
1,000 items in batches of 100. Counts reflect loaded items, not a server-side total.
GitHub Enterprise Server hosts can be listed in Settings, and their remotes then work like
github.com remotes, including gh-based lists that use your `gh auth login --hostname` sign-in.
A pull request row's right-click menu has View details…, which opens a read-only window for it. The window
has its header (title, number, state, author, base ← head, additions and deletions, file count, and
Open in browser), and four sections: Description (the body as plain text), Checks (each with its state
and an Open check link, for links to the repository's host or its GitHub Actions pages), Conversation
(reviews and comments, oldest first), and Files (paths with additions and deletions). Refresh reads it
again, and closing the window stops the read. Nothing in it runs, and nothing opens unless you click a link.
The window's Review… button opens a confirmation that names the repository, number, and title. Choose Approve,
Request changes, or Comment, and write the comment (required for the last two). Approve and Request changes are
off for a pull request you wrote. Merge… opens a confirmation with a choice of merge commit, squash, or rebase, and
shows the head and base branches. Merge… is enabled only for an open pull request that is not a draft and that
GitHub reports as mergeable. The merge runs only if the head commit is still the one shown, and a changed head is
refused before anything is merged. Each action runs only after you confirm it, and it never deletes branches or
uses admin or auto-merge.
A pull request's right-click menu also has Check out locally…, which fetches the pull request into a
new local branch and switches to it. The dialog suggests `pr/<number>-<title>` and lets you
change it, and the name is checked as you type. The branch is created at the pull request's head
and gets no upstream, since the pull request may come from a fork. Checkout needs a clean working
tree, and it is refused if the remote's address has changed or if a branch with that name already
exists and points elsewhere. Nothing is stashed.
An issue's right-click menu has Start work…, which creates a branch for the issue and switches to
it. The dialog suggests `<number>-<title>`, such as `12-login-fails-on-safari`, and lets you change
it, with the name checked as you type. The branch starts at the checkout's HEAD by default, or at
the remote's default branch, which NiceGit reads from GitHub when the dialog opens. A default branch
that has moved since it was shown is refused, and so is a name that already exists, with a message
to check that branch out instead. The branch gets no upstream, nothing is pushed or fetched, and
the same checks as Create and checkout branch apply: the working changes are carried across, and
the branch is not made while a Git operation is unfinished or the built-in editor has unsaved text.
Pull requests and issues are GitHub-only. Remotes on GitLab (gitlab.com, and self-hosted
servers listed under GitLab in Settings), Bitbucket (bitbucket.org), and Azure DevOps (dev.azure.com,
ssh.dev.azure.com, and visualstudio.com addresses) get browser links only, as described below;
NiceGit makes no API calls for them and stores no token.

Azure DevOps pull requests use a personal access token. Save one under Settings for an organization
(dev.azure.com/<organization>), and NiceGit uses it only for that organization. The environment
variable `AZURE_DEVOPS_EXT_PAT` is a fallback, and it is sent only to the organization named by
`AZURE_DEVOPS_ORG` (compared without case); for any other organization, NiceGit sends no token. Tokens
are kept in NiceGit's settings folder, readable only by you.

The Launchpad (Repository menu, or the command palette) lists open pull requests and GitLab merge
requests across every repository open as a tab, and across a saved workspace's folders when you
choose one under Include workspace. A GitHub origin is read through `gh`, with one read-only
`gh pr list` call per repository; a GitLab origin (gitlab.com, or a self-hosted server listed under
GitLab in Settings) is read through `glab`, with one read-only `glab mr list` call. Four repositories
are read at a time in the background. Requests fall into Needs your review (a review requested from
you, not from a team), Yours, and Other open, each newest first. A row shows a GitHub or GitLab
marker, the repository, number (#12 for GitHub, !12 for GitLab), title, draft and review state,
author, when it last changed, who was asked to review, and the check totals, with Open in browser.
Check out switches to the repository and opens the same dialog as Check out locally; it is offered
for GitHub pull requests only, and is disabled for GitLab merge requests. GitLab rows show no
review decision, because the list does not report approvals. A repository whose origin is not on
GitHub or GitLab, or where gh or glab is missing or signed out, is listed under Not available with
the reason. Refresh reads again; closing the window stops reads still running. Nothing polls.

Branch context menus provide checkout, fetch, current-branch pull/push, selected-branch
push to an explicit same-named remote branch with confirmation, an upstream
selector with current-tracking indicators and removal,
worktree creation, branch creation at the selected tip without switching checkouts,
merge/rebase, safe local rename/delete, deleting a remote branch from its remote
(checked against the tip shown and the remote's address, and refused if the remote moved
since your last fetch), and copying the branch name or full commit SHA. They do not yet reproduce every GitKraken action.
The Copy commit link submenu (named Copy GitHub commit link when every remote is on GitHub)
uses an explicitly selected remote and a full commit hash. Remotes on github.com, gitlab.com,
bitbucket.org, dev.azure.com (and Azure DevOps addresses on visualstudio.com), and the GitHub
Enterprise and GitLab hosts listed in Settings are supported;
creating a link neither publishes the commit nor verifies that it already exists on the remote.
Commits, branches, and the files in a commit can also be opened on the remote's host from their
menus (Open on GitHub, Open on GitLab, Open on Bitbucket, or Open on Azure DevOps; Open in browser
when your remotes are on different hosts). With several remotes, you choose which one. Opening does
not check that the commit or branch has been pushed. GitLab links use GitLab's `/-/` pages, Bitbucket
links use its commits, branch, and source pages, and Azure DevOps links use its `_git` repository
pages, with branches and files named in the query.
A remote on one of these hosts has an Open on <host> submenu in the sidebar's right-click menu:
the repository's home page and its pull requests (merge requests on GitLab), plus issues and
Actions on GitHub. The command palette opens the repository and its pull or merge requests (and
Actions on GitHub): from the current branch's upstream remote when it is on a supported host,
else `origin`, else the only such remote.

Create pull request… in a branch's menu, or the command palette's Create pull request on GitHub
entry, opens a dialog for a local branch whose upstream is on a GitHub remote. On a GitLab remote
(gitlab.com, or a GitLab host listed in Settings) the same entries read Create merge request on
GitLab and open the same dialog for a merge request. NiceGit creates the request through your
GitHub CLI login (gh) or GitLab CLI login (glab), so it works for github.com and the Enterprise
hosts listed in Settings, and for gitlab.com and the GitLab hosts listed in Settings. The dialog reads the repository's default branch and fills in the base,
which you can change. The title is the subject of the branch's only commit ahead of the base, or
the branch name in words. The body lists the commit subjects when there are two to twenty of them.
You can edit all three, and choose a draft pull request. A warning appears when the branch has
commits its upstream does not have, since the pull request will not include them. Until the
pull request is created, nothing on GitHub changes. When it is created, NiceGit shows its number
in the notice bar, with an Open button that opens it in your browser. If gh or glab is missing or
signed out, the dialog says how to fix that, with the command to sign in (glab auth login --hostname
followed by the host, for GitLab).
Open in browser instead is the fallback: it opens GitHub's compare page, or GitLab's new merge
request form, and creates nothing.

The status bar shows the current branch's pull request when its upstream is on a GitHub remote,
or its merge request on a GitLab remote, and gh or glab is installed and signed in. It shows the
number (#12 for a pull request, !12 for a merge request) and state (open, draft, merged, or closed).
On GitHub its checks are counted as failing, pending, or passing ones. On GitLab the checks are the
merge request's head pipeline, counted as one check. Clicking it opens the pull request in your
browser, and hovering shows its title and the check totals. On GitHub, the right-click menu also has
View details…, which opens the same detail window as the sidebar. The status is read through gh when a
repository opens, after fetching, pulling, pushing, publishing, or creating a pull request, and
every five minutes while NiceGit is focused. Without gh or glab, or when signed out, the status bar
shows nothing.

Force push… in the current branch's menu replaces the remote branch with yours, for example
after you rewrite commits that were already pushed. The confirmation lists the remote commits
it will remove. The push uses a lease: it is refused, and nothing changes, if the remote
branch moved since your last fetch.

Create lightweight or annotated local tags from a commit or branch menu. Annotated
tags require a message and use the repository's Git identity. A tag can be pushed to a
chosen remote as it is created, with Push to remote in the New tag dialog, or later from
its sidebar menu, and it can be deleted from a remote there. "Push tags to <remote>…" under
the Tags section lists the local tags that remote lacks, then pushes them after you confirm.
Tags the remote already has as a different object are named as skipped and never replaced. An annotated tag can be signed
with "Sign with your signing key", which uses your Git signing setup (user.signingKey and
gpg.format) as `git tag --sign` does; unsigned tags stay unsigned even when tag.gpgSign is
set. Hovering a tag in the sidebar shows an
annotated tag's tagger, date, and message, or a lightweight tag's commit. A signed tag's
signature is checked locally and shown as verified, untrusted, bad, or not checkable, like
a commit's.

Commit menus support revert with confirmation, merge-parent selection, and
conflict Continue/Abort. Revert requires a clean working tree and retains the
original commits.

Cherry-pick asks for confirmation and lets you choose the baseline parent for a
merge commit. The destination branch and HEAD are checked before starting. The
confirmation can also note the original commit in each new message, as
`git cherry-pick -x` does, which suits backporting a fix; the choice is remembered
in Settings. It applies to a merge commit too, where the parent choice has the
same checkbox. A revert does not offer it.

The commit graph and branch context menus offer soft, mixed, and hard reset with a confirmation explaining
the index and working-file effects. Hard reset explicitly warns about losing
uncommitted changes, including obstructing untracked paths. The destination branch
and HEAD must still match the confirmed checkout, and no Git operation may be in
progress. Reset does not push or modify remote branches.

Create a shareable `.patch` file from a non-merge commit using its graph context
menu. The export includes author/message metadata and binary changes and does not
change the repository. Merge commits and commits without an exportable patch are
not supported by this action.

Save as ZIP… from the same menu writes the commit's files as a `.zip` archive, with
them inside a top folder named after the repository and the short hash, as GitHub's
Download ZIP does. Submodule contents are not included, and files marked
`export-ignore` in `.gitattributes` are left out. The archive does not change the
repository.

A commit's right-click menu, and the inspector's … menu, has a Copy submenu with the full
commit ID, the short ID the graph shows, the subject, the full message (subject and body),
and the author as `Name <email>`. Copying the message reads it first when the commit is not
selected, and a notice confirms when it is on the clipboard.

The Changes panel saves uncommitted work as a `.patch` file: the staged or unstaged
changes from a section's icon button, or one changed file from its right-click menu.
The unstaged export includes untracked files, and a section's button covers every file
in it, including files hidden by the filter. An unstaged patch is made against the index,
so it applies to a checkout of HEAD when nothing is staged; Apply Patch or `git apply` can
apply it.

Use Repository > Apply Patch to choose a patch file and confirm the destination
checkout. Git checks the captured patch before applying it; resulting changes
remain unstaged and uncommitted. Invalid patches and paths outside the repository
are rejected. Finish any existing merge, rebase, cherry-pick, or revert first.

Edit the current HEAD commit message from its graph menu, including the message
body. Amending changes the commit hash and requires confirmation; staged and
unstaged file edits are excluded. Older commits on the current branch can be edited from
their graph menu too: Edit message… opens the interactive rebase window with that commit set
to Reword, which rewrites it and the commits after it, so their hashes change.
Fix up with staged changes… in the same menu folds what you have staged into an older
commit. It needs staged changes and no unstaged ones (untracked files may stay). The
commits from that one through HEAD are rewritten, so their hashes change, and Undo restores
them with the folded changes staged again.
Commit staged changes as fixup in the same menu, on a commit that is not a merge and on
HEAD, records the staged changes as a fixup! commit for that commit, without rewriting
anything. Its message is Git's own, so the commit box's message is not used. The commit box's
Skip Git hooks and Sign choices apply once, as for a commit, and Undo removes it as it removes
a commit. NiceGit refuses it when the commit is not on the current branch, when HEAD changed
after the menu opened, or when nothing is staged. An interactive rebase folds the fixup in later.

Remote checkout reuses a unique existing local tracking branch, including renamed
branches, without resetting local commits. Ambiguous tracking branches must be
selected explicitly from Local.

NiceGit has no accounts or sign-in of its own: fetching, pulling, and pushing use your
Git credentials, and the GitHub sidebar uses your GitHub CLI login.

## Embedded Terminal

The toolbar's Terminal button, Control-backtick, and the command palette's Show terminal
entry open a resizable bottom panel. Hiding it refreshes repository state so changes made
in the shell appear in the workbench.
Each checkout gets its own shell starting in that checkout's directory. Hiding
the panel keeps its shell running for the current app session. Use the stop
button to end a session, with confirmation; an exited shell can be restarted.

## License

NiceGit is released under the MIT License.
Dependencies retain their own licenses; see [Third-Party Notices](../THIRD_PARTY_NOTICES.md).

## Workspace and review

- Overview adapts to window width. Graph gives branches and commit subjects more space. Changes
  brings the working files back alongside history. Focus (F8) expands the current graph or diff
  without clearing its selection. Press F8 again to return to the previous layout.
- Guide explains common commands and lets you hide the hints or practise in a separate repository.
  The practice remote lives inside that repository on your computer. Push there to see how a
  remote branch catches up. Try Undo before pushing to see what happens to the staged changes.
- Recovery brings together Undo, Undo discard, Snapshots and Recover lost work. A checkpoint uses
  the existing working-file snapshot mechanism. Its normal size and retention limits apply.

## Preparing a task for an agent

1. Choose Ask AI from the workspace, command palette, or the menu for a changed file, branch or
   commit. Choose a starting prompt or type your own. Prompts for splitting commits, Git plans
   and conflict resolution ask for proposals. NiceGit does not execute generated commands.
   A starting prompt also attaches evidence from Git, shown under the context where you can read
   or remove it: your changes for Explain, Review, Tests and Split commits, the conflicts for
   Resolve, the branch's commits and diff for Pull request. New files are listed by name only.
2. Inspect the context. File names and status are included initially. You can append selected
   diff lines, a staged diff, recent commits or the commits since a reachable release tag.
   An agent review includes the original task and a bounded comparison between its starting
   commit and branch tip. Add uncommitted edits separately. The GitHub checks import verifies
   that the pull request head matches the selected checkout's commit.
3. Save handover notes explicitly. They are stored as plain text in local settings per checkout
   and branch. Clear the notes and save again to remove them. After HEAD moves, refresh the
   context and use Since handover to compare against the saved commit before replacing the notes.
4. Remove sensitive text. Changes to files whose names suggest secrets, such as `.env`, `*.pem`
   and `id_rsa`, are left out of evidence from Git, but a secret inside another file is not
   detected, and Include open diff adds exactly what you have open. Choose a destination: an
   agent, Claude or a local model. Ask Claude sends the text to Anthropic's API with the key
   saved in Settings, and takes follow-up questions; answers are not saved. Use Copy for a
   manual handoff or Ask locally with an installed local Ollama model. NiceGit posts to 127.0.0.1:11434. Check the model and server configuration
   before using private code. An external agent can access files and run commands independently
   of what you include in the prompt. Its task is passed as a process argument and a new task
   is saved in the worktree's Git administration folder.
5. New agent opens the Agents form. Choose the starting branch and agent, then review the task
   before starting it. Preview staged patch can copy the displayed small text patch into a
   new worktree as unstaged edits. Later working-file edits stay in the source. If applying
   the patch fails, inspect the new worktree before retrying. The agent will not start.
   Continue here launches a fresh session in the current agent worktree using the selected CLI.
6. The Agents view reports file overlap across worktrees, including committed changes. An
   overlap is a reason to compare the changes, not proof of a merge conflict. GitHub check
   links open the request details. Use the normal diff and merge preview before integrating.

## Mission Control preview

Use **Mission Control** in the workspace or the command palette. Its overview reads
the repositories already loaded in this profile. The current checkout comes
first. Review changes opens the working diff and New task opens the agent queue.
Expand Agent activity or Recent activity for details. Find sessions, merge
simulation, commit planning, health, environments, releases and MCP under
**More tools**. Choose **Manage** to select repositories for fetch or pull,
verify the branch and tracking destination, then confirm the batch. Pull
skips dirty or untracked branches. Each repository reports its own result. A
later failure does not undo successful operations in earlier repositories.

### Agents

- **Agent queue** starts tasks in separate linked worktrees. Install and sign in to
  the chosen CLI first. A queue entry captures its branch and starting commit.
  The default is a manual start. Open **Task options** to change it. Automatic start applies only to the task you
  select in the current session. A dependent task waits for successful completion
  of its predecessor, including its optional test. **Start from that task's
  result** begins it on the predecessor's last commit with its uncommitted files
  copied in; turn it off to control order only. To iterate on the same worktree,
  request a revision from Sessions, which continues the agent's session.
- Claude runs with file edits accepted in its worktree. Other commands follow your
  Claude settings, and Sessions lists any tool it was refused. Codex runs in its
  workspace-write sandbox. Cursor only suggests edits unless you let it edit files
  and run commands without asking, a choice made for each task.
- Failed and stopped tasks keep the work done so far for comparison or revision.
- Comparison queues two independent runs with the same goal. Select a session
  and choose **Compare** beside another one to see both results. The diff uses
  snapshots where available, otherwise the recorded commits. The CLI receives
  the prompt and can read files independently. A linked worktree separates
  edits but shares the Git repository and is not a permission boundary.
- **Sessions** retains prompts, final responses, test output and provider-reported
  usage in local preferences. Output is bounded and may be truncated. The latest
  100 finished tasks are kept, and deleting one leaves its worktree and branch. Do not
  include private credentials. It does not import conversations from other apps.
  Use an installed local Ollama model for optional review. The review includes
  a bounded patch with new files. Check suggestions against the diff.
- **Notifications** lists incoming changes, review and CI activity available
  through branch checks, observed worktree overlap and task results. Activity
  from a CLI outside the queue is inferred from Git state, not its process.
- **Environment** stores each worktree's port and commands locally. Inspect
  the command before running it. Setup, install, build, tests and servers run as
  your user. A command can access files outside the checkout. No commands are
  imported automatically from a repository.

### Review and recovery

- **Simulate merge** follows the order of selected local branch tips and uses
  Git merge trees without changing your branch or index. It stops at a conflict,
  tries a limited set of rotations and offers an order if it gets further.
  Combined tests run only when requested, in a temporary detached worktree.
  Only committed changes are included. An actual merge still uses the regular
  merge confirmation and local file checks.
- **Time Machine** shows recent HEAD movements, saved snapshots and agent
  results. Compare a point against HEAD, create a recovery branch without
  switching, or use the existing Snapshots window to restore files. It cannot
  reconstruct unsaved editor buffers or changes that were never recorded.
- **Review** tracks the index and working copy together. A content change
  invalidates a review. Declaration hints detect likely moves and renames using
  changed declaration lines. They are not a compiler analysis. Click a patch line
  to leave a private note on that revision. Clear the line selection for a file
  note. Commit notes and saved notes are below the patch.
- **Commit plan** groups whole files by dragging or ticking. Start with an
  empty index. Prepare one group, inspect it in Changes and commit manually.
  The existing diff still supports partial staging.
- **Health** reports large tracked files, Git storage, up to 500 non-merge
  commits of 30-day line changes, and old branches or worktrees worth inspecting.
  Nothing is deleted automatically.
- **Release** drafts notes from up to 200 commits and opens unsaved version
  or changelog edits for review. The version preview understands simple
  Cargo.toml, package.json and VERSION files. Check any lock files separately.
  Nothing is published when you draft. Tagging uses the existing dialog.
- **Git guide** simplifies the workspace, suggests the next action, illustrates
  four operations and offers conflict practice. The examples change no Git data.

### Local MCP access

Use **MCP server** to copy the configuration for the current executable and
checkout. The server starts only when a client runs `nicegit --mcp <repository>`.
It speaks newline-delimited JSON-RPC over standard input and output and offers
four read-only tools, `status`, `history`, `branches` and `worktrees`. The launch
path sets the repository. Tool calls accept no paths or arguments. A checkout
with executable local Git settings is refused. Filenames and commit subjects
can be sensitive. Only connect a trusted client. No listener is installed.
