//! Preferences and per-checkout state remembered across launches. Stored by eframe in the
//! platform's app data folder; nothing is sent anywhere.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use nicegit_core::client::PullStrategy;
use serde::{Deserialize, Serialize};

use crate::claude::ClaudeModel;
use crate::conventional::ConventionalCommits;
use crate::i18n::Locale;
use crate::issue_links::IssueLinkRule;
use crate::theme::{Appearance, ColorTheme, GraphPalette};
use crate::tools::image_diff::ImageDiffMode;

pub const STORAGE_KEY: &str = "nicegit.settings";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum FileView {
    #[default]
    Path,
    Tree,
}

/// What the toolbar's combined Fetch and Pull button does when clicked.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum SyncAction {
    /// Download from all remotes without changing the current branch.
    #[default]
    Fetch,
    /// Fetch, then fast-forward the current branch.
    Pull,
}

/// How Pull brings the upstream's commits into the current branch. `FollowGit` reads Git's own
/// configuration for each pull, so a repository set up for rebasing keeps rebasing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum PullSetting {
    /// Git's `pull.rebase`, `branch.<name>.rebase`, and `pull.ff`; with none set, fast-forward only.
    #[default]
    FollowGit,
    FastForwardOnly,
    Merge,
    Rebase,
}

impl PullSetting {
    pub const ALL: [PullSetting; 4] = [PullSetting::FollowGit, PullSetting::FastForwardOnly, PullSetting::Merge, PullSetting::Rebase];

    pub fn title(self) -> &'static str {
        match self {
            PullSetting::FollowGit => crate::i18n::tr("Follow Git's settings"),
            PullSetting::FastForwardOnly => crate::i18n::tr("Fast-forward only"),
            PullSetting::Merge => crate::i18n::tr("Merge"),
            PullSetting::Rebase => crate::i18n::tr("Rebase"),
        }
    }

    /// The strategy this setting names, or `None` when it follows Git's configuration.
    pub fn strategy(self) -> Option<PullStrategy> {
        match self {
            PullSetting::FollowGit => None,
            PullSetting::FastForwardOnly => Some(PullStrategy::FastForwardOnly),
            PullSetting::Merge => Some(PullStrategy::Merge),
            PullSetting::Rebase => Some(PullStrategy::Rebase),
        }
    }
}

/// Which branches the commit graph shows. Mirrors `nicegit_core::HistoryScope`, which has no
/// serialisation of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum HistoryScope {
    /// Every branch, tag, and remote-tracking branch.
    #[default]
    All,
    /// Local branches, and HEAD even when it is detached.
    Local,
    /// HEAD and its upstream.
    Current,
}

impl From<HistoryScope> for nicegit_core::HistoryScope {
    fn from(scope: HistoryScope) -> Self {
        match scope {
            HistoryScope::All => nicegit_core::HistoryScope::All,
            HistoryScope::Local => nicegit_core::HistoryScope::Local,
            HistoryScope::Current => nicegit_core::HistoryScope::Current,
        }
    }
}

/// How many unchanged lines a diff shows around each change.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum DiffContextSetting {
    /// Three lines, as Git shows by default.
    #[default]
    Three,
    Ten,
    TwentyFive,
    WholeFile,
}

impl DiffContextSetting {
    pub const ALL: [Self; 4] = [Self::Three, Self::Ten, Self::TwentyFive, Self::WholeFile];

    pub fn label(self) -> &'static str {
        match self {
            Self::Three => crate::i18n::tr("3 lines"),
            Self::Ten => crate::i18n::tr("10 lines"),
            Self::TwentyFive => crate::i18n::tr("25 lines"),
            Self::WholeFile => crate::i18n::tr("Whole file"),
        }
    }

    /// The context Git is asked for. Three is spelled out, not left to Git, so the setting means
    /// exactly three lines whatever the user's `diff.context` says.
    pub fn context(self) -> nicegit_core::diff::DiffContext {
        use nicegit_core::diff::DiffContext;
        match self {
            Self::Three => DiffContext::Lines(3),
            Self::Ten => DiffContext::Lines(10),
            Self::TwentyFive => DiffContext::Lines(25),
            Self::WholeFile => DiffContext::WholeFile,
        }
    }
}

/// A commit message being written, kept per checkout (repository and branch).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Draft {
    pub summary: String,
    pub description: String,
}

impl Draft {
    pub fn is_empty(&self) -> bool {
        self.summary.trim().is_empty() && self.description.trim().is_empty()
    }

    /// The full message: the summary, a blank line, then the description.
    pub fn message(&self) -> String {
        let summary = self.summary.trim();
        let description = self.description.trim_end();
        if description.trim().is_empty() {
            summary.to_string()
        } else {
            format!("{summary}\n\n{description}")
        }
    }

    pub fn from_message(message: &str) -> Self {
        let message = message.trim_end();
        match message.split_once('\n') {
            Some((summary, rest)) => Draft { summary: summary.to_string(), description: rest.trim_start_matches('\n').to_string() },
            None => Draft { summary: message.to_string(), description: String::new() },
        }
    }

    /// Whether `trailer` (a whole line such as `Co-authored-by: Ana <ana@example.com>`) is one of
    /// the description's lines.
    pub fn has_trailer(&self, trailer: &str) -> bool {
        self.description.split('\n').any(|line| same_trailer(line, trailer))
    }

    /// Adds `trailer` (a whole line such as `Co-authored-by: Ana <ana@example.com>`) to the end
    /// of the description, or removes it when it is already there. Trailers go in a final
    /// paragraph of their own, after a blank line, as `git interpret-trailers` expects.
    pub fn toggle_trailer(&mut self, trailer: &str) {
        let trailer = trailer.trim_end();
        let text = self.description.trim_end();
        if self.has_trailer(trailer) {
            // Work through the paragraphs. A paragraph left empty by the removal takes one
            // neighbouring blank line with it, so no blank lines are left behind.
            let lines: Vec<&str> = text.split('\n').collect();
            let mut out: Vec<&str> = Vec::new();
            let mut index = 0;
            while index < lines.len() {
                if lines[index].trim().is_empty() {
                    out.push(lines[index]);
                    index += 1;
                    continue;
                }
                let end = lines[index..].iter().position(|line| line.trim().is_empty()).map_or(lines.len(), |offset| index + offset);
                let kept: Vec<&str> = lines[index..end].iter().copied().filter(|line| !same_trailer(line, trailer)).collect();
                if !kept.is_empty() {
                    out.extend(kept);
                } else if out.last().is_some_and(|line| line.trim().is_empty()) {
                    out.pop();
                } else if end < lines.len() {
                    // The paragraph opened the text, so the blank line after it goes instead.
                    index = end + 1;
                    continue;
                }
                index = end;
            }
            while out.last().is_some_and(|line| line.trim().is_empty()) {
                out.pop();
            }
            self.description = out.join("\n");
        } else if text.trim().is_empty() {
            self.description = trailer.to_string();
        } else {
            let mut lines: Vec<&str> = text.split('\n').collect();
            // A trailer joins a last paragraph that is already all trailers; otherwise it starts
            // a new paragraph after a blank line.
            let start = lines.iter().rposition(|line| line.trim().is_empty()).map_or(0, |position| position + 1);
            let last = &lines[start..];
            if last.is_empty() || !last.iter().all(|line| is_trailer_line(line)) {
                lines.push("");
            }
            lines.push(trailer);
            self.description = lines.join("\n");
        }
    }
}

