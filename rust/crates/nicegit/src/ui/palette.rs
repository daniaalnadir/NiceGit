//! A keyboard-driven list of actions, branches, and repositories. Commands call the same app
//! actions as buttons, so their safety checks still apply.

use std::path::PathBuf;

use egui::{Key, RichText};
use egui_phosphor::regular as icon;
use nicegit_core::Branch;

use crate::app::NiceGitApp;
use crate::i18n::{tr, tr_fmt};
use crate::tools;

#[derive(Default)]
pub struct PaletteState {
    query: String,
    selection: usize,
    focused: bool,
}

#[derive(Clone)]
enum Run {
    Mission,
    AskAi,
    PullRequest(String),
    /// Opens a page of the repository on its host, as its full address.
    OpenHosted(String),
    /// Opens a web address that is not a page of the repository, such as a feedback form.
    Link(String),
    Shortcuts,
    CheckForUpdates,
    WhatsNew,
    /// Starts the first-run welcome and tour again.
    Tour,
    ShowTip,
    Fetch,
    FetchRemote(String),
    Pull,
    Push,
    ForcePush,
    Refresh,
    StageAll,
    UnstageAll,
    Undo,
    Redo,
    Terminal,
    Settings,
    GoToFile,
    GoToHead,
    GoToUpstream,
    Open,
    FindRepositories,
    Clone,
    NewRepository,
    Tool(&'static str),
    /// Turns Git's conflict memory (`rerere`) on or off for this repository.
    RememberResolutions(bool),
    Checkout(Branch),
    Repository(PathBuf),
    /// Opens a saved workspace's folders as tabs, by its name.
    OpenWorkspace(String),
    ApplyPatch,
    /// Opens the window that folds staged changes into earlier commits.
    Absorb,
    Identity {
        name: String,
        email: String,
        signing_key: Option<String>,
    },
    Publish,
    Continue(nicegit_core::Operation),
    Abort(nicegit_core::Operation),
    Bisect(nicegit_core::bisect::BisectMark),
    EndBisect,
    PruneWorktrees,
    /// Opens the Worktrees window with a new worktree at HEAD chosen.
    NewWorktree,
    /// Opens the worktree at this path as the repository.
    OpenWorktree(String),
    /// Runs the Repository-scope custom action at this position in the settings.
    CustomAction(usize),
}

struct Command {
    title: String,
    detail: String,
    glyph: &'static str,
    enabled: bool,
    run: Run,
}

/// Orders commands by how well `query` matches their title: every query character must
/// appear in order; earlier, word-starting, and consecutive matches rank higher.
pub(crate) fn score(title: &[char], needle: &[char]) -> Option<i32> {
    let (mut score, mut position, mut previous) = (0i32, 0usize, -2isize);
    for character in needle {
        let found = title[position..].iter().position(|c| c == character)? + position;
        let word_start = found == 0 || !title[found - 1].is_alphanumeric();
        score += if word_start { 8 } else { 1 } + if found as isize == previous + 1 { 8 } else { 0 } - (found.min(20) / 4) as i32;
        previous = found as isize;
        position = found + 1;
    }
    Some(score)
}

fn ranked(commands: Vec<Command>, query: &str) -> Vec<Command> {
    let needle: Vec<char> = query.to_lowercase().chars().filter(|c| !c.is_whitespace()).collect();
    if needle.is_empty() {
        return commands;
    }
    let mut scored: Vec<(Command, i32)> = commands
        .into_iter()
        .filter_map(|command| {
            let title: Vec<char> = command.title.to_lowercase().chars().collect();
            score(&title, &needle).map(|s| (command, s))
        })
        .collect();
    scored.sort_by_key(|entry| std::cmp::Reverse(entry.1));
    scored.into_iter().map(|(command, _)| command).collect()
}

impl NiceGitApp {
    pub fn toggle_palette(&mut self) {
        self.palette = if self.palette.is_some() { None } else { Some(PaletteState::default()) };
    }

