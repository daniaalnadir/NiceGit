//! Creating, removing, locking, moving, and pruning linked worktrees, and reading what each one
//! has changed.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, RwLock, RwLockReadGuard, RwLockWriteGuard};

use crate::client::GitClient;
use crate::models::{GitError, Result, StatusKind, Worktree, WorktreeSummary};
use crate::parsers::{parse_status_with_checkout, parse_worktrees};
use crate::runner;
use crate::snapshots::{take_snapshot, SnapshotInfo};

/// Whether two paths name the same folder. Folders are compared by their resolved location
/// where possible, since Git may report a path through a symbolic link.
fn same_folder(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

/// Held for reading while Git runs inside a linked worktree's folder to read its status, and for
/// writing while a worktree folder is removed or moved. Windows cannot delete or rename a folder
/// that another process is working in, so a removal that overlapped a background status read
/// failed there and left the folder behind.
static WORKTREE_FOLDERS: RwLock<()> = RwLock::new(());

fn reading_folders() -> RwLockReadGuard<'static, ()> {
    WORKTREE_FOLDERS.read().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn changing_folders() -> RwLockWriteGuard<'static, ()> {
    WORKTREE_FOLDERS.write().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The status a worktree is read with, every time, so fingerprints taken at different moments
/// are comparable.
const WORKTREE_STATUS: [&str; 5] = ["status", "--porcelain=v2", "-z", "--branch", "--untracked-files=normal"];

/// The status entries as Git printed them, without the `# branch` headers, joined with NUL in
/// their original order.
fn status_fingerprint(output: &str) -> String {
    output.split('\0').filter(|record| !record.is_empty() && !record.starts_with("# ")).collect::<Vec<_>>().join("\0")
}

impl GitClient {
    /// Creates a linked worktree at `destination` with `branch` checked out. The branch must
    /// still point to `expected_tip`, checked here just before Git creates the worktree.
    pub fn create_worktree(&self, branch: &str, expected_tip: &str, destination: &Path, directory: &Path) -> Result<()> {
        self.require_branch_tip(branch, expected_tip, directory)?;
        let destination =
            destination.to_str().ok_or_else(|| GitError::failed("worktree add", "Choose a folder whose name is valid text."))?;
        self.run(&["worktree", "add", "--", destination, branch], directory).map(drop)
    }

    /// Creates a new branch `name` starting at `start` (a revision the person selected) and checks
    /// it out in a linked worktree at `destination`. Nothing is created when the name is invalid
    /// or already taken.
    ///
    /// `start` is resolved to a commit object ID first, so the worktree starts at the commit that
    /// was selected even if a branch name is reused meanwhile.
    pub fn create_worktree_with_new_branch(&self, name: &str, start: &str, destination: &Path, directory: &Path) -> Result<()> {
        let command = "worktree add";
        let name = name.trim();
        if name.is_empty() {
            return Err(GitError::EmptyBranchName);
        }
        // `--branch` expands names such as `@{-1}`; only a name it returns unchanged is a plain name.
        let resolved = self.run_trimmed(&["check-ref-format", "--branch", name], directory)?;
        if resolved != name {
            return Err(GitError::failed(command, "Choose a valid branch name."));
        }
        let reference = format!("refs/heads/{name}");
        if self.try_trimmed(&["rev-parse", "--verify", "--quiet", &reference], directory).is_some() {
            return Err(GitError::failed(command, format!("A branch named {name} already exists.")));
        }
        let oid = self.resolve_commit(start, directory)?;
        let destination = destination.to_str().ok_or_else(|| GitError::failed(command, "Choose a folder whose name is valid text."))?;
        self.run(&["worktree", "add", "--no-track", "-b", name, "--", destination, &oid], directory).map(drop)
    }

    /// Creates a linked worktree at `destination` with a detached HEAD at `start`, a revision the
    /// person selected. It is resolved to a commit object ID first.
    pub fn create_detached_worktree(&self, start: &str, destination: &Path, directory: &Path) -> Result<()> {
        let command = "worktree add";
        let oid = self.resolve_commit(start, directory)?;
        let destination = destination.to_str().ok_or_else(|| GitError::failed(command, "Choose a folder whose name is valid text."))?;
        self.run(&["worktree", "add", "--detach", "--", destination, &oid], directory).map(drop)
    }

    /// Locks a linked worktree so Git will not prune, move, or remove it. A blank reason is
    /// left out. The main worktree cannot be locked.
    pub fn lock_worktree(&self, path: &str, reason: &str, directory: &Path) -> Result<()> {
        let command = "worktree lock";
        let (index, _) = self.find_listed_worktree(path, command, directory)?;
        if index == 0 {
            return Err(GitError::failed(command, "The main worktree cannot be locked."));
        }
        let reason = reason.trim();
        let mut arguments = vec!["worktree", "lock"];
        if !reason.is_empty() {
            arguments.extend(["--reason", reason]);
        }
        arguments.extend(["--", path]);
        self.run(&arguments, directory).map(drop)
    }

    /// Clears a worktree's lock, so it can be moved, pruned, or removed again.
    pub fn unlock_worktree(&self, path: &str, directory: &Path) -> Result<()> {
        self.find_listed_worktree(path, "worktree unlock", directory)?;
        self.run(&["worktree", "unlock", "--", path], directory).map(drop)
    }

    /// Moves a linked worktree's folder to `destination`, which must not exist yet. The main
    /// worktree, the checkout open here, and a locked worktree are never moved.
    pub fn move_worktree(&self, path: &str, destination: &Path, directory: &Path) -> Result<()> {
        let command = "worktree move";
        let (index, worktree) = self.find_listed_worktree(path, command, directory)?;
        let current = self.repository_root(directory)?;
        if index == 0 || same_folder(Path::new(path), &current) {
            return Err(GitError::failed(command, "The main worktree and the checkout you have open cannot be moved."));
        }
        if worktree.is_locked {
            return Err(GitError::failed(command, "Unlock this worktree before moving it."));
        }
        if destination.exists() {
            return Err(GitError::failed(command, format!("{} already exists. Choose another folder.", destination.display())));
        }
        let destination = destination.to_str().ok_or_else(|| GitError::failed(command, "Choose a folder whose name is valid text."))?;
        let _folders = changing_folders();
        self.run(&["worktree", "move", "--", path, destination], directory).map(drop)
    }

    /// Repairs the links between the main repository and its linked worktrees, such as after a
    /// folder or the repository was moved by hand.
    pub fn repair_worktrees(&self, directory: &Path) -> Result<()> {
        self.run(&["worktree", "repair"], directory).map(drop)
    }

    /// The checkout's own Git directory and, for a linked worktree, the shared one.
    pub fn git_directories(&self, directory: &Path) -> Result<Vec<PathBuf>> {
        let own = self.git_directory(directory)?;
        let common = PathBuf::from(runner::strip_line_terminator(
            self.run(&["rev-parse", "--path-format=absolute", "--git-common-dir"], directory)?,
        ));
        let mut directories = vec![own];
        if !directories.contains(&common) {
            directories.push(common);
        }
        Ok(directories)
    }

    /// Removes a linked worktree's folder and registration. Git refuses while the worktree has
    /// uncommitted or untracked files, or is locked. The main worktree and the checkout open
    /// here are never removed.
    pub fn remove_worktree(&self, path: &str, directory: &Path) -> Result<()> {
        let command = "worktree remove";
        let (index, worktree) = self.find_listed_worktree(path, command, directory)?;
        let current = self.repository_root(directory)?;
        if index == 0 || same_folder(Path::new(path), &current) {
            return Err(GitError::failed(command, "The main worktree and the checkout you have open cannot be removed."));
        }
        if worktree.is_locked {
            return Err(GitError::failed(command, "Unlock this worktree before removing it."));
        }
        let _folders = changing_folders();
        self.run(&["worktree", "remove", "--", path], directory).map(drop)
    }

    /// Removes a linked worktree that has uncommitted or untracked files, after keeping a copy of
    /// those files as a snapshot (listed under Snapshots in the main repository).
    ///
    /// `expected_fingerprint` is the `status_fingerprint` the person was shown. The status is read
    /// again first, and nothing is touched when it differs. The snapshot is taken inside the
    /// worktree; if it fails, the worktree is kept. When the snapshot is `None`, the working files
    /// already match HEAD or the latest snapshot, so a copy of them exists already. The same
    /// refusals as `remove_worktree` apply, and a locked or prunable worktree is refused.
    pub fn force_remove_worktree(
        &self,
        path: &str,
        expected_fingerprint: &str,
        max_file_bytes: u64,
        directory: &Path,
    ) -> Result<Option<SnapshotInfo>> {
        let command = "worktree remove";
        let (index, worktree) = self.find_listed_worktree(path, command, directory)?;
        let current = self.repository_root(directory)?;
        if index == 0 || same_folder(Path::new(path), &current) {
            return Err(GitError::failed(command, "The main worktree and the checkout you have open cannot be removed."));
        }
        if worktree.is_locked {
            return Err(GitError::failed(command, "Unlock this worktree before removing it."));
        }
        if worktree.is_prunable {
            return Err(GitError::failed(command, "This worktree's folder is gone. Prune worktrees instead."));
        }
        let folder = Path::new(path);
        // Held from the status check to the removal, so no read starts inside the folder between.
        let _folders = changing_folders();
        let fingerprint = status_fingerprint(&self.run(&WORKTREE_STATUS, folder)?);
        if fingerprint != expected_fingerprint {
            return Err(GitError::failed(command, "The worktree's files changed after they were shown. Review them again."));
        }
        let snapshot = take_snapshot(self, folder, max_file_bytes)?;
        // A locked worktree was refused above, so a single --force is enough.
        self.run(&["worktree", "remove", "--force", "--", path], directory)?;
        Ok(snapshot)
    }

    /// Forgets worktrees whose folders were deleted outside Git.
    pub fn prune_worktrees(&self, directory: &Path) -> Result<()> {
        self.run(&["worktree", "prune"], directory).map(drop)
    }

    /// Reads what each linked worktree has changed, in listing order. Bare entries are left out.
    /// A worktree whose folder is gone gets an `error` and nothing is run in it. Worktrees are read
    /// a few at a time, and every command is read-only: none writes the index.
    pub fn worktree_summaries(&self, directory: &Path) -> Result<Vec<WorktreeSummary>> {
        let listing = self.run(&["worktree", "list", "--porcelain", "-z"], directory)?;
        let worktrees: Vec<Worktree> = parse_worktrees(&listing).into_iter().filter(|worktree| !worktree.is_bare).collect();
        let results: Mutex<HashMap<usize, WorktreeSummary>> = Mutex::new(HashMap::new());
        let next = AtomicUsize::new(0);
        let workers = runner::concurrent_limit().min(worktrees.len().max(1));
        std::thread::scope(|scope| {
            for _ in 0..workers {
                scope.spawn(|| loop {
                    let index = next.fetch_add(1, Ordering::SeqCst);
                    let Some(worktree) = worktrees.get(index) else { break };
                    let summary = self.summarize_worktree(worktree);
                    results.lock().unwrap_or_else(|p| p.into_inner()).insert(index, summary);
                });
            }
        });
        let mut results = results.into_inner().unwrap_or_else(|p| p.into_inner());
        Ok((0..worktrees.len()).filter_map(|index| results.remove(&index)).collect())
    }

    /// The listed worktree at `path` and its position in the listing, where the main worktree is 0.
    fn find_listed_worktree(&self, path: &str, command: &str, directory: &Path) -> Result<(usize, Worktree)> {
        let listing = self.run(&["worktree", "list", "--porcelain", "-z"], directory)?;
        parse_worktrees(&listing)
            .into_iter()
            .enumerate()
            .find(|(_, worktree)| worktree.path == path)
            .ok_or_else(|| GitError::failed(command, "This worktree is no longer listed. Refresh the repository."))
    }

    /// Reads one worktree's status and log. Failures go into `error`; a missing log (no commits
    /// yet) only leaves the subject and time empty.
    fn summarize_worktree(&self, worktree: &Worktree) -> WorktreeSummary {
        let mut summary = WorktreeSummary { path: worktree.path.clone(), ..Default::default() };
        let folder = Path::new(&worktree.path);
        let _folders = reading_folders();
        if worktree.is_prunable || !folder.is_dir() {
            summary.error = Some("The folder no longer exists.".to_string());
            return summary;
        }
        match self.run(&WORKTREE_STATUS, folder) {
            Ok(output) => {
                let parsed = parse_status_with_checkout(&output);
                for entry in &parsed.entries {
                    match entry.kind {
                        StatusKind::Conflicted => summary.conflicted += 1,
                        StatusKind::Untracked => summary.untracked += 1,
                        _ => {
                            // The parser stores an unchanged column as a space.
                            if entry.index_status != ' ' {
                                summary.staged += 1;
                            }
                            if entry.work_tree_status != ' ' {
                                summary.unstaged += 1;
                            }
                        }
                    }
                }
                summary.changed_paths = parsed.entries.len();
                summary.upstream = parsed.upstream;
                summary.ahead = parsed.ahead;
                summary.behind = parsed.behind;
                summary.status_fingerprint = status_fingerprint(&output);
            }
            Err(error) => summary.error = Some(error.to_string()),
        }
        if let Ok(log) = self.run(&["log", "-1", "--format=%s%x00%ct", "HEAD"], folder) {
            if let Some((subject, time)) = log.trim_end_matches(['\n', '\r']).split_once('\0') {
                summary.subject = Some(subject.to_string());
                summary.committed_at = time.trim().parse().ok();
            }
        }
        summary
    }
}