/// Whether `line` is a trailer, as `^[A-Za-z0-9-]+: \S` matches: a key of letters, digits and
/// hyphens, then a colon, a space and a value.
fn is_trailer_line(line: &str) -> bool {
    let line = line.trim_end();
    let Some((key, value)) = line.split_once(':') else { return false };
    !key.is_empty()
        && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        && value.strip_prefix(' ').and_then(|value| value.chars().next()).is_some_and(|c| !c.is_whitespace())
}

/// Whether `line` is `trailer`, ignoring trailing whitespace and the case of the key.
fn same_trailer(line: &str, trailer: &str) -> bool {
    let (line, trailer) = (line.trim_end(), trailer.trim_end());
    match (line.split_once(": "), trailer.split_once(": ")) {
        (Some((key, value)), Some((wanted_key, wanted_value))) => key.eq_ignore_ascii_case(wanted_key) && value == wanted_value,
        _ => line == trailer,
    }
}

/// Where a custom action is offered: the repository menu, a commit's menu, or a file's menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ActionScope {
    #[default]
    Repository,
    Commit,
    File,
}

impl ActionScope {
    pub const ALL: [ActionScope; 3] = [ActionScope::Repository, ActionScope::Commit, ActionScope::File];

    pub fn title(self) -> &'static str {
        match self {
            ActionScope::Repository => crate::i18n::tr("Repository"),
            ActionScope::Commit => crate::i18n::tr("Commit"),
            ActionScope::File => crate::i18n::tr("File"),
        }
    }
}

/// A command the person adds to NiceGit's menus, as Sourcetree's custom actions are. The program
/// runs directly, never through a shell; `arguments` is split into words, and placeholders such as
/// `{short_sha}` are filled in each word. See `custom_actions`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CustomAction {
    pub name: String,
    pub program: String,
    pub arguments: String,
    pub scope: ActionScope,
    /// Whether the output is shown in a window once the program finishes.
    pub show_output: bool,
    /// Whether a confirmation shows the exact command before it runs.
    pub confirm: bool,
}

/// A named group of repositories that open together, as GitKraken's workspaces do. The folders
/// are kept in tab order and are never changed on disk by saving, opening, or deleting one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Workspace {
    pub name: String,
    pub repositories: Vec<PathBuf>,
}

/// A profile: its own repository tabs and the name and email its commits are made with, such as
/// Work and Personal. Commits NiceGit makes in a profile's repositories use the profile's identity,
/// passed to Git as command-line configuration, so the repositories' own settings never change.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Profile {
    pub name: String,
    /// The name commits are made with; empty leaves the repository's own.
    pub author_name: String,
    /// The email commits are made with; empty leaves the repository's own.
    pub author_email: String,
    /// The key commits are signed with; set, it turns commit signing on in the profile's
    /// repositories. None leaves each repository's own signing settings.
    pub signing_key: Option<String>,
    /// The profile's tabs in order, saved when another profile is switched to.
    pub repositories: Vec<PathBuf>,
    /// The tab that was active when the profile was left.
    pub active: usize,
}

impl Profile {
    /// The identity commits in the profile's repositories use, if it sets one.
    pub fn identity(&self) -> Option<nicegit_core::runner::ProfileIdentity> {
        let identity = nicegit_core::runner::ProfileIdentity {
            name: self.author_name.trim().to_string(),
            email: self.author_email.trim().to_string(),
            signing_key: self.signing_key.as_deref().map(str::trim).filter(|key| !key.is_empty()).map(str::to_string),
        };
        (!identity.config().is_empty()).then_some(identity)
    }
}

/// The language the interface is shown in. `System` follows the operating system's language.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Language {
    #[default]
    System,
    English,
    German,
    French,
    Spanish,
    PortugueseBrazil,
    Japanese,
    ChineseSimplified,
}

impl Language {
    /// Every choice, in the order the Settings menu lists them.
    pub const ALL: [Language; 8] = [
        Language::System,
        Language::English,
        Language::German,
        Language::French,
        Language::Spanish,
        Language::PortugueseBrazil,
        Language::Japanese,
        Language::ChineseSimplified,
    ];

    /// The locale this choice shows. `System` asks the operating system once and keeps the answer;
    /// tests always get English, so they do not depend on the machine's language.
    pub fn resolve(self) -> Locale {
        match self {
            Language::System => system_locale(),
            Language::English => Locale::English,
            Language::German => Locale::German,
            Language::French => Locale::French,
            Language::Spanish => Locale::Spanish,
            Language::PortugueseBrazil => Locale::PortugueseBrazil,
            Language::Japanese => Locale::Japanese,
            Language::ChineseSimplified => Locale::ChineseSimplified,
        }
    }
}

