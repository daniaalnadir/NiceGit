//! Coding agents that NiceGit starts on a task in a new linked worktree.
//!
//! Each agent worktree carries a small record, `nicegit-agent.json`, in its Git admin directory.
//! Git ignores unknown files there, and `git worktree remove` deletes the directory with the
//! record, so the record never outlives its worktree.

use std::io::Read;
use std::path::{Path, PathBuf};

use crate::client::GitClient;
use crate::json::parse_json;
use crate::models::{GitError, Result, Worktree};

/// The file name of the task record inside a worktree's Git admin directory.
pub const RECORD_FILE: &str = "nicegit-agent.json";

/// The longest branch slug, in characters, that `branch_name_for_task` produces.
const SLUG_LIMIT: usize = 40;

/// The most words of a task that feed the branch name.
const SLUG_WORDS: usize = 6;

/// The longest summary, in characters, including the trailing ellipsis when cut.
const SUMMARY_LIMIT: usize = 80;

/// A coding agent that NiceGit can start.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum AgentKind {
    #[default]
    Claude,
    Codex,
    Cursor,
}

impl AgentKind {
    /// Every agent, in the order a picker lists them.
    pub const ALL: [AgentKind; 3] = [AgentKind::Claude, AgentKind::Codex, AgentKind::Cursor];

    /// The identifier stored in the task record.
    pub fn id(self) -> &'static str {
        match self {
            AgentKind::Claude => "claude",
            AgentKind::Codex => "codex",
            AgentKind::Cursor => "cursor",
        }
    }

    /// The agent with this record identifier, or None for an unknown identifier.
    pub fn from_id(id: &str) -> Option<Self> {
        AgentKind::ALL.into_iter().find(|agent| agent.id() == id)
    }

    /// The short name shown on worktree cards. It matches the names `Worktree::agent` returns.
    pub fn name(self) -> &'static str {
        match self {
            AgentKind::Claude => "Claude",
            AgentKind::Codex => "Codex",
            AgentKind::Cursor => "Cursor",
        }
    }

    /// The full product name, for menus and dialogs.
    pub fn title(self) -> &'static str {
        match self {
            AgentKind::Claude => "Claude Code",
            AgentKind::Codex => "Codex",
            AgentKind::Cursor => "Cursor",
        }
    }

    /// The command-line program that runs the agent.
    pub fn program(self) -> &'static str {
        match self {
            AgentKind::Claude => "claude",
            AgentKind::Codex => "codex",
            AgentKind::Cursor => "cursor-agent",
        }
    }

    /// The program and its arguments that start the agent interactively on `task`, with the task
    /// text as the single argument.
    pub fn command(self, task: &str) -> (String, Vec<String>) {
        (self.program().to_string(), vec![task.to_string()])
    }
}

/// A task given to an agent, and the commit its worktree started from.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AgentTask {
    pub agent: AgentKind,
    /// The full task text as typed; it may span several lines.
    pub task: String,
    /// The branch the worktree started from, or empty when it started from a detached commit.
    pub base_branch: String,
    /// The full object ID of the commit the worktree started from.
    pub base_commit: String,
    /// When the task started, in Unix seconds.
    pub started_at: i64,
}

impl AgentTask {
    /// The record as one JSON object, written beside the worktree.
    pub fn to_json(&self) -> String {
        let mut out = String::from("{\"version\":1,\"agent\":");
        push_json_string(&mut out, self.agent.id());
        out.push_str(",\"task\":");
        push_json_string(&mut out, &self.task);
        out.push_str(",\"base_branch\":");
        push_json_string(&mut out, &self.base_branch);
        out.push_str(",\"base_commit\":");
        push_json_string(&mut out, &self.base_commit);
        out.push_str(&format!(",\"started_at\":{}}}", self.started_at));
        out
    }

    /// Reads a record written by `to_json`. An unknown agent or a missing field gives None.
    pub fn from_json(text: &str) -> Option<Self> {
        let json = parse_json(text).ok()?;
        let agent = AgentKind::from_id(json.get("agent")?.as_str()?)?;
        let task = json.get("task")?.as_str()?.to_string();
        let base_branch = json.get("base_branch")?.as_str()?.to_string();
        let base_commit = json.get("base_commit")?.as_str()?.to_string();
        let started_at = json.get("started_at")?.as_number()?;
        Some(AgentTask { agent, task, base_branch, base_commit, started_at: started_at as i64 })
    }

