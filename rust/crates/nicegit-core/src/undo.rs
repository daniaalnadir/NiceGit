//! Undo and redo for NiceGit's own actions: branch moves (commits, resets, rebases), branch
//! deletions, and discards. Ported from the original Mac app.

use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::Path;

use crate::client::GitClient;
use crate::models::{Branch, GitError, ResetMode, Result, Snapshot, Stash, StatusEntry, StatusKind};
use crate::rebase::{io_failure, path_text, Scratch};
use crate::runner;

/// How a branch move is reversed. A commit undoes softly so its changes stay staged; soft and
/// mixed resets reverse in kind; everything else uses `reset --keep`, which keeps unrelated
/// local edits and refuses to overwrite any.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UndoMode {
    Soft,
    Mixed,
    Keep,
}

impl UndoMode {
    /// The mode that reverses a reset made with `mode`.
    pub fn for_reset(mode: ResetMode) -> Self {
        match mode {
            ResetMode::Soft => UndoMode::Soft,
            ResetMode::Mixed => UndoMode::Mixed,
            ResetMode::Hard => UndoMode::Keep,
        }
    }
}

/// A deleted local branch, with what is needed to recreate it exactly.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BranchDeletion {
    pub name: String,
    pub tip: String,
    /// The branch's upstream settings, which Git removes along with the branch.
    pub upstream_remote: Option<String>,
    pub upstream_merge: Option<String>,
}

/// The outcome of deleting several branches: those deleted, and the failure that stopped the rest.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SelectedBranchDeletions {
    pub deleted: Vec<BranchDeletion>,
    pub failure: Option<GitError>,
}

/// A deleted stash, with what is needed to put it back: its commit and the text it was listed under.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StashDeletion {
    pub hash: String,
    pub message: String,
}

/// A local branch that moved from `before` to `after`, as a stack restack moves it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefMove {
    pub branch: String,
    pub before: String,
    pub after: String,
}

/// One undoable action. Applying it with [`GitClient::undo_step`] returns the inverse, which
/// redoes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UndoStep {
    /// The branch moved from `before` to `after`.
    BranchMove { branch: String, before: String, after: String, mode: UndoMode },
    /// Several local branches moved together, as a restack moves a stack. Undoing moves each back.
    BranchMoves(Vec<RefMove>),
    /// Local branches were deleted. Undoing restores them at their old tips.
    BranchDeletions(Vec<BranchDeletion>),
    /// Branches were restored by an undo. Redoing deletes them again, while they still point to
    /// the tips they were restored at.
    BranchRestorations(Vec<BranchDeletion>),
    /// A stash was deleted. Undoing stores it again as the newest stash.
    StashDeletion(StashDeletion),
    /// A stash was put back by an undo. Redoing drops it again, while it is still listed.
    StashRestoration(StashDeletion),
}

/// The index entry or working file for a path, as Git records it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileVersion {
    /// Git's mode: `100644`, `100755`, or `120000` for a symbolic link.
    pub mode: String,
    pub blob: String,
}

/// What a discarded path looked like before and after the discard, so the discard can be
/// reversed while nothing else has touched the path. File contents are kept as Git objects.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiscardUndo {
    pub path: String,
    pub index_before: Option<FileVersion>,
    pub working_before: Option<FileVersion>,
    pub index_after: Option<FileVersion>,
    pub working_after: Option<FileVersion>,
}

/// The undo step for an action that moved the current branch, from the snapshots taken before
/// and after it. Returns `None` when nothing moved, the checkout is detached, or a Git operation
/// is in progress, since an action that stopped partway must not be offered for undo.
pub fn branch_move_step(before: &Snapshot, after: &Snapshot, mode: UndoMode) -> Option<UndoStep> {
    let previous = before.head_hash.as_ref()?;
    let current = after.head_hash.as_ref()?;
    let moved = before.operation.is_none()
        && after.operation.is_none()
        && before.root_path == after.root_path
        && before.current_branch == after.current_branch
        && after.is_on_branch()
        && previous != current;
    moved.then(|| UndoStep::BranchMove { branch: after.current_branch.clone(), before: previous.clone(), after: current.clone(), mode })
}