/// The operating system's language, read once. It reads the environment only, so start-up
/// does not wait for a process.
fn system_locale() -> Locale {
    #[cfg(test)]
    {
        Locale::English
    }
    #[cfg(not(test))]
    {
        static SYSTEM: std::sync::OnceLock<Locale> = std::sync::OnceLock::new();
        *SYSTEM.get_or_init(|| sys_locale::get_locale().map_or(Locale::English, |tag| Locale::from_tag(&tag)))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub mission: crate::mission::Book,
    /// The language the interface is shown in.
    pub language: Language,
    pub appearance: Appearance,
    pub graph_palette: GraphPalette,
    /// The colour theme: Classic, or a pastel tint of the interface. Older settings read as Classic.
    pub color_theme: ColorTheme,
    /// Whether dark appearance uses `dark_color_theme` instead of `color_theme`.
    pub use_dark_theme: bool,
    /// The colour theme for dark appearance, when `use_dark_theme` is on.
    pub dark_color_theme: ColorTheme,
    pub split_diff: bool,
    /// Whether a diff shows changed words merged into one line, instead of whole lines.
    pub word_diff: bool,
    /// Whether code in diffs is coloured by its language.
    #[serde(default = "default_true")]
    pub syntax_highlighting: bool,
    pub ignore_whitespace: bool,
    pub auto_refresh: bool,
    /// How often the open repository is fetched from its remotes in the background, in
    /// minutes; 0 turns it off.
    pub auto_fetch_minutes: u32,
    /// How large the whole interface is drawn: 1.0 is normal size.
    pub zoom: f32,
    /// Whether the interface is drawn a quarter larger again, for people who find text small. The
    /// size itself is kept in `zoom`; this records the choice for the Settings checkbox.
    #[serde(default)]
    pub larger_text: bool,
    /// Whether animations are switched off, such as the fades and the eased motion of panels.
    #[serde(default)]
    pub reduce_motion: bool,
    /// The command that opens a file in the person's own editor, such as `code` or `zed`; the
    /// file's path is added after it. Empty when none is set.
    pub external_editor: String,
    pub file_view: FileView,
    pub show_repositories: bool,
    pub hide_guidance: bool,
    pub pin_repositories: bool,
    pub handovers: BTreeMap<String, crate::ui::desk::Handover>,
    pub assistant_model: String,
    /// Whether the toolbar's Fetch and Pull button fetches or pulls.
    pub sync_action: SyncAction,
    /// How Pull brings the upstream's commits in: fast-forward only, merge, or rebase.
    #[serde(default)]
    pub pull_setting: PullSetting,
    /// The history's columns: which are shown and how wide.
    pub history_columns: crate::ui::history_columns::HistoryColumns,
    /// Repositories open as tabs, in order.
    pub open: Vec<PathBuf>,
    pub active: usize,
    /// Recently opened repositories, newest first.
    pub recent: Vec<PathBuf>,
    /// When each recently opened repository was last opened, in seconds since the Unix epoch. Keyed
    /// like `recent`; repositories remembered before times were kept have none.
    #[serde(default)]
    pub recent_opened_at: BTreeMap<PathBuf, u64>,
    /// The repositories whose own Git settings run programs, which the person chose to trust. Keyed
    /// by the repository's path; the value is the fingerprint of those settings when trusted. A
    /// repository whose settings change is asked about again.
    #[serde(default)]
    pub trusted_repositories: BTreeMap<String, String>,
    /// Whether the Recent repositories list in the Repositories column is expanded.
    #[serde(default = "default_true")]
    pub recent_repositories_open: bool,
    /// Commit message drafts, keyed by checkout folder.
    pub drafts: BTreeMap<String, Draft>,
    /// GitHub Enterprise Server hosts, such as `git.example.com`. Their remotes work like
    /// github.com remotes. Stored lower-cased, without repeats.
    #[serde(default)]
    pub github_enterprise_hosts: Vec<String>,
    /// Self-hosted GitLab hosts, such as `gitlab.example.com`. Their remotes get Open on GitLab
    /// links, as gitlab.com remotes do. Stored lower-cased, without repeats.
    #[serde(default)]
    pub gitlab_hosts: Vec<String>,
    /// Self-hosted Gitea or Forgejo hosts, such as `git.example.com`. Their remotes get pull requests,
    /// issues, and Open on links. Stored lower-cased, without repeats. Tokens are not kept here.
    #[serde(default)]
    pub gitea_hosts: Vec<String>,
    /// Which branches the commit graph shows, in every repository.
    #[serde(default)]
    pub history_scope: HistoryScope,
    /// Whether the commit graph labels commits with remote branches, such as `origin/main`. A local
    /// branch that tracks one still shows its label either way.
    #[serde(default = "default_true")]
    pub show_remote_labels: bool,
    /// Whether the commit graph labels commits with their tags.
    #[serde(default = "default_true")]
    pub show_tag_labels: bool,
    /// Whether branches with an open pull or merge request show its checks as a dot, on the graph
    /// and in the sidebar. Turning it off also stops reading the requests.
    #[serde(default = "default_true")]
    pub show_branch_checks: bool,
    /// Whether the commit graph draws each stash as a row above the commit it was made on. The
    /// key is renamed so that settings saved while this was off still turn it on.
    #[serde(rename = "show_stashes_in_graph", default = "default_true")]
    pub show_stashes: bool,
    /// How many unchanged lines each diff shows around its changes.
    #[serde(default)]
    pub diff_context: DiffContextSetting,

    /// How a changed image's two versions are compared: side by side, swiped, faded, or by difference.
    #[serde(default)]
    pub image_diff_mode: ImageDiffMode,
    /// The folder clones go into by default. Set in Settings, or remembered from the parent folder
    /// of the first clone; the Clone dialog fills its destination from it.
    #[serde(default)]
    pub clone_folder: Option<PathBuf>,
    /// Whether saving a stash leaves staged changes in the index and the working files.
    #[serde(default)]
    pub stash_keep_index: bool,
    /// Whether saving a stash also takes untracked files. On by default, as it always was.
    #[serde(default = "default_true")]
    pub stash_include_untracked: bool,
    /// Whether saving a stash takes only the staged changes. The other two stash choices are
    /// unavailable while it is on, since Git's `--staged` takes neither.
    #[serde(default)]
    pub stash_staged_only: bool,
    /// Whether a cherry-pick notes the original commit in each new commit's message, as
    /// `git cherry-pick -x` does.
    #[serde(default)]
    pub cherry_pick_record_origin: bool,
    /// Whether the commit box offers Conventional Commits help: its type menu, scope, and Breaking.
    #[serde(default)]
    pub conventional_commits: ConventionalCommits,
    /// Whether the commit box offers a Draft button that writes a message with Claude from the
    /// staged changes. Off by default: nothing is sent unless this is on and Draft is clicked.
    #[serde(default)]
    pub draft_with_claude: bool,
    /// The Claude model that drafts use.
    #[serde(default)]
    pub claude_model: ClaudeModel,
    /// Branches hidden from the commit graph, keyed like `drafts`. Each entry is a full ref name,
    /// such as `refs/heads/feature`, so a local and a remote branch never collide.
    #[serde(default)]
    pub hidden_branches: BTreeMap<String, BTreeSet<String>>,
    /// The branch each checkout shows alone in the commit graph, keyed like `drafts`. The value is
    /// a full ref name, as `hidden_branches` holds them.
    #[serde(default)]
    pub solo_branch: BTreeMap<String, String>,
    /// Saved workspaces, in the order they were saved.
    #[serde(default)]
    pub workspaces: Vec<Workspace>,
    /// Profiles, in the order they were made.
    #[serde(default)]
    pub profiles: Vec<Profile>,
    /// The profile in use, by name; None uses no profile.
    #[serde(default)]
    pub active_profile: Option<String>,
    /// The tabs open with no profile in use, kept while a profile is.
    #[serde(default)]
    pub tabs_without_profile: Vec<PathBuf>,
    /// Whether NiceGit asks GitHub once a day for the newest version number.
    #[serde(default = "default_true")]
    pub check_for_updates: bool,
    /// Older preferences had only a check switch. Never silently opt those users into installation.
    #[serde(default)]
    pub update_mode: crate::updates::UpdateMode,
    #[serde(default)]
    pub last_seen_version: Option<String>,
    /// When the newest version was last read from GitHub, in seconds since the Unix epoch; 0 when
    /// it never was.
    #[serde(default)]
    pub last_update_check: u64,
    /// The newest version the last check found, when it is newer than this build. Kept so the
    /// notice still shows after a restart, before the next check.
    #[serde(default)]
    pub latest_version: Option<String>,
    /// A version the person dismissed the update notice for; the notice stays hidden for it.
    #[serde(default)]
    pub dismissed_update: Option<String>,
    /// Whether a desktop notification says when work started in NiceGit finishes while the window
    /// is in the background.
    #[serde(default = "default_true")]
    pub notify_when_finished: bool,
    /// Custom rules that link text in commit and stash messages, such as `JIRA-7`, in the order they
    /// were added.
    #[serde(default)]
    pub issue_links: Vec<IssueLinkRule>,
    /// Whether `#123` in messages links to the repository's host: its issues on GitHub, GitLab, and
    /// Bitbucket, merge requests for GitLab's `!123`, and work items for Azure DevOps' `AB#123`.
    #[serde(default = "default_true")]
    pub link_host_issues: bool,
    /// Commands the person added to the menus, in the order they were added.
    #[serde(default)]
    pub custom_actions: Vec<CustomAction>,
    /// Whether NiceGit saves snapshots of the working files in the background, and before actions
    /// that rewrite them, so files lost to an editor or a command can be brought back.
    #[serde(default = "default_true")]
    pub snapshots_enabled: bool,
    /// The least number of minutes between snapshots of a repository whose files keep changing.
    #[serde(default = "default_snapshot_minutes")]
    pub snapshot_interval_minutes: u32,
    /// How many days snapshots are kept before they are deleted.
    #[serde(default = "default_snapshot_days")]
    pub snapshot_keep_days: u32,
    /// Whether the first-run welcome and tour have been finished or skipped. Settings saved before the
    /// tour existed read as finished, so people who already use NiceGit never see it unasked.
    #[serde(default = "default_true")]
    pub onboarding_done: bool,
}

/// How many recently opened repositories are remembered.
pub const RECENT_LIMIT: usize = 30;

fn default_true() -> bool {
    true
}

fn default_snapshot_minutes() -> u32 {
    5
}

fn default_snapshot_days() -> u32 {
    7
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            language: Language::System,
            appearance: Appearance::System,
            graph_palette: GraphPalette::Standard,
            color_theme: ColorTheme::Classic,
            use_dark_theme: false,
            dark_color_theme: ColorTheme::Classic,
            split_diff: false,
            word_diff: false,
            larger_text: false,
            reduce_motion: false,
            syntax_highlighting: true,
            ignore_whitespace: false,
            auto_refresh: true,
            auto_fetch_minutes: 15,
            zoom: 1.0,
            external_editor: String::new(),
            file_view: FileView::Path,
            show_repositories: true,
            hide_guidance: false,
            pin_repositories: false,
            handovers: BTreeMap::new(),
            mission: Default::default(),
            assistant_model: String::new(),
            sync_action: SyncAction::Fetch,
            pull_setting: PullSetting::FollowGit,
            history_columns: Default::default(),
            open: Vec::new(),
            active: 0,
            recent: Vec::new(),
            recent_opened_at: BTreeMap::new(),
            trusted_repositories: BTreeMap::new(),
            recent_repositories_open: true,
            drafts: BTreeMap::new(),
            github_enterprise_hosts: Vec::new(),
            gitlab_hosts: Vec::new(),
            gitea_hosts: Vec::new(),
            history_scope: HistoryScope::All,
            show_remote_labels: true,
            show_tag_labels: true,
            show_branch_checks: true,
            show_stashes: true,
            diff_context: DiffContextSetting::default(),
            image_diff_mode: ImageDiffMode::default(),
            clone_folder: None,
            stash_keep_index: false,
            stash_include_untracked: true,
            stash_staged_only: false,
            cherry_pick_record_origin: false,
            conventional_commits: ConventionalCommits::default(),
            draft_with_claude: false,
            claude_model: ClaudeModel::default(),
            hidden_branches: BTreeMap::new(),
            solo_branch: BTreeMap::new(),
            workspaces: Vec::new(),
            profiles: Vec::new(),
            active_profile: None,
            tabs_without_profile: Vec::new(),
            check_for_updates: true,
            update_mode: crate::updates::UpdateMode::OnQuit,
            last_seen_version: Some(crate::updates::CURRENT_VERSION.into()),
            notify_when_finished: true,
            issue_links: Vec::new(),
            link_host_issues: true,
            last_update_check: 0,
            latest_version: None,
            dismissed_update: None,
            custom_actions: Vec::new(),
            snapshots_enabled: true,
            snapshot_interval_minutes: default_snapshot_minutes(),
            snapshot_keep_days: default_snapshot_days(),
            // Interface tests start with the tour finished; onboarding tests turn it back on.
            onboarding_done: cfg!(test),
        }
    }
}