    fn commands(&self) -> Vec<Command> {
        let snapshot = self.snapshot();
        let has = snapshot.is_some();
        let idle = self.idle();
        let clean = snapshot.is_some_and(|s| s.operation.is_none());
        let command = |title: &str, detail: &str, glyph: &'static str, enabled: bool, run: Run| Command {
            title: title.into(),
            detail: detail.into(),
            glyph,
            enabled,
            run,
        };
        // The checkout's name when it can have a pull request, opened from the palette.
        let pull_request = snapshot.and_then(|s| {
            let current = s.branches.iter().find(|b| b.is_current && !b.is_remote)?;
            let target = crate::git_ext::pull_request_target(s, current, self.settings.listed_hosts())?;
            Some((current.name.clone(), target.repository.create_label(), target.repository.cli_name()))
        });
        let mut list = vec![
            command(tr("Fetch"), tr("Download from all remotes"), icon::CLOUD_ARROW_DOWN, idle, Run::Fetch),
            command(
                tr("Pull"),
                tr("Fetch, then pull the current branch as Settings chooses"),
                icon::ARROW_LINE_DOWN,
                idle && clean,
                Run::Pull,
            ),
            command(tr("Push"), tr("Send the current branch to its upstream"), icon::ARROW_LINE_UP, idle, Run::Push),
            command(
                tr("Force push…"),
                tr("Replace the remote branch with yours, if no one pushed since you last fetched"),
                icon::WARNING,
                idle && snapshot.is_some_and(|s| s.is_on_branch() && s.operation.is_none() && s.upstream.is_some()),
                Run::ForcePush,
            ),
            command(tr("Refresh"), "Ctrl/Cmd-R", icon::ARROWS_CLOCKWISE, has && self.busy.is_none(), Run::Refresh),
            command(tr("Stage all changes"), "", icon::PLUS_CIRCLE, idle && snapshot.is_some_and(|s| !s.status.is_empty()), Run::StageAll),
            command(
                tr("Unstage all changes"),
                "",
                icon::MINUS_CIRCLE,
                idle && snapshot.is_some_and(|s| s.staged_count() > 0),
                Run::UnstageAll,
            ),
            command(tr("Show terminal"), "Ctrl-`", icon::TERMINAL_WINDOW, has, Run::Terminal),
            command(tr("Settings"), tr("Appearance, graph colours, and diffs"), icon::GEAR, true, Run::Settings),
            command(tr("Keyboard shortcuts"), "Ctrl/Cmd-/", icon::KEYBOARD, true, Run::Shortcuts),
            command(tr("What’s New"), tr("Release notes"), icon::SPARKLE, true, Run::WhatsNew),
            command(tr("Check for updates…"), tr("Check for new versions"), icon::CLOUD_ARROW_DOWN, true, Run::CheckForUpdates),
            command(
                tr("Take the tour"),
                tr("Meet Sprig and try the basics in a practice repository"),
                icon::GRADUATION_CAP,
                true,
                Run::Tour,
            ),
            command(tr("Show a tip"), tr("The next tip about NiceGit, as a notice"), icon::LIGHTBULB, true, Run::ShowTip),
            command(
                tr("Report a problem"),
                tr("Open a GitHub issue with NiceGit's version and your platform filled in"),
                icon::BUG,
                true,
                Run::Link(crate::updates::bug_report_url()),
            ),
            command(
                tr("Request a feature"),
                tr("Open a GitHub feature request"),
                icon::LIGHTBULB,
                true,
                Run::Link(nicegit_core::feedback::FEATURE_REQUEST_URL.to_string()),
            ),
            command(tr("Open repository…"), "Ctrl/Cmd-O", icon::FOLDER_OPEN, self.busy.is_none(), Run::Open),
            command(
                tr("Find repositories in a folder…"),
                tr("Add every repository inside a folder"),
                icon::MAGNIFYING_GLASS,
                true,
                Run::FindRepositories,
            ),
            command(tr("Clone repository…"), "", icon::DOWNLOAD_SIMPLE, self.busy.is_none(), Run::Clone),
            command(tr("New repository…"), "", icon::PLUS, self.busy.is_none(), Run::NewRepository),
            command(tr("Repository settings"), tr("Identity, profiles, and remotes"), icon::GEAR_SIX, has, Run::Tool("settings")),
            command(
                tr("Git settings"),
                tr("This repository's Git configuration"),
                icon::SLIDERS_HORIZONTAL,
                has,
                Run::Tool("git_settings"),
            ),
            command(
                tr("Remember conflict resolutions: turn on"),
                tr("Reuse how you resolved a conflict when the same conflict happens again, as in a later rebase"),
                icon::GIT_DIFF,
                has && idle,
                Run::RememberResolutions(true),
            ),
            command(
                tr("Remember conflict resolutions: turn off"),
                tr("Stop recording how you resolve conflicts in this repository"),
                icon::GIT_DIFF,
                has && idle,
                Run::RememberResolutions(false),
            ),
            command(tr("Stashes"), tr("Save selected files, preview, apply, or delete stashes"), icon::ARCHIVE, has, Run::Tool("stashes")),
            command(tr("Search history"), tr("Shift-Ctrl/Cmd-F · every branch"), icon::MAGNIFYING_GLASS, has, Run::Tool("search")),
            command(tr("Search file contents"), "Alt-Ctrl/Cmd-F", icon::FILE_MAGNIFYING_GLASS, has, Run::Tool("grep")),
            command(tr("Go to file…"), tr("Find a tracked file by name"), icon::FILE, has, Run::GoToFile),
            command(
                tr("Go to HEAD"),
                tr("Select the checked-out commit in the history"),
                icon::GIT_COMMIT,
                snapshot.is_some_and(|s| s.head_hash.is_some()),
                Run::GoToHead,
            ),
            command(
                tr("Go to upstream"),
                &match snapshot.and_then(|s| s.upstream.as_deref()) {
                    Some(upstream) => tr_fmt!("Select {upstream}'s latest commit", upstream = upstream),
                    None => tr("Select the upstream's latest commit").into(),
                },
                icon::CLOUD,
                snapshot.is_some_and(|s| s.upstream.is_some()),
                Run::GoToUpstream,
            ),
            command(
                tr("Recover lost work"),
                tr("Commits from resets, rebases, and deleted branches"),
                icon::CLOCK_COUNTER_CLOCKWISE,
                has,
                Run::Tool("reflog"),
            ),
            command(tr("Command log"), "Alt-Ctrl/Cmd-L", icon::TERMINAL, true, Run::Tool("command_log")),
            command(
                tr("Snapshots…"),
                tr("Saved copies of your working files, to bring lost files back"),
                icon::FLOPPY_DISK,
                has,
                Run::Tool("snapshots"),
            ),
            command(
                tr("Insights"),
                tr("Commits over time, authors, and the files and folders that change most"),
                icon::CHART_BAR,
                has,
                Run::Tool("insights"),
            ),
            command(
                tr("Compare branch versions…"),
                tr("Which commits changed after a rebase, amend, or force push"),
                icon::GIT_DIFF,
                has,
                Run::Tool("range_diff"),
            ),
            command(tr("Clean up branches"), tr("Delete merged, inactive, or gone local branches"), icon::BROOM, has, Run::Tool("cleanup")),
            command(tr("Bisect"), tr("Find the commit that introduced a bug"), icon::BUG, has, Run::Tool("bisect")),
            command(tr("Worktrees"), tr("Linked worktrees"), icon::FOLDERS, has, Run::Tool("worktrees")),
            command(tr("Ask AI"), tr("Handover"), icon::SPARKLE, has, Run::AskAi),
            command("Mission Control", "Open repositories, agent tasks and reviews", icon::LAYOUT, has, Run::Mission),
            command(tr("Agents"), tr("Start a coding agent in a new worktree, and review its work"), icon::ROBOT, has, Run::Tool("agents")),
            command(tr("Submodules"), "", icon::PACKAGE, has, Run::Tool("submodules")),
            command("GitFlow", tr("Feature, release, and hotfix branches"), icon::FLOW_ARROW, has, Run::Tool("gitflow")),
            command("Git LFS", tr("Tracked patterns and large files"), icon::DATABASE, has, Run::Tool("lfs")),
            command(
                tr("Pull requests and issues"),
                tr("GitHub remotes, through the GitHub CLI"),
                icon::GITHUB_LOGO,
                has && snapshot.is_some_and(|s| !s.remotes.is_empty()),
                Run::Tool("github"),
            ),
            command(
                "Launchpad",
                tr("Open pull requests across your open repositories and workspaces"),
                icon::GIT_PULL_REQUEST,
                has,
                Run::Tool("launchpad"),
            ),
            command(tr("Apply patch…"), "", icon::FILE_PLUS, idle && clean, Run::ApplyPatch),
            command(
                tr("Absorb staged changes…"),
                tr("Fold staged changes into the unpushed commits that last changed their lines"),
                icon::GIT_MERGE,
                idle && clean && snapshot.is_some_and(|s| s.is_on_branch() && s.staged_count() > 0) && !self.has_unsaved_editor(),
                Run::Absorb,
            ),
        ];
        if let Some((branch, label, cli)) = pull_request {
            list.push(command(
                &label,
                &tr_fmt!("For the current branch, through the {cli}", cli = cli),
                icon::GIT_PULL_REQUEST,
                true,
                Run::PullRequest(branch),
            ));
        }
        // Hidden unless a remote on a supported host is chosen, as the pull request command is.
        if let Some(repository) = snapshot.and_then(|s| crate::git_ext::default_hosted_repository(s, self.settings.listed_hosts())) {
            let host = repository.kind.name();
            let mut pages = vec![
                (tr_fmt!("Open repository on {host}", host = host), crate::git_ext::host_glyph(repository.kind), repository.home_url()),
                (
                    tr_fmt!(
                        "Open {kind} on {host}",
                        kind = crate::git_ext::pull_request_label(repository.kind).to_lowercase(),
                        host = host
                    ),
                    icon::GIT_PULL_REQUEST,
                    repository.pull_requests_url(),
                ),
            ];
            // Actions is a GitHub page; the other hosts' pipelines are not offered here.
            if let Some(url) = repository.github_page_url("actions") {
                pages.push((tr_fmt!("Open Actions on {host}", host = host), icon::PLAY, url));
            }
            for (title, glyph, url) in pages {
                list.push(command(&title, &url, glyph, true, Run::OpenHosted(url.clone())));
            }
        }
        if let Some(snapshot) = snapshot {
            if snapshot.upstream.is_none() && snapshot.is_on_branch() && !snapshot.remotes.is_empty() {
                list.push(command(tr("Publish branch"), tr("Push it to a remote and track it"), icon::UPLOAD_SIMPLE, idle, Run::Publish));
            }
            if let Some(operation) = snapshot.operation {
                list.push(command(
                    &tr_fmt!("Continue {operation}", operation = operation.name()),
                    tr("After resolving conflicts"),
                    icon::PLAY,
                    idle,
                    Run::Continue(operation),
                ));
                list.push(command(
                    &tr_fmt!("Abort {operation}", operation = operation.name()),
                    tr("Return to the state before it started"),
                    icon::X_CIRCLE,
                    idle,
                    Run::Abort(operation),
                ));
            }
            if snapshot.worktrees.iter().any(|w| w.is_prunable) {
                list.push(command(
                    tr("Forget missing worktrees"),
                    tr("Worktree folders deleted outside Git"),
                    icon::BROOM,
                    idle,
                    Run::PruneWorktrees,
                ));
            }
            if snapshot.head_hash.is_some() {
                list.push(command(tr("New worktree…"), tr("Add a linked worktree at HEAD"), icon::FOLDERS, idle, Run::NewWorktree));
            }
            for worktree in snapshot.worktrees.iter().filter(|w| !w.is_bare && !w.is_prunable && w.path != snapshot.root_path) {
                let detail = match (&worktree.branch, worktree.is_detached) {
                    (Some(branch), false) => branch.clone(),
                    _ => tr("Detached HEAD").to_string(),
                };
                list.push(command(
                    &tr_fmt!("Open worktree {name}", name = worktree.folder_name()),
                    &detail,
                    icon::FOLDER_OPEN,
                    idle,
                    Run::OpenWorktree(worktree.path.clone()),
                ));
            }
        }
        if self.bisect_status().is_some() {
            use nicegit_core::bisect::BisectMark;
            if self.bisect_status().is_some_and(|s| s.first_bad.is_none() && s.testing.is_some()) {
                list.push(command(
                    tr("Bisect: mark good"),
                    tr("This commit does not have the problem"),
                    icon::CHECK_CIRCLE,
                    idle,
                    Run::Bisect(BisectMark::Good),
                ));
                list.push(command(
                    tr("Bisect: mark bad"),
                    tr("This commit has the problem"),
                    icon::X_CIRCLE,
                    idle,
                    Run::Bisect(BisectMark::Bad),
                ));
                list.push(command(
                    tr("Bisect: skip"),
                    tr("This commit cannot be tested"),
                    icon::SKIP_FORWARD,
                    idle,
                    Run::Bisect(BisectMark::Skip),
                ));
            }
            list.push(command(tr("End bisect"), tr("Return to the original checkout"), icon::BUG, idle, Run::EndBisect));
        }
        if let Some(step) = self.repo().and_then(|r| r.undo.last()) {
            let applies = snapshot.is_some_and(|s| step.applies_to(&s.current_branch));
            list.push(command(
                &tr_fmt!("Undo {name}", name = super::toolbar::step_name(step)),
                "",
                icon::ARROW_COUNTER_CLOCKWISE,
                idle && applies,
                Run::Undo,
            ));
        }
        if let Some(step) = self.repo().and_then(|r| r.redo.last()) {
            let applies = snapshot.is_some_and(|s| step.applies_to(&s.current_branch));
            list.push(command(
                &tr_fmt!("Redo {name}", name = super::toolbar::step_name(step)),
                "",
                icon::ARROW_CLOCKWISE,
                idle && applies,
                Run::Redo,
            ));
        }
        if let Some(snapshot) = snapshot {
            for branch in snapshot.branches.iter().filter(|b| !b.is_current && !b.is_detached()) {
                list.push(Command {
                    title: tr_fmt!("Switch to {name}", name = branch.display_name()),
                    detail: if branch.is_remote { tr("Remote branch").into() } else { tr("Local branch").into() },
                    glyph: if branch.is_remote { icon::CLOUD } else { icon::GIT_BRANCH },
                    enabled: idle && clean,
                    run: Run::Checkout(branch.clone()),
                });
            }
            for remote in &snapshot.remotes {
                list.push(command(
                    &tr_fmt!("Fetch {remote}", remote = remote),
                    tr("Download from this remote only"),
                    icon::CLOUD_ARROW_DOWN,
                    idle,
                    Run::FetchRemote(remote.clone()),
                ));
            }
        }
        // Saved identity profiles, from Repository Settings.
        let profiles: Vec<tools::repository_settings::StoredProfile> = self
            .worker
            .context
            .data_mut(|data| data.get_persisted(egui::Id::unique(tools::repository_settings::PROFILES_KEY)))
            .unwrap_or_default();
        for profile in profiles {
            let detail = if profile.signing_key.is_some() {
                tr_fmt!("{email} · signs commits", email = profile.email)
            } else {
                profile.email.clone()
            };
            list.push(Command {
                title: tr_fmt!("Use identity {name}", name = profile.name),
                detail,
                glyph: icon::USER_CIRCLE,
                enabled: idle,
                run: Run::Identity { name: profile.name, email: profile.email, signing_key: profile.signing_key },
            });
        }
        for (index, action) in self.custom_actions_in(crate::settings::ActionScope::Repository) {
            list.push(command(
                &tr_fmt!("Run {name}", name = action.name),
                tr("Custom action"),
                icon::TERMINAL_WINDOW,
                has && idle,
                Run::CustomAction(index),
            ));
        }
        let open: Vec<PathBuf> = self.repos.iter().map(|r| r.path.clone()).collect();
        for path in self.settings.recent.iter().chain(open.iter()) {
            if self.repo().is_some_and(|r| &r.path == path) || list.iter().any(|c| matches!(&c.run, Run::Repository(p) if p == path)) {
                continue;
            }
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            list.push(Command {
                title: tr_fmt!("Open {name}", name = name),
                detail: path.display().to_string(),
                glyph: icon::FOLDER,
                enabled: self.busy.is_none(),
                run: Run::Repository(path.clone()),
            });
        }
        for workspace in &self.settings.workspaces {
            list.push(Command {
                title: tr_fmt!("Open workspace {name}", name = workspace.name),
                detail: crate::ui::workspaces::repository_count(workspace.repositories.len()),
                glyph: icon::FOLDERS,
                enabled: self.busy.is_none(),
                run: Run::OpenWorkspace(workspace.name.clone()),
            });
        }
        list
    }