impl GitClient {
    /// Reverses `step`, returning the inverse step, which redoes it. Refuses when the repository
    /// no longer matches the state the step recorded, so newer work is never overwritten.
    pub fn undo_step(&self, step: &UndoStep, directory: &Path) -> Result<UndoStep> {
        match step {
            UndoStep::BranchMove { branch, before, after, mode } => {
                self.move_branch(branch, after, before, *mode, directory)?;
                Ok(UndoStep::BranchMove { branch: branch.clone(), before: after.clone(), after: before.clone(), mode: *mode })
            }
            UndoStep::BranchMoves(moves) => {
                let inverse: Vec<RefMove> = moves
                    .iter()
                    .map(|moved| RefMove { branch: moved.branch.clone(), before: moved.after.clone(), after: moved.before.clone() })
                    .collect();
                self.move_branch_refs(&inverse, directory)?;
                Ok(UndoStep::BranchMoves(inverse))
            }
            UndoStep::BranchDeletions(deletions) => {
                self.restore_branches(deletions, directory)?;
                Ok(UndoStep::BranchRestorations(deletions.clone()))
            }
            UndoStep::BranchRestorations(deletions) => {
                self.delete_restored_branches(deletions, directory)?;
                Ok(UndoStep::BranchDeletions(deletions.clone()))
            }
            UndoStep::StashDeletion(deletion) => {
                self.restore_stash(deletion, directory)?;
                Ok(UndoStep::StashRestoration(deletion.clone()))
            }
            UndoStep::StashRestoration(deletion) => {
                self.drop_restored_stash(deletion, directory)?;
                Ok(UndoStep::StashDeletion(deletion.clone()))
            }
        }
    }

    /// Moves `branch` from `from` to `to`, while it is checked out and `from` is its tip.
    fn move_branch(&self, branch: &str, from: &str, to: &str, mode: UndoMode, directory: &Path) -> Result<()> {
        match mode {
            UndoMode::Soft => self.reset(to, ResetMode::Soft, branch, from, directory),
            UndoMode::Mixed => self.reset(to, ResetMode::Mixed, branch, from, directory),
            UndoMode::Keep => self.move_branch_keeping_changes(to, from, branch, directory),
        }
    }

    /// Moves each branch in `moves` from its `before` tip to its `after` tip, or none of them. The
    /// branches not checked out move in one atomic update; the checked-out one, if any, moves with
    /// `reset --keep`, and the others are moved back if that refuses. Every tip is checked first.
    pub fn move_branch_refs(&self, moves: &[RefMove], directory: &Path) -> Result<()> {
        const COMMAND: &str = "move branches";
        let state = self.checkout_state(directory)?;
        if state.operation.is_some() {
            return Err(GitError::failed(COMMAND, "Finish or abort the current Git operation first."));
        }
        for moved in moves {
            self.require_branch_tip(&moved.branch, &moved.before, directory)?;
            let listed = self.branch_checkouts(&moved.branch, directory)?;
            let allowed = usize::from(moved.branch == state.current_branch);
            if listed > allowed {
                return Err(GitError::failed(
                    COMMAND,
                    format!("{} is checked out in another worktree, so it was not moved.", moved.branch),
                ));
            }
        }
        let (checked_out, others): (Vec<&RefMove>, Vec<&RefMove>) = moves.iter().partition(|moved| moved.branch == state.current_branch);
        self.update_branch_refs(&others, directory)?;
        for moved in checked_out {
            if let Err(error) = self.move_branch_keeping_changes(&moved.after, &moved.before, &moved.branch, directory) {
                let back: Vec<RefMove> = others
                    .iter()
                    .map(|other| RefMove { branch: other.branch.clone(), before: other.after.clone(), after: other.before.clone() })
                    .collect();
                let back: Vec<&RefMove> = back.iter().collect();
                let _ = self.update_branch_refs(&back, directory);
                return Err(error);
            }
        }
        Ok(())
    }

    /// Updates the branches in one transaction: each moves from `before` to `after` only while it
    /// still points to `before`. Nothing changes if any of them does not.
    fn update_branch_refs(&self, moves: &[&RefMove], directory: &Path) -> Result<()> {
        if moves.is_empty() {
            return Ok(());
        }
        let mut input = String::new();
        for moved in moves {
            input.push_str(&format!("update refs/heads/{} {} {}\n", moved.branch, moved.after, moved.before));
        }
        self.run_with_input(&["update-ref", "-m", "nicegit: move branches", "--stdin"], directory, input.as_bytes())
            .map(drop)
            .map_err(|_| GitError::failed("move branches", "A branch moved while it was being updated. Refresh and review it again."))
    }