impl Settings {
    /// The self-hosted hosts listed in Settings, for the links that name a host's pages.
    pub fn listed_hosts(&self) -> nicegit_core::hosting::ListedHosts<'_> {
        nicegit_core::hosting::ListedHosts { github: &self.github_enterprise_hosts, gitlab: &self.gitlab_hosts, gitea: &self.gitea_hosts }
    }
}

/// Reads the GitHub Enterprise box, which has one hostname per line. Returns the valid hostnames,
/// trimmed, lower-cased, and without repeats, and the lines that are not valid hostnames. A line
/// for github.com is left out silently, since github.com is always supported.
pub fn parse_enterprise_hosts(text: &str) -> (Vec<String>, Vec<String>) {
    parse_host_lines(text, &["github.com"])
}

/// Reads the GitLab box, which has one hostname per line, as [`parse_enterprise_hosts`] does. A
/// line for gitlab.com is left out silently, since gitlab.com is always supported.
pub fn parse_gitlab_hosts(text: &str) -> (Vec<String>, Vec<String>) {
    parse_host_lines(text, &["gitlab.com"])
}

/// Reads the Gitea and Forgejo box, which has one hostname per line, as [`parse_enterprise_hosts`]
/// does. Lines for codeberg.org and gitea.com are left out silently, since those are always supported.
pub fn parse_gitea_hosts(text: &str) -> (Vec<String>, Vec<String>) {
    parse_host_lines(text, &nicegit_core::hosting::ALWAYS_GITEA)
}

/// The hostnames in a box with one per line: the valid ones, lower-cased and without repeats, and
/// the lines that are not hostnames. Lines for the `always_supported` hosts are left out silently.
fn parse_host_lines(text: &str, always_supported: &[&str]) -> (Vec<String>, Vec<String>) {
    let mut valid: Vec<String> = Vec::new();
    let mut invalid = Vec::new();
    for line in text.lines().map(str::trim).filter(|line| !line.is_empty()) {
        if always_supported.iter().any(|host| line.eq_ignore_ascii_case(host)) {
            continue;
        }
        if nicegit_core::github::valid_enterprise_host(line) {
            let host = line.to_ascii_lowercase();
            if !valid.contains(&host) {
                valid.push(host);
            }
        } else {
            invalid.push(line.to_string());
        }
    }
    (valid, invalid)
}

impl Settings {
    /// Drafts belong to a checkout folder, as in the Mac app, so switching branches keeps the
    /// message being written.
    pub fn draft_key(checkout: &str) -> String {
        checkout.to_string()
    }

    /// The full ref names of the branches hidden in the checkout at `folder`. Keyed by the folder the
    /// repository was opened at, as a snapshot's root is not known before the first load.
    pub fn hidden_branches_of(&self, folder: &Path) -> Vec<String> {
        self.hidden_branches.get(&Self::draft_key(&folder.to_string_lossy())).map(|set| set.iter().cloned().collect()).unwrap_or_default()
    }