    /// The first non-empty line of the task, trimmed, and cut to 80 characters with an ellipsis
    /// when it is longer.
    pub fn summary(&self) -> String {
        let line = self.task.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or("");
        if line.chars().count() > SUMMARY_LIMIT {
            let mut cut: String = line.chars().take(SUMMARY_LIMIT - 1).collect();
            cut.push('…');
            cut
        } else {
            line.to_string()
        }
    }
}

/// A branch name for a task: `agent/` and a slug of the task's first few words.
///
/// The slug keeps lowercase ASCII letters and digits, and every other run of characters becomes
/// one `-`. A task with no such characters, such as one written only in other scripts, gives
/// `agent/task`.
pub fn branch_name_for_task(task: &str) -> String {
    let first_line = task.lines().find(|line| !line.trim().is_empty()).unwrap_or("");
    let words: Vec<&str> = first_line.split_whitespace().take(SLUG_WORDS).collect();
    let mut slug = String::new();
    for character in words.join(" ").chars() {
        if character.is_ascii_alphanumeric() {
            slug.push(character.to_ascii_lowercase());
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let slug: String = slug.chars().take(SLUG_LIMIT).collect();
    let slug = slug.trim_matches('-');
    if slug.is_empty() {
        "agent/task".to_string()
    } else {
        format!("agent/{slug}")
    }
}

/// Reads the task record of the linked worktree at `worktree_path`. Only files are read, so no
/// Git process runs. The main worktree, whose `.git` is a folder, has no record, and a missing
/// folder gives None.
pub fn read_record(worktree_path: &Path) -> Option<AgentTask> {
    let dot_git = worktree_path.join(".git");
    if !dot_git.is_file() {
        return None;
    }
    let text = read_capped(&dot_git, DOT_GIT_LIMIT)?;
    let pointer = text.strip_prefix("gitdir: ")?;
    // Only the final line terminator goes; a path may legitimately end in whitespace.
    let pointer = pointer.strip_suffix('\n').map(|line| line.strip_suffix('\r').unwrap_or(line)).unwrap_or(pointer);
    let admin = if Path::new(pointer).is_absolute() { PathBuf::from(pointer) } else { worktree_path.join(pointer) };
    // Git keeps a linked worktree's admin folder in `<common>/worktrees/<name>`, beside `commondir`.
    // A record anywhere else was not written by a worktree that NiceGit created.
    let in_worktrees = admin.parent().and_then(Path::file_name).and_then(|name| name.to_str()) == Some("worktrees");
    if !in_worktrees || !admin.join("commondir").is_file() {
        return None;
    }
    let record = read_capped(&admin.join(RECORD_FILE), RECORD_LIMIT)?;
    AgentTask::from_json(&record)
}

/// The largest `.git` pointer file that is read. A real pointer is one line.
const DOT_GIT_LIMIT: u64 = 4 * 1024;

/// The largest task record that is read. A record holds one task, so this is generous.
const RECORD_LIMIT: u64 = 256 * 1024;

/// Reads a whole UTF-8 file, or None when it is larger than `limit` bytes.
fn read_capped(path: &Path, limit: u64) -> Option<String> {
    let mut text = String::new();
    std::fs::File::open(path).ok()?.take(limit + 1).read_to_string(&mut text).ok()?;
    (text.len() as u64 <= limit).then_some(text)
}

/// Whether `id` is a session ID that is safe to pass as a command-line argument: ASCII letters,
/// digits and hyphens, one to 64 characters, starting with a letter or digit.
pub fn valid_session_id(id: &str) -> bool {
    (1..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') && id.as_bytes()[0].is_ascii_alphanumeric()
}

/// Gives each linked worktree its task record. The first entry is the main worktree and is
/// skipped, as are prunable entries whose folders are gone.
pub(crate) fn attach_agent_records(worktrees: &mut [Worktree]) {
    for worktree in worktrees.iter_mut().skip(1).filter(|worktree| !worktree.is_prunable) {
        worktree.agent_task = read_record(Path::new(&worktree.path));
    }
}

/// How far an agent's branch has moved since it started.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AgentProgress {
    pub paths: Vec<String>,
    /// Commits on the agent's branch that the base does not have.
    pub commits: usize,
    /// Files changed between the merge base and the agent's branch.
    pub files: usize,
    /// Lines added across those files. Binary files add none.
    pub insertions: usize,
    /// Lines removed across those files. Binary files remove none.
    pub deletions: usize,
}

impl GitClient {
    /// Creates branch `branch` at `start` in a new linked worktree at `destination`, and records
    /// `task` in that worktree's Git admin directory. Returns the worktree's root as Git reports
    /// it.
    ///
    /// If the record cannot be written, the worktree is kept, since it is still a valid worktree,
    /// and the error is returned.
    pub fn create_agent_worktree(
        &self,
        task: &AgentTask,
        branch: &str,
        start: &str,
        destination: &Path,
        directory: &Path,
    ) -> Result<PathBuf> {
        self.create_worktree_with_new_branch(branch, start, destination, directory)?;
        let admin = crate::runner::strip_line_terminator(self.run(&["rev-parse", "--path-format=absolute", "--git-dir"], destination)?);
        let record = Path::new(&admin).join(RECORD_FILE);
        std::fs::write(&record, task.to_json())
            .map_err(|error| GitError::failed("worktree add", format!("The agent's task could not be saved: {error}")))?;
        let root = crate::runner::strip_line_terminator(self.run(&["rev-parse", "--show-toplevel"], destination)?);
        Ok(PathBuf::from(root))
    }

    /// What the agent's branch has added since it left `base`: the commits on `branch` that `base`
    /// lacks, and the file and line totals of the diff from the merge base to `branch`. Both
    /// revisions are resolved to object IDs first, and the merge base keeps progress steady when
    /// `base` moves on.
    pub fn agent_progress(&self, base: &str, branch: &str, directory: &Path) -> Result<AgentProgress> {
        let base_oid = self.resolve_commit(base, directory)?;
        let branch_oid = self.resolve_commit(branch, directory)?;
        let range = format!("{base_oid}..{branch_oid}");
        let commits = self.run_trimmed(&["rev-list", "--count", &range], directory)?;
        let commits = commits.parse().map_err(|_| GitError::failed("agent progress", "Git reported an unreadable commit count."))?;
        let merge_base = self.run_trimmed(&["merge-base", &base_oid, &branch_oid], directory)?;
        let numstat = self.run(&["diff", "--numstat", "-z", "--no-renames", "--no-ext-diff", &merge_base, &branch_oid], directory)?;
        let mut progress = parse_numstat_z(&numstat)?;
        progress.commits = commits;
        Ok(progress)
    }

    /// The file and line totals between two commits, with renames shown as a delete and an add
    /// so that every path is counted once under its own name.
    pub fn change_totals(&self, base: &str, head: &str, directory: &Path) -> Result<AgentProgress> {
        let base = self.resolve_commit(base, directory)?;
        let head = self.resolve_commit(head, directory)?;
        let numstat = self.run(&["diff", "--numstat", "-z", "--no-renames", "--no-ext-diff", "--no-textconv", &base, &head], directory)?;
        parse_numstat_z(&numstat)
    }
}

/// Totals a `git diff --numstat -z` listing, where each record is `added\tdeleted\tpath\0`.
/// Binary files show `-` for both counts: they add a file and no lines.
pub fn parse_numstat_z(output: &str) -> Result<AgentProgress> {
    let mut progress = AgentProgress::default();
    for record in output.split('\0').filter(|record| !record.is_empty()) {
        let mut fields = record.splitn(3, '\t');
        let (Some(added), Some(deleted), Some(path)) = (fields.next(), fields.next(), fields.next()) else {
            return Err(GitError::failed("agent progress", "Git printed a diff line that could not be read."));
        };
        progress.paths.push(path.to_owned());
        progress.files += 1;
        if let (Ok(added), Ok(deleted)) = (added.parse::<usize>(), deleted.parse::<usize>()) {
            progress.insertions += added;
            progress.deletions += deleted;
        }
    }
    Ok(progress)
}

/// Appends `text` to `out` as a JSON string literal.
fn push_json_string(out: &mut String, text: &str) {
    out.push('"');
    for character in text.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            control if (control as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", control as u32)),
            other => out.push(other),
        }
    }
    out.push('"');
}

/// Direct loopback only. No redirects, user curl configuration, proxies or temporary prompt files.
pub fn ask_local(model: &str, prompt: &str) -> std::result::Result<String, String> {
    if model.is_empty()
        || model.to_ascii_lowercase().contains("cloud")
        || !model.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.-:/".contains(&b))
    {
        return Err("Choose an installed local Ollama model.".into());
    }
    let mut body = String::from("{\"stream\":false,\"model\":");
    push_json_string(&mut body, model);
    body.push_str(",\"prompt\":");
    push_json_string(&mut body, prompt);
    body.push('}');
    local_request(&body, "http://127.0.0.1:11434/api/generate")
}

fn local_request(body: &str, endpoint: &str) -> std::result::Result<String, String> {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let mut child = Command::new("curl")
        .current_dir(std::env::temp_dir())
        .args([
            "-q",
            "--noproxy",
            "*",
            "--connect-timeout",
            "3",
            "--max-time",
            "120",
            "--max-filesize",
            "1048576",
            "-fsS",
            "-H",
            "Content-Type: application/json",
            "--data-binary",
            "@-",
            endpoint,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let input = child.stdin.take().unwrap().write_all(body.as_bytes());
    let response = child.wait_with_output().map_err(|e| e.to_string())?;
    input.map_err(|e| e.to_string())?;
    if !response.status.success() {
        return Err(String::from_utf8_lossy(&response.stderr).into_owned());
    }
    let answer = parse_json(&String::from_utf8_lossy(&response.stdout))?;
    answer.get("response").and_then(|s| s.as_str()).map(str::to_owned).ok_or_else(|| "No response from Ollama.".to_string())
}

impl GitClient {
    /// Read an immutable comparison for the editable handover preview. An empty base
    /// requests the latest reachable release tag, None requests recent commits only.
    pub fn review_context(&self, head: &str, base: Option<&str>, dir: &Path) -> Result<String> {
        let head = self.resolve_commit(head, dir)?;
        let mut result = String::new();
        let revision = if let Some(base) = base {
            let start = if base.is_empty() {
                let tag = self.run_trimmed(&["describe", "--tags", "--abbrev=0", &head], dir)?;
                self.resolve_commit(&format!("refs/tags/{tag}"), dir)?
            } else {
                self.resolve_commit(base, dir)?
            };
            result.push_str(&self.run(&["diff", "--no-ext-diff", "--no-textconv", "--stat=100,60,40", &start, &head], dir)?);
            if !base.is_empty() {
                let diff = self.run(&["diff", "--no-ext-diff", "--no-textconv", "--no-color", "-U2", &start, &head, "--"], dir)?;
                let (patch, shortened) = crate::ai_message::prepare_diff(&diff, 10500);
                result.push_str(&patch);
                if shortened {
                    result.push_str("\n…\n");
                }
            }
            format!("{start}..{head}")
        } else {
            head
        };
        result.push_str(&self.run(&["log", "-40", "--format=%h %s", "--no-decorate", &revision, "--"], dir)?);
        if result.len() > 14000 {
            result.truncate(result.floor_char_boundary(14000));
            result.push_str("\n…");
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_generation_uses_a_json_post_and_reads_the_answer() {
        use std::io::{Read, Write};
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}/api/generate", server.local_addr().unwrap());
        let reply = std::thread::spawn(move || {
            let (mut stream, _) = server.accept().unwrap();
            stream.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
            let mut request = Vec::new();
            let mut block = [0u8; 1024];
            while !request.ends_with(b"{}") {
                let n = stream.read(&mut block).unwrap();
                assert_ne!(n, 0);
                request.extend_from_slice(&block[..n]);
            }
            assert!(request.starts_with(b"POST /api/generate "));
            let answer = r#"{"response":"Review complete","done":true}"#;
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", answer.len(), answer).unwrap();
        });
        assert_eq!(local_request("{}", &endpoint).unwrap(), "Review complete");
        reply.join().unwrap();
        assert!(ask_local("example:cloud", "test").is_err());
    }

    fn sample(task: &str) -> AgentTask {
        AgentTask {
            agent: AgentKind::Codex,
            task: task.to_string(),
            base_branch: "main".to_string(),
            base_commit: "0123456789abcdef0123456789abcdef01234567".to_string(),
            started_at: 1_700_000_000,
        }
    }

    #[test]
    fn branch_names_come_from_the_first_words() {
        assert_eq!(branch_name_for_task("Fix the search box crash!"), "agent/fix-the-search-box-crash");
        assert_eq!(branch_name_for_task("  \n Add dark mode"), "agent/add-dark-mode");
        assert_eq!(branch_name_for_task("日本語"), "agent/task");
        assert_eq!(branch_name_for_task(""), "agent/task");
        assert_eq!(branch_name_for_task("one two three four five six seven eight"), "agent/one-two-three-four-five-six");
        assert_eq!(branch_name_for_task("Fix--the (search)... box"), "agent/fix-the-search-box");
    }

    #[test]
    fn long_branch_slugs_are_cut_to_forty_characters() {
        let name = branch_name_for_task("abcdefghij abcdefghij abcdefghij abcdefghij abcdefghij");
        let slug = name.strip_prefix("agent/").expect("prefix");
        assert!(slug.len() <= SLUG_LIMIT);
        assert!(!slug.ends_with('-'));
        assert_eq!(slug, "abcdefghij-abcdefghij-abcdefghij-abcdefg");
        let cut = branch_name_for_task("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa-bbbb cc");
        assert_eq!(cut, "agent/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa");
    }

    #[test]
    fn json_round_trip_keeps_special_text() {
        for task in ["Say \"hi\" \\ there\nline two\tTabbed\u{1}ctrl", "café ✓ 日本語\r\nend"] {
            let original = sample(task);
            let json = original.to_json();
            assert_eq!(AgentTask::from_json(&json), Some(original), "{json}");
        }
        let json = sample("x").to_json();
        assert!(json.starts_with("{\"version\":1,\"agent\":\"codex\",\"task\":\"x\""), "{json}");
    }

    #[test]
    fn from_json_rejects_unknown_agents_and_garbage() {
        let good = sample("x").to_json();
        assert!(AgentTask::from_json(&good.replace("\"codex\"", "\"gemini\"")).is_none());
        assert!(AgentTask::from_json("not json").is_none());
        assert!(AgentTask::from_json("{\"agent\":\"claude\"}").is_none());
        assert!(AgentTask::from_json("[]").is_none());
    }

    #[test]
    fn summary_is_the_first_line_cut_to_eighty_characters() {
        assert_eq!(sample("\n  \n  Add a feature  \nmore text").summary(), "Add a feature");
        assert_eq!(sample("").summary(), "");
        let long = "x".repeat(100);
        let summary = sample(&long).summary();
        assert_eq!(summary.chars().count(), SUMMARY_LIMIT);
        assert!(summary.ends_with('…'));
        let exact = "y".repeat(SUMMARY_LIMIT);
        assert_eq!(sample(&exact).summary(), exact);
    }

    #[test]
    fn agent_names_match_worktree_agent_names() {
        for agent in AgentKind::ALL {
            assert_eq!(AgentKind::from_id(agent.id()), Some(agent));
        }
        assert_eq!(AgentKind::from_id("gemini"), None);
        assert_eq!(AgentKind::Claude.name(), "Claude");
        assert_eq!(AgentKind::Codex.name(), "Codex");
        assert_eq!(AgentKind::Cursor.name(), "Cursor");
        assert_eq!(AgentKind::Cursor.command("fix it"), ("cursor-agent".to_string(), vec!["fix it".to_string()]));
    }

    #[test]
    fn numstat_totals_count_binary_files_as_files_only() {
        let output = "2\t1\ta.txt\0-\t-\tlogo.png\u{0}5\t0\tdir/b c.txt\0";
        let progress = parse_numstat_z(output).expect("parse");
        assert_eq!(
            progress,
            AgentProgress {
                paths: vec!["a.txt".into(), "logo.png".into(), "dir/b c.txt".into()],
                commits: 0,
                files: 3,
                insertions: 7,
                deletions: 1
            }
        );
        assert_eq!(parse_numstat_z("").expect("empty"), AgentProgress::default());
    }

    #[test]
    fn read_record_finds_nothing_for_missing_folders() {
        assert_eq!(read_record(Path::new("/definitely/not/a/worktree/folder")), None);
    }
}