    /// How many worktrees have `branch` checked out.
    pub(crate) fn branch_checkouts(&self, branch: &str, directory: &Path) -> Result<usize> {
        let target = format!("branch refs/heads/{branch}");
        let listing = self.run(&["worktree", "list", "--porcelain"], directory)?;
        Ok(listing.lines().filter(|line| *line == target).count())
    }

    /// Moves the current branch to `target` as `git reset --keep` does: working files follow,
    /// unrelated local edits are kept, and Git refuses if an edit would be overwritten.
    pub fn move_branch_keeping_changes(&self, target: &str, expected_head: &str, expected_branch: &str, directory: &Path) -> Result<()> {
        let state = self.checkout_state(directory)?;
        if state.operation.is_some() || state.head_hash.as_deref() != Some(expected_head) || state.current_branch != expected_branch {
            return Err(GitError::failed(
                "undo",
                "The checkout changed or a Git operation is in progress, so this can no longer be undone safely.",
            ));
        }
        let hash = self.resolve_commit(target, directory)?;
        self.run(&["reset", "--keep", &hash, "--"], directory).map(drop)
    }

    /// Deletes a local branch like `delete_branch`, first saving its tip and upstream settings.
    /// With `force`, an unmerged branch is deleted too, atomically against the tip shown.
    pub fn delete_branch_keeping_undo(&self, branch: &Branch, force: bool, directory: &Path) -> Result<BranchDeletion> {
        let deletion = BranchDeletion {
            name: branch.name.clone(),
            tip: branch.tip.clone(),
            upstream_remote: self.config(&format!("branch.{}.remote", branch.name), false, directory)?,
            upstream_merge: self.config(&format!("branch.{}.merge", branch.name), false, directory)?,
        };
        self.delete_branch(branch, force, directory)?;
        Ok(deletion)
    }

    /// Deletes the checked-out branch `branch` by switching to `target` first, as Git refuses to
    /// delete the branch it is on. Both tips must still be the ones shown, and `branch` must be
    /// merged into `target`; that is checked before the switch, so an unmerged branch leaves the
    /// checkout as it was. The switch keeps uncommitted changes as checkout does, and the result says
    /// whether they were saved in a stash.
    pub fn switch_and_delete_branch_keeping_undo(
        &self,
        branch: &Branch,
        target: &Branch,
        expected_head: Option<&str>,
        directory: &Path,
    ) -> Result<(BranchDeletion, bool)> {
        const ACTION: &str = "delete branch";
        if target.is_remote || target.name == branch.name {
            return Err(GitError::failed(ACTION, "Choose another local branch to switch to."));
        }
        self.require_checkout(&branch.name, expected_head, ACTION, directory)?;
        self.require_branch_tip(&branch.name, &branch.tip, directory)?;
        self.require_branch_tip(&target.name, &target.tip, directory)?;
        if self.run(&["merge-base", "--is-ancestor", &branch.tip, &target.tip], directory).is_err() {
            return Err(GitError::failed(
                ACTION,
                format!("{} has commits that are not in {}, so it was not deleted. Merge it first.", branch.name, target.name),
            ));
        }
        let stashed = self.checkout(target, &branch.name, expected_head, directory)?;
        let left = Branch { is_current: false, ..branch.clone() };
        let deletion = self.delete_branch_keeping_undo(&left, false, directory).map_err(|error| {
            GitError::failed(ACTION, format!("Switched to {}, but {} could not be deleted: {error}", target.name, branch.name))
        })?;
        Ok((deletion, stashed))
    }

    /// Deletes the selected local branches as one action. Each entry is a branch as shown when it
    /// was selected, with whether it was shown as unmerged; unmerged ones are deleted atomically
    /// against that tip. Nothing is deleted unless the checkout is idle, is on none of the branches,
    /// and every branch still points to the tip shown. Otherwise it stops at the first failure and
    /// keeps the deletions already made, so Undo can restore exactly those.
    pub fn delete_selected_branches_keeping_undo(&self, branches: &[(Branch, bool)], directory: &Path) -> SelectedBranchDeletions {
        let mut report = SelectedBranchDeletions::default();
        if let Err(error) = self.check_selected_branches(branches, directory) {
            report.failure = Some(error);
            return report;
        }
        for (branch, unmerged) in branches {
            match self.delete_branch_keeping_undo(branch, *unmerged, directory) {
                Ok(deletion) => report.deleted.push(deletion),
                Err(error) => {
                    report.failure = Some(error);
                    break;
                }
            }
        }
        report
    }