    /// Changes the hidden branches of the checkout at `folder`, dropping its entry once none are left.
    pub fn change_hidden_branches(&mut self, folder: &Path, change: impl FnOnce(&mut BTreeSet<String>)) {
        let key = Self::draft_key(&folder.to_string_lossy());
        let mut hidden = self.hidden_branches.remove(&key).unwrap_or_default();
        change(&mut hidden);
        if !hidden.is_empty() {
            self.hidden_branches.insert(key, hidden);
        }
    }

    /// The full ref name of the branch the commit graph of the checkout at `folder` shows alone, if any.
    pub fn solo_branch_of(&self, folder: &Path) -> Option<String> {
        self.solo_branch.get(&Self::draft_key(&folder.to_string_lossy())).cloned()
    }

    /// Sets or clears the branch shown alone in the commit graph of the checkout at `folder`.
    pub fn set_solo_branch(&mut self, folder: &Path, reference: Option<String>) {
        let key = Self::draft_key(&folder.to_string_lossy());
        match reference {
            Some(reference) => {
                self.solo_branch.insert(key, reference);
            }
            None => {
                self.solo_branch.remove(&key);
            }
        }
    }

    /// Remembers that `path` was just opened, moving it to the front of the recent list.
    pub fn remember(&mut self, path: PathBuf) {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |elapsed| elapsed.as_secs());
        self.recent_opened_at.insert(path.clone(), now);
        self.recent.retain(|recent| recent != &path);
        self.recent.insert(0, path);
        self.recent.truncate(RECENT_LIMIT);
        let recent = &self.recent;
        self.recent_opened_at.retain(|path, _| recent.contains(path));
    }

    /// Forgets a recently opened repository. The folder itself is never touched.
    pub fn forget_recent(&mut self, path: &Path) {
        self.recent.retain(|recent| recent != path);
        self.recent_opened_at.remove(path);
    }

    /// Forgets every recent repository whose folder is gone or is no longer a Git repository, and
    /// returns how many were forgotten. Runs when NiceGit starts and when the recent list is shown.
    pub fn forget_missing_recent(&mut self) -> usize {
        let before = self.recent.len();
        self.recent.retain(|path| path.join(".git").exists());
        let recent = &self.recent;
        self.recent_opened_at.retain(|path, _| recent.contains(path));
        before - self.recent.len()
    }
}

#[cfg(test)]
mod tests {
    use super::{parse_enterprise_hosts, parse_gitea_hosts, parse_gitlab_hosts, Draft, Settings, Workspace, STORAGE_KEY};
    use eframe::Storage;
    use std::path::{Path, PathBuf};

    /// Saved state held in memory, as the platform's storage holds it between launches.
    #[derive(Default)]
    struct MemoryStorage(std::collections::HashMap<String, String>);

    impl eframe::Storage for MemoryStorage {
        fn get_string(&self, key: &str) -> Option<String> {
            self.0.get(key).cloned()
        }

        fn set_string(&mut self, key: &str, value: String) {
            self.0.insert(key.to_string(), value);
        }

        fn remove_string(&mut self, key: &str) {
            self.0.remove(key);
        }

        fn flush(&mut self) {}
    }

    #[test]
    fn settings_saved_before_the_tour_read_as_finished() {
        // The tour field is the last one written, so an older save is the same text without it.
        let mut storage = MemoryStorage::default();
        eframe::set_value(&mut storage, STORAGE_KEY, &Settings::default());
        let saved = storage.get_string(STORAGE_KEY).expect("saved settings");
        assert!(saved.contains(",onboarding_done:true"), "the tour field is written: {saved}");
        let older = saved.replacen(",onboarding_done:true", "", 1);
        storage.set_string(STORAGE_KEY, older);
        let loaded: Settings = eframe::get_value(&storage, STORAGE_KEY).expect("older settings");
        assert!(loaded.onboarding_done);
    }

    #[test]
    fn settings_saved_before_the_colour_theme_read_as_classic() {
        use crate::theme::ColorTheme;
        let mut storage = MemoryStorage::default();
        let settings = Settings { color_theme: ColorTheme::Blossom, ..Settings::default() };
        eframe::set_value(&mut storage, STORAGE_KEY, &settings);
        let saved = storage.get_string(STORAGE_KEY).expect("saved settings");
        assert!(saved.contains(",color_theme:Blossom"), "the theme field is written: {saved}");
        let older = saved.replacen(",color_theme:Blossom", "", 1);
        storage.set_string(STORAGE_KEY, older);
        let loaded: Settings = eframe::get_value(&storage, STORAGE_KEY).expect("older settings");
        assert_eq!(loaded.color_theme, ColorTheme::Classic);
    }

    #[test]
    fn hidden_branches_round_trip_for_their_checkout_only() {
        let folder = Path::new("/work/repo");
        let mut settings = Settings::default();
        settings.change_hidden_branches(folder, |hidden| {
            hidden.insert("refs/heads/feature".into());
            hidden.insert("refs/remotes/origin/feature".into());
        });
        let mut storage = MemoryStorage::default();
        eframe::set_value(&mut storage, STORAGE_KEY, &settings);
        let loaded: Settings = eframe::get_value(&storage, STORAGE_KEY).expect("saved settings");
        assert_eq!(loaded.hidden_branches_of(folder), ["refs/heads/feature", "refs/remotes/origin/feature"]);
        assert!(loaded.hidden_branches_of(Path::new("/work/other")).is_empty());
    }

    #[test]
    fn showing_every_branch_again_drops_the_checkout_entry() {
        let folder = Path::new("/work/repo");
        let mut settings = Settings::default();
        settings.change_hidden_branches(folder, |hidden| {
            hidden.insert("refs/heads/feature".into());
        });
        assert_eq!(settings.hidden_branches.len(), 1);
        settings.change_hidden_branches(folder, |hidden| hidden.clear());
        assert!(settings.hidden_branches.is_empty());
    }

    #[test]
    fn settings_saved_before_hidden_branches_still_load() {
        let mut storage = MemoryStorage::default();
        eframe::set_value(&mut storage, STORAGE_KEY, &Settings::default());
        let saved = storage.get_string(STORAGE_KEY).expect("saved settings");
        // An empty map is written as `hidden_branches:{}`; an older file has no such field.
        let older = saved.replacen(",hidden_branches:{}", "", 1);
        assert_ne!(older, saved, "the field is in the saved settings");
        storage.set_string(STORAGE_KEY, older);
        let loaded: Settings = eframe::get_value(&storage, STORAGE_KEY).expect("older settings still load");
        assert!(loaded.hidden_branches.is_empty());
    }

    #[test]
    fn solo_branch_round_trips_for_its_checkout_only() {
        let folder = Path::new("/work/repo");
        let mut settings = Settings::default();
        settings.set_solo_branch(folder, Some("refs/remotes/origin/feature".into()));
        let mut storage = MemoryStorage::default();
        eframe::set_value(&mut storage, STORAGE_KEY, &settings);
        let loaded: Settings = eframe::get_value(&storage, STORAGE_KEY).expect("saved settings");
        assert_eq!(loaded.solo_branch_of(folder).as_deref(), Some("refs/remotes/origin/feature"));
        assert_eq!(loaded.solo_branch_of(Path::new("/work/other")), None);
    }

