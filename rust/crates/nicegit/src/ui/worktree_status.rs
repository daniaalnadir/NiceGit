//! The live status of linked worktrees, read in the background for the checked-out repository
//! and shown by the sidebar, the graph labels, and the toolbar. Only the active repository reads:
//! a background tab keeps the status it had when it was last active.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use nicegit_core::{GitClient, Snapshot, WorktreeSummary};

use crate::app::NiceGitApp;
use crate::tools::Task;

/// How long a worktree status stays fresh while the window is focused.
const REFRESH_EVERY: Duration = Duration::from_secs(10);

/// The shortest gap between reads asked for by a new snapshot. Snapshots arrive with every
/// watched change, and each read runs two Git processes per worktree.
const SOONEST: Duration = Duration::from_secs(2);

/// The branches and detached HEADs checked out in the other worktrees of a repository, so the
/// graph can mark them. The checkout this window shows is left out.
#[derive(Default)]
pub(crate) struct OtherCheckouts {
    /// Local branch name to the path of the worktree that has it checked out.
    pub branches: HashMap<String, String>,
    /// Commit to the folder name and path of the worktree whose detached HEAD is that commit.
    pub detached: HashMap<String, (String, String)>,
    /// Worktree path to the coding agent that made it, and how many paths it has changed.
    pub agents: HashMap<String, AgentAt>,
    /// The shown branches, looked up by name, built once per frame for every row's labels.
    pub branches_index: Option<BranchIndex>,
}

/// Where each shown branch is in the snapshot's list, by the names the graph's labels look up.
/// With thousands of branches, building this for each row made every frame slow.
#[derive(Default)]
pub(crate) struct BranchIndex {
    /// Local branch name to its position.
    pub locals: HashMap<String, usize>,
    /// A remote branch's display name, such as "origin/main", to its position.
    pub remotes: HashMap<String, usize>,
    /// A remote branch's full ref, as an upstream names it, to its position.
    pub remote_refs: HashMap<String, usize>,
}

impl BranchIndex {
    /// The index of `snapshot`'s branches, leaving out `hidden` (full ref names).
    pub(crate) fn new(snapshot: &Snapshot, hidden: &[String]) -> Self {
        let mut index = Self::default();
        for (position, branch) in snapshot.branches.iter().enumerate() {
            if !hidden.is_empty() && hidden.contains(&branch.full_ref()) {
                continue;
            }
            if branch.is_remote {
                index.remotes.insert(branch.display_name(), position);
                index.remote_refs.insert(format!("refs/{}", branch.name), position);
            } else {
                index.locals.insert(branch.name.clone(), position);
            }
        }
        index
    }
}

/// A coding agent's worktree, as the graph shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct AgentAt {
    /// The agent's name, such as "Claude".
    pub name: &'static str,
    /// The paths with uncommitted changes in its worktree, from the last status read.
    pub changed: usize,
}

impl AgentAt {
    /// Whether the agent has uncommitted work, which the graph marks as live.
    pub(crate) fn working(self) -> bool {
        self.changed > 0
    }
}

impl OtherCheckouts {
    #[cfg(test)]
    pub(crate) fn of(snapshot: &Snapshot) -> Self {
        Self::with_status(snapshot, &[])
    }

    /// The other checkouts, with each agent worktree's changes from `summaries`.
    pub(crate) fn with_status(snapshot: &Snapshot, summaries: &[WorktreeSummary]) -> Self {
        let mut found = Self::default();
        for worktree in snapshot.worktrees.iter().filter(|w| !w.is_bare && w.path != snapshot.root_path) {
            if let Some(name) = worktree.agent() {
                let changed = summaries.iter().find(|s| s.path == worktree.path).map_or(0, |s| s.changed_paths);
                found.agents.insert(worktree.path.clone(), AgentAt { name, changed });
            }
            if let Some(branch) = worktree.branch.as_ref().filter(|_| !worktree.is_detached) {
                found.branches.insert(branch.clone(), worktree.path.clone());
            }
            if let (true, Some(head)) = (worktree.is_detached, worktree.head.as_ref()) {
                found.detached.insert(head.clone(), (worktree.folder_name(), worktree.path.clone()));
            }
        }
        found
    }
}

impl NiceGitApp {
    /// Starts a read of every linked worktree's status for repository `index`. Only the active
    /// repository reads, one read at a time, and only when it has a linked worktree.
    pub(crate) fn start_worktree_read(&mut self, index: usize) {
        if index != self.active {
            return;
        }
        let Some(repo) = self.repos.get_mut(index) else { return };
        if repo.snapshot.as_ref().is_none_or(|s| s.worktrees.len() < 2) {
            return;
        }
        // A read already running, or one started moments ago, is followed by another shortly.
        if repo.worktree_read.is_some() || repo.worktree_read_at.is_some_and(|at| at.elapsed() < SOONEST) {
            repo.worktree_read_wanted = true;
            return;
        }
        repo.worktree_read_wanted = false;
        let path = repo.path.clone();
        let context = self.worker.context.clone();
        let repo = &mut self.repos[index];
        repo.worktree_read = Some(Task::spawn(&context, move || GitClient::new().worktree_summaries(&path)));
        repo.worktree_read_at = Some(Instant::now());
    }

    /// Keeps the summaries once their read arrives. A failed read keeps the last good list.
    pub(crate) fn receive_worktree_reads(&mut self) {
        for repo in &mut self.repos {
            let Some(task) = repo.worktree_read.as_mut() else { continue };
            if let Some(result) = task.get().cloned() {
                repo.worktree_read = None;
                if let Ok(list) = result {
                    repo.worktree_summaries = list;
                }
            }
        }
    }

    /// Starts a fresh read for the active repository when the last one is old and the window has
    /// focus, and asks for a repaint when it is due so an idle window still refreshes.
    pub(crate) fn refresh_worktree_summaries(&mut self, ctx: &egui::Context) {
        let Some(repo) = self.repo() else { return };
        if !repo.snapshot.as_ref().is_some_and(|s| s.worktrees.len() >= 2) {
            return;
        }
        let gap = if repo.worktree_read_wanted { SOONEST } else { REFRESH_EVERY };
        let due = repo.worktree_read_at.is_none_or(|at| at.elapsed() >= gap);
        let idle_read = repo.worktree_read.is_none();
        let wanted = repo.worktree_read_wanted;
        if (wanted || ctx.input(|i| i.focused)) && due && idle_read {
            let active = self.active;
            self.start_worktree_read(active);
        }
        ctx.request_repaint_after(if wanted { SOONEST } else { REFRESH_EVERY });
    }

    /// The cached status of the worktree at `path` in the active repository, if it has been read.
    pub(crate) fn worktree_summary(&self, path: &str) -> Option<&WorktreeSummary> {
        self.repo()?.worktree_summaries.iter().find(|summary| summary.path == path)
    }
}