    /// Checks everything a multi-branch deletion depends on before the first branch is deleted.
    fn check_selected_branches(&self, branches: &[(Branch, bool)], directory: &Path) -> Result<()> {
        let state = self.checkout_state(directory)?;
        if state.operation.is_some() {
            return Err(GitError::failed("delete branches", "A Git operation is in progress, so the branches were not deleted."));
        }
        for (branch, _) in branches {
            if branch.is_current || branch.name == state.current_branch {
                return Err(GitError::failed("delete branches", format!("{} is checked out, so it cannot be deleted.", branch.name)));
            }
            self.require_branch_tip(&branch.name, &branch.tip, directory)?;
        }
        Ok(())
    }

    /// Recreates a deleted branch at its old tip. The all-zero old value makes the update fail
    /// if a branch of that name exists again, so a reused name is never replaced.
    fn restore_branch(&self, deletion: &BranchDeletion, directory: &Path) -> Result<()> {
        self.run(&["check-ref-format", "--branch", &deletion.name], directory)?;
        let reference = format!("refs/heads/{}", deletion.name);
        let missing = "0".repeat(deletion.tip.len());
        if let Err(error) = self
            .run(&["update-ref", "--create-reflog", "-m", "branch: restored by NiceGit", &reference, &deletion.tip, &missing], directory)
        {
            if self.try_trimmed(&["rev-parse", "--verify", "--quiet", &reference], directory).is_some() {
                return Err(GitError::failed(
                    "restore branch",
                    format!("A branch named {} exists again, so the deleted one was not restored.", deletion.name),
                ));
            }
            return Err(error);
        }
        if let Some(remote) = &deletion.upstream_remote {
            self.run(&["config", &format!("branch.{}.remote", deletion.name), remote], directory)?;
        }
        if let Some(merge) = &deletion.upstream_merge {
            self.run(&["config", &format!("branch.{}.merge", deletion.name), merge], directory)?;
        }
        Ok(())
    }

    /// Restores every branch of an undo, or none of them: a failure removes those already restored.
    fn restore_branches(&self, deletions: &[BranchDeletion], directory: &Path) -> Result<()> {
        for (index, deletion) in deletions.iter().enumerate() {
            if let Err(error) = self.restore_branch(deletion, directory) {
                for restored in &deletions[..index] {
                    let _ = self.delete_restored_branch(restored, directory);
                }
                return Err(error);
            }
        }
        Ok(())
    }

    /// Deletes a branch again after it was restored, only while it still points to the same commit.
    fn delete_restored_branch(&self, deletion: &BranchDeletion, directory: &Path) -> Result<()> {
        self.run(&["update-ref", "-d", &format!("refs/heads/{}", deletion.name), &deletion.tip], directory).map_err(|_| {
            GitError::failed(
                "redo branch deletion",
                format!("Branch {} changed after it was restored, so it was not deleted.", deletion.name),
            )
        })?;
        let _ = self.run(&["config", "--remove-section", &format!("branch.{}", deletion.name)], directory);
        Ok(())
    }

    /// Deletes every branch of a redo, or none of them: a failure restores those already deleted.
    fn delete_restored_branches(&self, deletions: &[BranchDeletion], directory: &Path) -> Result<()> {
        for (index, deletion) in deletions.iter().enumerate() {
            if let Err(error) = self.delete_restored_branch(deletion, directory) {
                for deleted in &deletions[..index] {
                    let _ = self.restore_branch(deleted, directory);
                }
                return Err(error);
            }
        }
        Ok(())
    }

    /// Deletes `stash` like `drop_stash`, first saving what is needed to put it back. The stash's
    /// commit stays in the repository until Git's garbage collection removes it.
    pub fn drop_stash_keeping_undo(&self, stash: &Stash, directory: &Path) -> Result<StashDeletion> {
        let listed = self.require_listed_stash(stash, "stash drop", directory)?;
        let deletion = StashDeletion { hash: listed.hash, message: listed.message };
        self.drop_stash(stash, directory)?;
        Ok(deletion)
    }