    #[test]
    fn clearing_the_solo_branch_drops_the_checkout_entry() {
        let folder = Path::new("/work/repo");
        let mut settings = Settings::default();
        settings.set_solo_branch(folder, Some("refs/heads/feature".into()));
        assert_eq!(settings.solo_branch.len(), 1);
        settings.set_solo_branch(folder, None);
        assert!(settings.solo_branch.is_empty());
        assert_eq!(settings.solo_branch_of(folder), None);
    }

    #[test]
    fn settings_saved_before_solo_branch_still_load() {
        let mut storage = MemoryStorage::default();
        eframe::set_value(&mut storage, STORAGE_KEY, &Settings::default());
        let saved = storage.get_string(STORAGE_KEY).expect("saved settings");
        // An empty map is written as `solo_branch:{}`; an older file has no such field.
        let older = saved.replacen(",solo_branch:{}", "", 1);
        assert_ne!(older, saved, "the field is in the saved settings");
        storage.set_string(STORAGE_KEY, older);
        let loaded: Settings = eframe::get_value(&storage, STORAGE_KEY).expect("older settings still load");
        assert!(loaded.solo_branch.is_empty());
    }

    #[test]
    fn graph_display_options_start_as_labels_on_and_stashes_off() {
        let defaults = Settings::default();
        assert!(defaults.show_remote_labels && defaults.show_tag_labels && defaults.show_stashes);
        let mut storage = MemoryStorage::default();
        let settings = Settings { show_tag_labels: false, show_stashes: true, ..Settings::default() };
        eframe::set_value(&mut storage, STORAGE_KEY, &settings);
        let loaded: Settings = eframe::get_value(&storage, STORAGE_KEY).expect("saved settings");
        assert!(loaded.show_remote_labels && !loaded.show_tag_labels && loaded.show_stashes);
    }

    #[test]
    fn settings_saved_before_graph_display_options_still_load() {
        let mut storage = MemoryStorage::default();
        eframe::set_value(&mut storage, STORAGE_KEY, &Settings::default());
        let saved = storage.get_string(STORAGE_KEY).expect("saved settings");
        // Remove the three fields as an older file has none of them.
        let mut older = saved.clone();
        for field in ["show_remote_labels:true", "show_tag_labels:true", "show_stashes_in_graph:true"] {
            let before = older.clone();
            older = older.replacen(&format!(",{field}"), "", 1);
            assert_ne!(older, before, "{field} is in the saved settings");
        }
        storage.set_string(STORAGE_KEY, older);
        let loaded: Settings = eframe::get_value(&storage, STORAGE_KEY).expect("older settings still load");
        assert!(loaded.show_remote_labels && loaded.show_tag_labels && loaded.show_stashes);
    }

    #[test]
    fn a_stash_setting_saved_under_the_old_key_is_ignored() {
        let mut storage = MemoryStorage::default();
        eframe::set_value(&mut storage, STORAGE_KEY, &Settings::default());
        let saved = storage.get_string(STORAGE_KEY).expect("saved settings");
        let older = saved.replacen("show_stashes_in_graph:true", "show_stashes:false", 1);
        assert_ne!(older, saved, "the field is in the saved settings");
        storage.set_string(STORAGE_KEY, older);
        let loaded: Settings = eframe::get_value(&storage, STORAGE_KEY).expect("settings with the old key still load");
        assert!(loaded.show_stashes, "the old key is ignored, so stashes are shown");
    }

    #[test]
    fn branch_checks_are_shown_by_default_and_the_choice_is_kept() {
        assert!(Settings::default().show_branch_checks);
        let mut storage = MemoryStorage::default();
        let settings = Settings { show_branch_checks: false, ..Settings::default() };
        eframe::set_value(&mut storage, STORAGE_KEY, &settings);
        let loaded: Settings = eframe::get_value(&storage, STORAGE_KEY).expect("saved settings");
        assert!(!loaded.show_branch_checks);
        // A file saved before the setting existed shows the checks.
        let saved = storage.get_string(STORAGE_KEY).expect("saved settings");
        let older = saved.replacen(",show_branch_checks:false", "", 1);
        assert_ne!(older, saved, "the field is in the saved settings");
        storage.set_string(STORAGE_KEY, older);
        let loaded: Settings = eframe::get_value(&storage, STORAGE_KEY).expect("older settings still load");
        assert!(loaded.show_branch_checks);
    }

    #[test]
    fn cherry_pick_origin_choice_round_trips_and_starts_off() {
        assert!(!Settings::default().cherry_pick_record_origin);
        let settings = Settings { cherry_pick_record_origin: true, ..Settings::default() };
        let mut storage = MemoryStorage::default();
        eframe::set_value(&mut storage, STORAGE_KEY, &settings);
        let loaded: Settings = eframe::get_value(&storage, STORAGE_KEY).expect("saved settings");
        assert!(loaded.cherry_pick_record_origin);
    }

    #[test]
    fn workspaces_round_trip_with_their_repositories_in_tab_order() {
        let settings = Settings {
            workspaces: vec![
                Workspace { name: "Client work".into(), repositories: vec!["/work/api".into(), "/work/web".into()] },
                Workspace { name: "Scratch".into(), repositories: vec!["/tmp/play".into()] },
            ],
            ..Settings::default()
        };
        let mut storage = MemoryStorage::default();
        eframe::set_value(&mut storage, STORAGE_KEY, &settings);
        let loaded: Settings = eframe::get_value(&storage, STORAGE_KEY).expect("saved settings");
        assert_eq!(loaded.workspaces, settings.workspaces);
        assert_eq!(loaded.workspaces[0].repositories, [PathBuf::from("/work/api"), PathBuf::from("/work/web")]);
    }

    #[test]
    fn settings_saved_before_workspaces_still_load() {
        let mut storage = MemoryStorage::default();
        eframe::set_value(&mut storage, STORAGE_KEY, &Settings::default());
        let saved = storage.get_string(STORAGE_KEY).expect("saved settings");
        // An empty list is written as `workspaces:[]`; an older file has no such field.
        let older = saved.replacen(",workspaces:[]", "", 1);
        assert_ne!(older, saved, "the field is in the saved settings");
        storage.set_string(STORAGE_KEY, older);
        let loaded: Settings = eframe::get_value(&storage, STORAGE_KEY).expect("older settings still load");
        assert!(loaded.workspaces.is_empty());
    }

    #[test]
    fn settings_saved_before_cherry_pick_origin_still_load() {
        let mut storage = MemoryStorage::default();
        eframe::set_value(&mut storage, STORAGE_KEY, &Settings::default());
        let saved = storage.get_string(STORAGE_KEY).expect("saved settings");
        // The field is written as `cherry_pick_record_origin:false`; an older file has no such field.
        let older = saved.replacen(",cherry_pick_record_origin:false", "", 1);
        assert_ne!(older, saved, "the field is in the saved settings");
        storage.set_string(STORAGE_KEY, older);
        let loaded: Settings = eframe::get_value(&storage, STORAGE_KEY).expect("older settings still load");
        assert!(!loaded.cherry_pick_record_origin);
    }