    /// The titles of the palette's enabled commands, for tests that try every one.
    #[cfg(test)]
    pub fn palette_command_titles(&self) -> Vec<String> {
        self.commands().into_iter().filter(|c| c.enabled).map(|c| c.title).collect()
    }

    /// Runs the palette command titled `title`, as choosing it in the palette would.
    #[cfg(test)]
    pub fn run_palette_command(&mut self, title: &str, ctx: &egui::Context) {
        if let Some(command) = self.commands().into_iter().find(|c| c.title == title) {
            self.run_command(command.run, ctx);
        }
    }

    fn run_command(&mut self, run: Run, ctx: &egui::Context) {
        match run {
            Run::Fetch => self.fetch(),
            Run::FetchRemote(remote) => self.fetch_remote(remote),
            Run::Pull => self.pull(),
            Run::Push => self.push(),
            Run::ForcePush => self.request_force_push(),
            Run::Refresh => self.load(true),
            Run::Mission => self.mission.open = true,
            Run::AskAi => self.ask_about(String::new()),
            Run::RememberResolutions(enabled) => self.act(tr("Remember conflict resolutions"), move |client, path| {
                client.set_rerere_enabled(enabled, path).map(|()| Some(crate::tools::conflict::remember_notice(enabled).to_string()))
            }),
            Run::StageAll => self.act_index("Stage all", |client, path| client.stage_all(path).map(|_| None)),
            Run::UnstageAll => self.act_index("Unstage all", |client, path| client.unstage_all(path).map(|_| None)),
            // The same confirmation as the toolbar's buttons.
            Run::Undo => self.confirm_undo(),
            Run::Redo => self.confirm_redo(),
            Run::Terminal => self.toggle_terminal(ctx),
            Run::Settings => self.show_settings = true,
            Run::CustomAction(index) => {
                let values = self.repository_values();
                self.start_custom_action(index, values);
            }
            Run::GoToFile => self.open_go_to_file(ctx),
            Run::GoToHead => self.go_to_head(),
            Run::GoToUpstream => self.go_to_upstream(),
            Run::PullRequest(name) => {
                let branch =
                    self.snapshot().and_then(|s| s.branches.iter().find(|b| !b.is_remote && b.is_current && b.name == name).cloned());
                if let Some(branch) = branch {
                    self.open_pull_request(ctx, &branch);
                }
            }
            Run::OpenHosted(url) | Run::Link(url) => crate::ui::changes::open_url(&url),
            Run::Shortcuts => self.show_shortcuts = true,
            Run::WhatsNew => self.open_highlights(),
            Run::CheckForUpdates => self.open_update_window(),
            Run::Tour => self.onboarding = Some(crate::ui::onboarding::Onboarding::Intro),
            Run::ShowTip => self.show_tip(),
            Run::Open => self.choose_folder(),
            Run::FindRepositories => self.choose_folder_to_find(ctx),
            Run::Clone => self.dialog = Some(crate::ui::dialogs::Dialog::clone_repository()),
            Run::NewRepository => self.create_repository(),
            Run::ApplyPatch => self.apply_patch(),
            Run::Absorb => {
                let window = self.snapshot().map(tools::absorb::AbsorbWindow::new);
                if let Some(window) = window {
                    self.open_tool(Box::new(window));
                }
            }
            Run::Publish => self.push(),
            Run::Continue(operation) => self
                .act_recording("Continue", operation.name(), move |client, path| client.continue_operation(operation, path).map(|_| None)),
            Run::Abort(operation) => self.confirm(
                tr_fmt!("Abort the {operation}?", operation = operation.name()),
                tr("Git returns the branch and files to the state before it started. Resolutions you made are lost."),
                tr("Abort"),
                crate::ui::dialogs::Pending::Abort(operation),
            ),
            Run::Bisect(mark) => {
                if let Some(testing) = self.bisect_status().and_then(|s| s.testing) {
                    self.act(tr("Mark bisect"), self.guard_rewrite(move |client, path| client.mark_bisect(mark, &testing, path).map(Some)));
                }
            }
            Run::EndBisect => self.act(
                tr("End bisect"),
                self.guard_rewrite(|client, path| client.end_bisect(path).map(|_| Some(tr("Ended the bisect.").into()))),
            ),
            Run::PruneWorktrees => self.act(tr("Forget missing worktrees"), |client, path| {
                client.prune_worktrees(path).map(|_| Some(tr("Forgot missing worktrees.").into()))
            }),
            Run::Identity { name, email, signing_key } => self.act(tr("Apply identity"), move |client, path| {
                client
                    .apply_identity(&name, &email, signing_key.as_deref(), path)
                    .map(|_| Some(tr_fmt!("This repository now commits as {name} <{email}>.", name = name, email = email)))
            }),
            Run::Checkout(branch) => self.checkout(branch),
            Run::Repository(path) => self.open(path),
            Run::NewWorktree => {
                if let Some(head) = self.snapshot().and_then(|s| s.head_hash.clone()) {
                    self.open_tool(Box::new(tools::worktrees::WorktreesWindow::for_new_branch(head, "HEAD".into())));
                }
            }
            Run::OpenWorktree(path) => self.open(PathBuf::from(path)),
            Run::OpenWorkspace(name) => self.open_workspace(&name),
            Run::Tool(name) => {
                let remote = self.snapshot().and_then(|s| s.remotes.iter().find(|r| *r == "origin").or(s.remotes.first()).cloned());
                let tool: Option<Box<dyn tools::ToolWindow>> = match name {
                    "settings" => Some(Box::new(tools::repository_settings::RepositorySettingsWindow::new())),
                    "git_settings" => Some(Box::new(tools::git_settings::GitSettingsWindow::new())),
                    "stashes" => Some(Box::new(tools::stash::StashWindow::new())),
                    "search" => Some(Box::new(tools::commit_search::CommitSearchWindow::new())),
                    "grep" => Some(Box::new(tools::content_search::ContentSearchWindow::new(None))),
                    "reflog" => Some(Box::new(tools::reflog::ReflogWindow::new())),
                    "command_log" => Some(Box::new(tools::command_log::CommandLogWindow::new())),
                    "snapshots" => Some(Box::new(tools::snapshots::SnapshotsWindow::new())),
                    "insights" => Some(Box::new(tools::insights::InsightsWindow::new())),
                    "range_diff" => {
                        // The checkout's branch is compared with its earlier version, when it has one.
                        let start = match self.snapshot() {
                            Some(snapshot) if snapshot.is_on_branch() => tools::range_diff::Start::Branch(snapshot.current_branch.clone()),
                            _ => tools::range_diff::Start::Blank,
                        };
                        Some(Box::new(tools::range_diff::RangeDiffWindow::new(start)))
                    }
                    "cleanup" => Some(Box::new(tools::branch_cleanup::BranchCleanupWindow::new())),
                    "bisect" => Some(Box::new(tools::bisect::BisectWindow::new())),
                    "worktrees" => Some(Box::new(tools::worktrees::WorktreesWindow::new())),
                    "agents" => Some(Box::new(tools::agents::AgentsWindow::new())),
                    "submodules" => Some(Box::new(tools::submodules::SubmodulesWindow::new())),
                    "gitflow" => Some(Box::new(tools::gitflow::GitFlowWindow::new())),
                    "lfs" => Some(Box::new(tools::lfs::LfsWindow::new())),
                    "github" => remote.map(|r| {
                        let hosts = self.settings.github_enterprise_hosts.clone();
                        Box::new(tools::github::GitHubWindow::new(r, hosts)) as Box<dyn tools::ToolWindow>
                    }),
                    "launchpad" => Some(Box::new(tools::launchpad::LaunchpadWindow::for_app(self))),
                    _ => None,
                };
                if let Some(tool) = tool {
                    self.open_tool(tool);
                }
            }
        }
    }