    /// Stores a deleted stash again, as the newest stash, under the text it was listed with. The
    /// stash is not put back at its old position, which other stashes may have taken.
    fn restore_stash(&self, deletion: &StashDeletion, directory: &Path) -> Result<()> {
        if self.list_stashes(directory)?.iter().any(|stash| stash.hash == deletion.hash) {
            return Err(GitError::failed("undo stash deletion", "This stash is already in the stash list."));
        }
        if self.try_trimmed(&["cat-file", "-t", &deletion.hash], directory).as_deref() != Some("commit") {
            return Err(GitError::failed("undo stash deletion", "The deleted stash is no longer in this repository."));
        }
        self.run(&["stash", "store", "-m", &deletion.message, &deletion.hash], directory).map(drop)
    }

    /// Drops a restored stash again, while it is still listed.
    fn drop_restored_stash(&self, deletion: &StashDeletion, directory: &Path) -> Result<()> {
        let listed = self.list_stashes(directory)?.into_iter().find(|stash| stash.hash == deletion.hash);
        let Some(listed) = listed else {
            return Err(GitError::failed("redo stash deletion", "This stash is no longer in the stash list, so it was not deleted again."));
        };
        self.run(&["stash", "drop", &listed.reference], directory).map(drop)
    }

    /// Discards `entry` like `discard`, first saving what is needed to undo it. Returns `None`
    /// (after still discarding) for paths that cannot be restored exactly: renames, copies,
    /// conflicts, submodules, and folders.
    pub fn discard_keeping_undo(&self, entry: &StatusEntry, directory: &Path) -> Result<Option<DiscardUndo>> {
        let supported = entry.original_path.is_none()
            && entry.kind != StatusKind::Conflicted
            && entry.kind != StatusKind::Renamed
            && !entry.path.ends_with('/');
        // Save both versions of the file before discarding. A failure to save means no undo.
        let before = if supported {
            match (self.index_version(&entry.path, directory), self.working_version(&entry.path, directory, true)) {
                (Ok(index), Ok(working)) => Some((index, working)),
                _ => None,
            }
        } else {
            None
        };
        self.discard(entry, directory)?;
        let Some((index_before, working_before)) = before else { return Ok(None) };
        // A submodule's index entry is a commit, not a file, so it cannot be restored here.
        if index_before.as_ref().is_some_and(|version| version.mode == "160000") || (index_before.is_none() && working_before.is_none()) {
            return Ok(None);
        }
        let after = match (self.index_version(&entry.path, directory), self.working_version(&entry.path, directory, false)) {
            (Ok(index), Ok(working)) => (index, working),
            _ => return Ok(None),
        };
        Ok(Some(DiscardUndo { path: entry.path.clone(), index_before, working_before, index_after: after.0, working_after: after.1 }))
    }

    /// Puts back the staged and working versions a discard removed. Refuses if the path has
    /// changed since the discard, so newer work is never overwritten.
    pub fn undo_discard(&self, undo: &DiscardUndo, directory: &Path) -> Result<()> {
        const COMMAND: &str = "undo discard";
        let index_now = self.index_version(&undo.path, directory)?;
        let working_now = self.working_version(&undo.path, directory, false);
        if index_now != undo.index_after || working_now.as_ref().ok() != Some(&undo.working_after) {
            return Err(GitError::failed(
                COMMAND,
                format!("{} changed after it was discarded, so the discard cannot be undone safely.", undo.path),
            ));
        }
        let file = directory.join(&undo.path);
        match &undo.working_before {
            Some(version) => {
                let data = self.blob_contents(&version.blob, directory)?;
                if let Some(parent) = file.parent() {
                    fs::create_dir_all(parent).map_err(|error| io_failure(COMMAND, error))?;
                }
                remove_existing(&file).map_err(|error| io_failure(COMMAND, error))?;
                if version.mode == "120000" {
                    create_symlink(&file, &data).map_err(|error| io_failure(COMMAND, error))?;
                } else {
                    fs::write(&file, &data).map_err(|error| io_failure(COMMAND, error))?;
                    set_executable(&file, version.mode == "100755").map_err(|error| io_failure(COMMAND, error))?;
                }
            }
            None => remove_existing(&file).map_err(|error| io_failure(COMMAND, error))?,
        }
        match (&undo.index_before, &undo.index_after) {
            (Some(index), _) => {
                self.run(&["update-index", "--add", "--cacheinfo", &index.mode, &index.blob, &undo.path], directory)?;
            }
            (None, Some(_)) => {
                self.run(&["rm", "--cached", "--quiet", "--", &undo.path], directory)?;
            }
            (None, None) => {}
        }
        let index_restored = self.index_version(&undo.path, directory)?;
        let working_restored = self.working_version(&undo.path, directory, false);
        if index_restored != undo.index_before || working_restored.as_ref().ok() != Some(&undo.working_before) {
            return Err(GitError::failed(
                COMMAND,
                format!("{} was restored, but it does not exactly match its state before the discard. Review it.", undo.path),
            ));
        }
        Ok(())
    }