    #[test]
    fn enterprise_hosts_are_trimmed_lowercased_and_deduplicated_and_invalid_lines_kept_apart() {
        let (valid, invalid) =
            parse_enterprise_hosts("  Git.Example.com \n\ngit.example.com\nnot a host\nhost:8443\ngithub.com\nghe.corp.internal");
        assert_eq!(valid, vec!["git.example.com", "ghe.corp.internal"]);
        assert_eq!(invalid, vec!["not a host", "host:8443"]);
        assert_eq!(parse_enterprise_hosts(""), (Vec::new(), Vec::new()));
    }

    #[test]
    fn gitlab_hosts_are_read_like_enterprise_hosts_and_skip_gitlab_com() {
        let (valid, invalid) = parse_gitlab_hosts("GitLab.Example.com\ngitlab.com\nnot a host\ngitlab.example.com");
        assert_eq!(valid, vec!["gitlab.example.com"]);
        assert_eq!(invalid, vec!["not a host"]);
    }

    #[test]
    fn gitea_hosts_skip_the_public_hosts_and_refuse_ports() {
        let (valid, invalid) = parse_gitea_hosts("Forge.Example.com\ncodeberg.org\nGitea.com\nforge.example.com:3000\nforge.example.com");
        assert_eq!(valid, vec!["forge.example.com"]);
        assert_eq!(invalid, vec!["forge.example.com:3000"], "a port is not a hostname here");
    }

    #[test]
    fn update_check_settings_start_on_and_round_trip() {
        let defaults = Settings::default();
        assert!(defaults.check_for_updates, "checks are on until the person turns them off");
        assert_eq!(defaults.last_update_check, 0);
        assert_eq!(defaults.latest_version, None);
        assert_eq!(defaults.dismissed_update, None);

        let mut storage = MemoryStorage::default();
        let settings = Settings {
            check_for_updates: false,
            last_update_check: 1_780_000_000,
            latest_version: Some("2.1.0".into()),
            dismissed_update: Some("2.0.5".into()),
            ..Settings::default()
        };
        eframe::set_value(&mut storage, STORAGE_KEY, &settings);
        let loaded: Settings = eframe::get_value(&storage, STORAGE_KEY).expect("settings load");
        assert!(!loaded.check_for_updates);
        assert_eq!(loaded.last_update_check, 1_780_000_000);
        assert_eq!(loaded.latest_version.as_deref(), Some("2.1.0"));
        assert_eq!(loaded.dismissed_update.as_deref(), Some("2.0.5"));
    }

    #[test]
    fn fresh_installs_default_to_quit_but_older_preferences_preserve_notification_only() {
        use crate::updates::UpdateMode;
        let mut prefs = Settings::default();
        assert_eq!(prefs.update_mode, UpdateMode::OnQuit);
        let data = ron::to_string(&prefs).unwrap();
        let migrated: Settings = ron::from_str(&data.replace("update_mode:OnQuit,", "")).unwrap();
        assert_eq!(migrated.update_mode, UpdateMode::Notify);
        for mode in [UpdateMode::Notify, UpdateMode::Download, UpdateMode::OnQuit] {
            prefs.update_mode = mode;
            let saved: Settings = ron::from_str(&ron::to_string(&prefs).unwrap()).unwrap();
            assert_eq!(saved.update_mode, mode);
        }
    }

    #[test]
    fn snapshot_settings_start_on_and_round_trip() {
        let defaults = Settings::default();
        assert!(defaults.snapshots_enabled);
        assert_eq!((defaults.snapshot_interval_minutes, defaults.snapshot_keep_days), (5, 7));

        let mut storage = MemoryStorage::default();
        let settings = Settings { snapshots_enabled: false, snapshot_interval_minutes: 15, snapshot_keep_days: 30, ..Settings::default() };
        eframe::set_value(&mut storage, STORAGE_KEY, &settings);
        let loaded: Settings = eframe::get_value(&storage, STORAGE_KEY).expect("settings load");
        assert!(!loaded.snapshots_enabled);
        assert_eq!((loaded.snapshot_interval_minutes, loaded.snapshot_keep_days), (15, 30));

        // Settings saved before snapshots existed start with them on, every five minutes, for a week.
        let saved = storage.get_string(STORAGE_KEY).expect("saved settings");
        let older = saved.replacen(",snapshots_enabled:false", "", 1).replacen(",snapshot_interval_minutes:15", "", 1).replacen(
            ",snapshot_keep_days:30",
            "",
            1,
        );
        assert_ne!(older, saved, "the fields are in the saved settings");
        storage.set_string(STORAGE_KEY, older);
        let loaded: Settings = eframe::get_value(&storage, STORAGE_KEY).expect("older settings still load");
        assert!(loaded.snapshots_enabled);
        assert_eq!((loaded.snapshot_interval_minutes, loaded.snapshot_keep_days), (5, 7));
    }

    #[test]
    fn settings_saved_before_update_checks_still_load() {
        let mut storage = MemoryStorage::default();
        eframe::set_value(&mut storage, STORAGE_KEY, &Settings::default());
        let saved = storage.get_string(STORAGE_KEY).expect("saved settings");
        // Each field is written after a comma, so removing it leaves a file from before the feature.
        let older = saved
            .replacen(",check_for_updates:true", "", 1)
            .replacen(",last_update_check:0", "", 1)
            .replacen(",latest_version:None", "", 1)
            .replacen(",dismissed_update:None", "", 1);
        assert_ne!(older, saved, "the fields are in the saved settings");
        storage.set_string(STORAGE_KEY, older);
        let loaded: Settings = eframe::get_value(&storage, STORAGE_KEY).expect("older settings still load");
        assert!(loaded.check_for_updates, "an older file gets checks on");
        assert_eq!(loaded.last_update_check, 0);
        assert_eq!(loaded.latest_version, None);
        assert_eq!(loaded.dismissed_update, None);
    }

    #[test]
    fn drafts_round_trip_summary_and_description() {
        let draft = Draft::from_message("Fix the graph\n\nLines keep their lane.\nSecond line.\n");
        assert_eq!(draft.summary, "Fix the graph");
        assert_eq!(draft.description, "Lines keep their lane.\nSecond line.");
        assert_eq!(draft.message(), "Fix the graph\n\nLines keep their lane.\nSecond line.");
        assert_eq!(Draft::from_message("Only a summary").message(), "Only a summary");
    }

    const ANA: &str = "Co-authored-by: Ana <ana@example.com>";
    const DANA: &str = "Signed-off-by: Dana <dana@example.com>";

    fn described(description: &str) -> Draft {
        Draft { summary: "Fix the graph".into(), description: description.into() }
    }