    /// Opens windows named in `NICEGIT_DEBUG_OPEN` (comma-separated) once the repository loads,
    /// so screenshots of each window can be taken without clicking. Debug builds only.
    pub fn debug_open(&mut self, ctx: &egui::Context) {
        if !cfg!(debug_assertions) || self.snapshot().is_none() {
            return;
        }
        let Some(names) = std::env::var("NICEGIT_DEBUG_OPEN").ok() else { return };
        // SAFETY: only read once at start-up in debug builds, before other threads use it.
        unsafe { std::env::remove_var("NICEGIT_DEBUG_OPEN") };
        let snapshot = self.snapshot().cloned().expect("loaded");
        let head = snapshot.head_hash.clone().unwrap_or_default();
        // Three commits back along HEAD's first parents.
        let mut base = head.clone();
        for _ in 0..3 {
            base = snapshot.commits.iter().find(|c| c.hash == base).and_then(|c| c.parents.first().cloned()).unwrap_or(base);
        }
        let file = snapshot.status.first().map(|e| e.path.clone()).unwrap_or_else(|| "README.md".into());
        for name in names.split(',') {
            match name {
                "palette" => self.palette = Some(PaletteState::default()),
                "settings" => self.show_settings = true,
                "whats-new" => self.open_highlights(),
                "update-notice" => self.new_version_notice = true,
                "split" => self.settings.split_diff = true,
                "light" => self.applied_light_preview(ctx),
                "repository" => self.run_command(Run::Tool("settings"), ctx),
                "terminal" => self.toggle_terminal(ctx),
                "inspector" => self.select_commit(head.clone()),
                "change" => self.select_working_tree(),
                "blame" => self.open_tool(Box::new(tools::blame::BlameWindow::new("README.md".into(), None))),
                "history" => self.open_tool(Box::new(tools::file_history::FileHistoryWindow::new("README.md".into()))),
                "rebase" => self.open_tool(Box::new(tools::interactive_rebase::InteractiveRebaseWindow::new(base.clone(), &snapshot))),
                "reset" => self.open_tool(Box::new(tools::reset::ResetWindow::new(base.clone(), "An older commit".into(), &snapshot))),
                "compare" => self.open_tool(Box::new(tools::compare::CompareWindow::new(base.clone(), None))),
                "editor" => self.open_tool(Box::new(tools::editor::EditorWindow::new(
                    self.repo().map(|r| r.path.clone()).unwrap_or_default(),
                    file.clone(),
                ))),
                other => self.run_command(Run::Tool(Box::leak(other.to_string().into_boxed_str())), ctx),
            }
        }
    }