    /// The stage-zero index entry for a path, if any.
    pub(crate) fn index_version(&self, path: &str, directory: &Path) -> Result<Option<FileVersion>> {
        let output = self.run(&["ls-files", "-z", "--stage", "--", path], directory)?;
        for record in output.split('\0') {
            let Some((fields, name)) = record.split_once('\t') else { continue };
            let parts: Vec<&str> = fields.split(' ').collect();
            if name == path && parts.len() == 3 && parts[2] == "0" {
                return Ok(Some(FileVersion { mode: parts[0].to_string(), blob: parts[1].to_string() }));
            }
        }
        Ok(None)
    }

    /// The file on disk as Git would record it. `store` also writes its contents to the object
    /// database. A missing file is `None`; a folder or other kind of entry is an error.
    pub(crate) fn working_version(&self, path: &str, directory: &Path, store: bool) -> Result<Option<FileVersion>> {
        const COMMAND: &str = "discard";
        let file = directory.join(path);
        let metadata = match fs::symlink_metadata(&file) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(io_failure(COMMAND, error)),
        };
        let file_type = metadata.file_type();
        if file_type.is_symlink() {
            let target = fs::read_link(&file).map_err(|error| io_failure(COMMAND, error))?;
            let scratch = Scratch::new(COMMAND)?;
            let temporary = scratch.write(COMMAND, "link-target", &os_bytes(target.as_os_str()))?;
            let blob = self.hash_file(&temporary, store, directory)?;
            Ok(Some(FileVersion { mode: "120000".to_string(), blob }))
        } else if file_type.is_file() {
            let mode = if is_executable(&metadata) { "100755" } else { "100644" };
            let blob = self.hash_file(&file, store, directory)?;
            Ok(Some(FileVersion { mode: mode.to_string(), blob }))
        } else {
            Err(GitError::failed(COMMAND, "Only files can be restored after a discard."))
        }
    }

    fn hash_file(&self, file: &Path, store: bool, directory: &Path) -> Result<String> {
        let file = path_text(file);
        let mut arguments = vec!["hash-object", "--no-filters"];
        if store {
            arguments.push("-w");
        }
        arguments.extend(["--", file.as_str()]);
        self.run_trimmed(&arguments, directory)
    }

    /// The raw bytes of a blob. Binary contents are kept exactly, unlike `run`, which requires UTF-8.
    pub(crate) fn blob_contents(&self, blob: &str, directory: &Path) -> Result<Vec<u8>> {
        runner::run_bytes(&["cat-file", "blob", blob], directory, &self.options())
    }
}

/// A path's raw bytes. Unix paths are arbitrary bytes, so they are kept exactly.
fn os_bytes(value: &OsStr) -> Vec<u8> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        value.as_bytes().to_vec()
    }
    #[cfg(not(unix))]
    {
        value.to_string_lossy().into_owned().into_bytes()
    }
}

#[cfg(unix)]
fn is_executable(metadata: &fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    metadata.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn is_executable(_metadata: &fs::Metadata) -> bool {
    false
}

#[cfg(unix)]
fn set_executable(file: &Path, executable: bool) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(file, fs::Permissions::from_mode(if executable { 0o755 } else { 0o644 }))
}

#[cfg(not(unix))]
fn set_executable(_file: &Path, _executable: bool) -> io::Result<()> {
    Ok(())
}

#[cfg(unix)]
fn create_symlink(file: &Path, target: &[u8]) -> io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    std::os::unix::fs::symlink(OsStr::from_bytes(target), file)
}

#[cfg(not(unix))]
fn create_symlink(file: &Path, target: &[u8]) -> io::Result<()> {
    std::os::windows::fs::symlink_file(String::from_utf8_lossy(target).as_ref(), file)
}

/// Removes a file or symbolic link at `file`, if there is one. Folders are never removed.
fn remove_existing(file: &Path) -> io::Result<()> {
    match fs::symlink_metadata(file) {
        Ok(metadata) if metadata.is_dir() => Err(io::Error::other("a folder is in the way")),
        Ok(_) => fs::remove_file(file),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}