    #[test]
    fn trailers_go_into_an_empty_description_alone() {
        let mut draft = Draft::default();
        draft.toggle_trailer(ANA);
        assert_eq!(draft.description, ANA);
        assert!(draft.has_trailer(ANA));
    }

    #[test]
    fn trailers_follow_prose_after_a_blank_line() {
        let mut draft = described("Keep the lanes still.\nThen check the tests.");
        draft.toggle_trailer(ANA);
        assert_eq!(draft.description, format!("Keep the lanes still.\nThen check the tests.\n\n{ANA}"));
    }

    #[test]
    fn trailers_add_a_second_line_to_the_trailer_paragraph() {
        let mut draft = described(&format!("Keep the lanes still.\n\n{DANA}"));
        draft.toggle_trailer(ANA);
        assert_eq!(draft.description, format!("Keep the lanes still.\n\n{DANA}\n{ANA}"));
    }

    #[test]
    fn trailers_removing_the_only_one_leaves_the_prose() {
        let mut draft = described(&format!("Keep the lanes still.\n\n{ANA}\n"));
        assert!(draft.has_trailer(ANA));
        draft.toggle_trailer(ANA);
        assert_eq!(draft.description, "Keep the lanes still.");
        assert!(!draft.has_trailer(ANA));
    }

    #[test]
    fn trailers_removing_one_of_two_keeps_the_other() {
        let mut draft = described(&format!("Keep the lanes still.\n\n{DANA}\n{ANA}"));
        draft.toggle_trailer(ANA);
        assert_eq!(draft.description, format!("Keep the lanes still.\n\n{DANA}"));
        assert!(draft.has_trailer(DANA));
        assert!(!draft.has_trailer(ANA));
    }

    #[test]
    fn trailers_match_the_key_regardless_of_case() {
        let draft = described("Keep the lanes still.\n\nco-authored-by: Ana <ana@example.com>");
        assert!(draft.has_trailer(ANA));
        // The value is compared exactly, so a changed address is a different trailer.
        assert!(!draft.has_trailer("Co-authored-by: Ana <ANA@example.com>"));
        let mut draft = draft;
        draft.toggle_trailer(ANA);
        assert_eq!(draft.description, "Keep the lanes still.");
    }

    #[test]
    fn trailers_after_prose_that_looks_like_one_still_get_a_blank_line() {
        let mut draft = described("Fixes: the graph\nLanes stay put.");
        draft.toggle_trailer(ANA);
        assert_eq!(draft.description, format!("Fixes: the graph\nLanes stay put.\n\n{ANA}"));
    }

    #[test]
    fn trailers_toggled_twice_restore_the_original() {
        let original = "Keep the lanes still.\n\nNotes: none";
        let mut draft = described(original);
        draft.toggle_trailer(ANA);
        draft.toggle_trailer(ANA);
        assert_eq!(draft.description, original);
    }

    #[test]
    fn forgetting_missing_recent_repositories_keeps_the_ones_that_exist() {
        let dir = tempfile::tempdir().expect("temp dir");
        let present = dir.path().join("present");
        std::fs::create_dir_all(present.join(".git")).expect("make a repository folder");
        let plain = dir.path().join("plain");
        std::fs::create_dir_all(&plain).expect("make a plain folder");
        let gone = dir.path().join("gone");
        let mut settings = Settings::default();
        for path in [&gone, &plain, &present] {
            settings.remember(path.clone());
        }
        assert_eq!(settings.forget_missing_recent(), 2, "the missing folder and the plain folder go");
        assert_eq!(settings.recent, vec![present.clone()]);
        assert_eq!(settings.recent_opened_at.keys().collect::<Vec<_>>(), vec![&present]);
        assert!(plain.is_dir(), "a forgotten folder is left on disk");
    }

    #[test]
    fn remember_keeps_the_thirty_newest_repositories() {
        let mut settings = Settings::default();
        for index in 0..35 {
            settings.remember(PathBuf::from(format!("/work/repo-{index}")));
        }
        assert_eq!(settings.recent.len(), 30);
        assert_eq!(settings.recent[0], PathBuf::from("/work/repo-34"));
        assert_eq!(settings.recent.last(), Some(&PathBuf::from("/work/repo-5")));
        // Times are kept only for the repositories still remembered.
        assert_eq!(settings.recent_opened_at.len(), 30);
        assert!(!settings.recent_opened_at.contains_key(Path::new("/work/repo-4")));
    }

    #[test]
    fn remember_records_when_a_repository_was_opened() {
        let before = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
        let mut settings = Settings::default();
        settings.remember(PathBuf::from("/work/api"));
        let after = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
        let opened = settings.recent_opened_at[Path::new("/work/api")];
        assert!(before <= opened && opened <= after);
        let mut storage = MemoryStorage::default();
        eframe::set_value(&mut storage, STORAGE_KEY, &settings);
        let loaded: Settings = eframe::get_value(&storage, STORAGE_KEY).expect("saved settings");
        assert_eq!(loaded.recent_opened_at, settings.recent_opened_at);
    }

    #[test]
    fn moving_a_repository_to_the_front_keeps_one_copy() {
        let mut settings = Settings::default();
        settings.remember(PathBuf::from("/work/api"));
        settings.remember(PathBuf::from("/work/web"));
        settings.remember(PathBuf::from("/work/api"));
        assert_eq!(settings.recent, [PathBuf::from("/work/api"), PathBuf::from("/work/web")]);
        assert_eq!(settings.recent_opened_at.len(), 2);
    }

    #[test]
    fn forgetting_a_repository_drops_it_and_its_time() {
        let mut settings = Settings::default();
        settings.remember(PathBuf::from("/work/api"));
        settings.remember(PathBuf::from("/work/web"));
        settings.forget_recent(Path::new("/work/api"));
        assert_eq!(settings.recent, [PathBuf::from("/work/web")]);
        assert!(!settings.recent_opened_at.contains_key(Path::new("/work/api")));
    }

    #[test]
    fn settings_saved_before_recent_times_and_collapsing_still_load() {
        let mut storage = MemoryStorage::default();
        let mut settings = Settings { recent_repositories_open: false, ..Settings::default() };
        settings.remember(PathBuf::from("/work/api"));
        eframe::set_value(&mut storage, STORAGE_KEY, &settings);
        let saved = storage.get_string(STORAGE_KEY).expect("saved settings");
        // Strip the fields as a file from before them has none; the list stays readable.
        let mut older = saved.replacen(",recent_repositories_open:false", "", 1);
        assert_ne!(older, saved, "the expansion choice is in the saved settings");
        let before = older.clone();
        let start = older.find(",recent_opened_at:").expect("the times are saved");
        let end = start + older[start..].find('}').expect("the map closes") + 1;
        older.replace_range(start..end, "");
        assert_ne!(older, before);
        storage.set_string(STORAGE_KEY, older);
        let loaded: Settings = eframe::get_value(&storage, STORAGE_KEY).expect("older settings still load");
        assert!(loaded.recent_repositories_open, "an older file expands the list");
        assert!(loaded.recent_opened_at.is_empty());
        assert_eq!(loaded.recent, [PathBuf::from("/work/api")]);
    }
}