    /// Shows the light appearance for this session only, without changing saved settings.
    fn applied_light_preview(&mut self, ctx: &egui::Context) {
        crate::theme::apply(ctx, crate::theme::Appearance::Light);
        ctx.set_theme(egui::ThemePreference::Light);
        self.preview_light = true;
    }

    pub fn palette_window(&mut self, ctx: &egui::Context) {
        let Some(mut state) = self.palette.take() else { return };
        let matches = ranked(self.commands(), &state.query);
        state.selection = state.selection.min(matches.len().saturating_sub(1));
        let mut chosen: Option<Run> = None;
        let mut close = false;
        let modal = crate::ui::windows::modal(ctx, egui::Id::unique("palette"), |ui| {
            let c = crate::ui::reading_colors(ui);
            ui.set_width(660.0_f32.min(ui.ctx().content_rect().width() - 64.));
            ui.horizontal(|ui| {
                ui.label(RichText::new(icon::COMMAND).size(18.0).color(c.muted));
                let field = ui.add(
                    egui::TextEdit::singleline(&mut state.query)
                        .hint_text(tr("Type a command, branch, or repository"))
                        .frame(egui::Frame::NONE)
                        .font(egui::FontId::proportional(17.0))
                        .desired_width(f32::INFINITY),
                );
                crate::tools::widgets::name_text_field(&field, tr("Type a command, branch, or repository"));
                if !state.focused {
                    field.request_focus();
                    state.focused = true;
                }
                if field.changed() {
                    state.selection = 0;
                }
            });
            ui.separator();
            let (down, up, enter, escape) = ui.input(|i| {
                (i.key_pressed(Key::ArrowDown), i.key_pressed(Key::ArrowUp), i.key_pressed(Key::Enter), i.key_pressed(Key::Escape))
            });
            if down {
                state.selection = (state.selection + 1).min(matches.len().saturating_sub(1));
            }
            if up {
                state.selection = state.selection.saturating_sub(1);
            }
            if escape {
                close = true;
            }
            egui::ScrollArea::vertical().max_height(380.0).auto_shrink([false, true]).show(ui, |ui| {
                if matches.is_empty() {
                    ui.label(RichText::new(tr("No matching commands")).color(c.muted));
                }
                for (index, command) in matches.iter().enumerate() {
                    let selected = index == state.selection;
                    let frame = egui::Frame::new()
                        .fill(if selected { ui.visuals().selection.bg_fill } else { egui::Color32::TRANSPARENT })
                        .corner_radius(6.0)
                        .inner_margin(egui::Margin::symmetric(10, 6));
                    let response = frame
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                let color = if command.enabled { ui.visuals().text_color() } else { c.muted.gamma_multiply(0.6) };
                                ui.label(RichText::new(command.glyph).color(c.muted));
                                ui.label(RichText::new(&command.title).color(color));
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    ui.add(egui::Label::new(RichText::new(&command.detail).small().color(c.muted)).truncate());
                                });
                            });
                        })
                        .response
                        .interact(egui::Sense::click());
                    // Each command is a row a screen reader reads by its name and description, with
                    // whether it is the one Enter will run.
                    response.widget_info(|| {
                        let name = if command.detail.is_empty() {
                            command.title.clone()
                        } else {
                            format!("{}, {}", command.title, command.detail)
                        };
                        egui::WidgetInfo::labeled(egui::Role::ListItem, command.enabled, name)
                    });
                    crate::tools::widgets::mark_selected(ui.ctx(), response.id, selected);
                    if selected && (down || up) {
                        response.scroll_to_me(None);
                    }
                    if response.clicked() && command.enabled {
                        chosen = Some(command.run.clone());
                    }
                }
            });
            if enter {
                if let Some(command) = matches.get(state.selection).filter(|c| c.enabled) {
                    chosen = Some(command.run.clone());
                }
            }
        });
        if modal.should_close() {
            close = true;
        }
        if let Some(run) = chosen {
            self.run_command(run, ctx);
        } else if !close {
            self.palette = Some(state);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::score;

    fn s(title: &str, query: &str) -> Option<i32> {
        score(&title.chars().collect::<Vec<_>>(), &query.chars().collect::<Vec<_>>())
    }

    #[test]
    fn word_starts_and_runs_rank_higher() {
        assert!(s("fetch", "ft").is_some());
        assert!(s("fetch", "xz").is_none());
        assert!(s("stage all changes", "sac").unwrap() > s("discard all changes", "sac").unwrap_or(i32::MIN));
        assert!(s("push", "pu").unwrap() > s("stash pop", "pu").unwrap_or(i32::MIN));
    }
}
