//! Read models for Mission Control. A trial never checks out the user's branch.
use crate::json::{parse_json, Json};
use crate::models::Result;
use crate::{GitClient, GitError, Snapshot};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, path::Path};

#[derive(Clone, Debug)]
pub struct Trial {
    pub steps: Vec<(String, Vec<String>)>,
    pub commit: String,
    pub changed: usize,
    pub suggested: Vec<String>,
}
impl Trial {
    pub fn clean(&self) -> bool {
        self.steps.iter().all(|(_, paths)| paths.is_empty())
    }
}

fn pair(g: &GitClient, dir: &Path, a: &str, b: &str) -> Result<(String, Vec<String>)> {
    let output = g.run_accepting(&["merge-tree", "--write-tree", "--name-only", "-z", a, b], dir, &[0, 1])?;
    let mut fields = output.split('\0');
    let tree = fields.next().unwrap_or_default();
    if ![40, 64].contains(&tree.len()) || !tree.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(GitError::failed("simulation", "Missing merge tree"));
    }
    let files = fields.take_while(|s| !s.is_empty()).map(String::from).collect();
    Ok((tree.to_string(), files))
}

/// Preserve both parents so the next preview has the correct common ancestor.
fn attempt(g: &GitClient, dir: &Path, base: &str, sources: &[(String, String)]) -> Result<Trial> {
    let mut head = base.to_string();
    let mut steps = Vec::new();
    for (name, id) in sources {
        let (tree, conflicts) = pair(g, dir, &head, id)?;
        let clean = conflicts.is_empty();
        steps.push((name.clone(), conflicts));
        if !clean {
            break;
        }
        if head == *id || g.run(&["merge-base", "--is-ancestor", id, &head], dir).is_ok() {
            continue;
        }
        if g.run(&["merge-base", "--is-ancestor", &head, id], dir).is_ok() {
            head = id.clone();
            continue;
        }
        head = g.run_trimmed(
            &[
                "-c",
                "user.name=NiceGit Preview",
                "-c",
                "user.email=preview@nicegit.invalid",
                "commit-tree",
                &tree,
                "-p",
                &head,
                "-p",
                id,
                "-m",
                "Temporary merge preview",
            ],
            dir,
        )?;
    }
    let changed = g.run(&["diff", "--name-only", "-z", "--no-ext-diff", base, &head, "--"], dir)?.split_terminator('\0').count();
    Ok(Trial { steps, commit: head, changed, suggested: vec![] })
}

pub fn simulate(dir: &Path, base: &str, sources: &[(String, String)]) -> Result<Trial> {
    let g = GitClient::new();
    let head = g.resolve_commit(base, dir)?;
    if sources.is_empty() {
        return Err(GitError::failed("simulation", "Select at least one branch."));
    }
    let mut resolved = Vec::new();
    for (name, tip) in sources {
        let current = g.resolve_commit(&format!("refs/heads/{name}"), dir)?;
        if &current != tip {
            return Err(GitError::failed("simulation", "Branch moved. Select it again."));
        }
        resolved.push((name.clone(), current));
    }
    let mut trial = attempt(&g, dir, &head, &resolved)?;
    if !trial.clean() && resolved.len() > 1 {
        let mut best = trial.steps.len() - 1;
        for _ in 1..resolved.len().min(6) {
            resolved.rotate_left(1);
            let alt = attempt(&g, dir, &head, &resolved)?;
            let count = alt.steps.len() - usize::from(!alt.clean());
            if count > best {
                best = count;
                trial.suggested = resolved.iter().map(|(n, _)| n.clone()).collect();
            }
            if alt.clean() {
                break;
            }
        }
    }
    Ok(trial)
}

/// Only a private, freshly allocated directory is used. The caller chooses whether
/// to run a test and supplies the command after displaying the combined revision.
pub fn test_trial<T>(dir: &Path, trial: &Trial, run: impl FnOnce(&Path) -> T) -> Result<T> {
    if !trial.clean() {
        return Err(GitError::failed("simulation", "Resolve the conflicts first."));
    }
    let g = GitClient::new();
    let id = g.resolve_commit(&trial.commit, dir)?;
    let parent = tempfile::tempdir().map_err(|e| GitError::failed("simulation", e.to_string()))?;
    let path = parent.path().join("trial");
    let name = path.to_str().ok_or_else(|| GitError::failed("simulation", "Invalid temporary path"))?;
    g.run(&["-c", "core.hooksPath=", "worktree", "add", "--detach", "--", name, &id], dir)?;
    let result = run(&path);
    g.run(&["worktree", "remove", "--force", "--", name], dir)?;
    Ok(result)
}

#[derive(Debug, Clone)]
pub struct Change {
    pub path: String,
    pub signature: String,
    pub symbols: Vec<String>,
    pub patch: String,
    pub staged: bool,
    pub unstaged: bool,
    pub conflict: bool,
}

pub fn symbols(patch: &str) -> Vec<String> {
    let mut removed = BTreeMap::new();
    let mut added = BTreeMap::new();
    for line in patch.lines() {
        let target = match line.as_bytes().first() {
            Some(b'-') => &mut removed,
            Some(b'+') => &mut added,
            _ => continue,
        };
        let mut words = line[1..].split_whitespace();
        while let Some(kind) = words.next() {
            if matches!(
                kind,
                "pub"
                    | "public"
                    | "private"
                    | "async"
                    | "static"
                    | "export"
                    | "internal"
                    | "open"
                    | "final"
                    | "override"
                    | "protected"
                    | "unsafe"
                    | "abstract"
            ) {
                continue;
            }
            if matches!(
                kind,
                "fn" | "def"
                    | "func"
                    | "function"
                    | "class"
                    | "struct"
                    | "enum"
                    | "interface"
                    | "trait"
                    | "type"
                    | "record"
                    | "mod"
                    | "protocol"
            ) {
                if let Some(name) = words.next() {
                    let name = name.split(|c: char| !c.is_alphanumeric() && c != '_').next().unwrap_or_default();
                    if !name.is_empty() {
                        let signature =
                            line[1..].split_once(name).map(|(_, tail)| tail.split_whitespace().collect::<String>()).unwrap_or_default();
                        target.insert(format!("{kind} {name}"), signature);
                    }
                }
            }
            break;
        }
    }
    let mut result = vec![];
    for (key, signature) in &removed {
        if added.remove(key).is_some() {
            result.push(format!("~ {key}"));
            continue;
        }
        let (kind, _) = key.split_once(' ').unwrap_or_default();
        let candidates = added
            .iter()
            .filter(|(k, v)| {
                !removed.contains_key(*k) && !signature.is_empty() && k.split_whitespace().next() == Some(kind) && *v == signature
            })
            .map(|(k, _)| k.clone())
            .collect::<Vec<_>>();
        if candidates.len() == 1 && removed.values().filter(|v| *v == signature).count() == 1 {
            result.push(format!("Possible rename · {key} → {}", candidates[0]));
            added.remove(&candidates[0]);
        } else {
            result.push(format!("− {key}"));
        }
    }
    result.extend(added.keys().map(|k| format!("+ {k}")));
    result
}

fn find_moves(files: &mut [Change]) {
    let mut removed: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    let mut added: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (i, file) in files.iter().enumerate() {
        for hint in &file.symbols {
            if let Some(symbol) = hint.strip_prefix("− ") {
                removed.entry(symbol.into()).or_default().push(i);
            }
            if let Some(symbol) = hint.strip_prefix("+ ") {
                added.entry(symbol.into()).or_default().push(i);
            }
        }
    }
    for (symbol, from) in removed {
        if let Some(to) = added.get(&symbol) {
            if from.len() == 1 && to.len() == 1 && from[0] != to[0] {
                let a = files[from[0]].path.clone();
                let b = files[to[0]].path.clone();
                let hint = format!("Possible move · {symbol} · {a} → {b}");
                files[to[0]].symbols.push(hint.clone());
                files[from[0]].symbols.push(hint);
            }
        }
    }
}

pub fn changes(dir: &Path) -> Result<Vec<Change>> {
    let g = GitClient::new();
    let mut files = vec![];
    for e in g.load_status(dir)? {
        let staged = e.is_staged();
        let unstaged = e.is_unstaged();
        let mut patch = String::new();
        for (include, side) in [(staged, true), (unstaged, false)] {
            if include {
                let diff = g.diff(&e, side, dir)?;
                patch.push_str(if side { "[index]\n" } else { "[worktree]\n" });
                patch.push_str(&diff);
            }
        }
        let mut hash = Sha256::new();
        hash.update(format!("{e:?}").as_bytes());
        hash.update(patch.as_bytes());
        // Binary patches can be identical even when the file changes.
        if unstaged {
            let p = dir.join(&e.path);
            if p.symlink_metadata().is_ok_and(|m| m.is_file()) {
                let mut file = std::fs::File::open(p).map_err(|e| GitError::failed("review", e.to_string()))?;
                let mut buf = [0; 65536];
                loop {
                    use std::io::Read;
                    let n = file.read(&mut buf).map_err(|e| GitError::failed("review", e.to_string()))?;
                    if n == 0 {
                        break;
                    }
                    hash.update(&buf[..n]);
                }
            }
        }
        if staged {
            hash.update(g.run(&["--literal-pathspecs", "ls-files", "--stage", "-z", "--", &e.path], dir)?.as_bytes());
        }
        let signature = hash.finalize().iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().concat();
        let symbols = symbols(&patch);
        if patch.len() > 64000 {
            patch.truncate(patch.floor_char_boundary(64000));
            patch.push_str("\n…");
        }
        files.push(Change { path: e.path, signature, symbols, patch, staged, unstaged, conflict: e.kind == crate::StatusKind::Conflicted });
    }
    find_moves(&mut files);
    Ok(files)
}

pub fn prepare_group(dir: &Path, s: &Snapshot, chosen: &[(String, String)]) -> Result<()> {
    let g = GitClient::new();
    let state = g.require_checkout(&s.current_branch, s.head_hash.as_deref(), "stage", dir)?;
    if state.operation.is_some() || chosen.is_empty() {
        return Err(GitError::failed("stage", "Finish the current operation and select files."));
    }
    let current = changes(dir)?;
    if current.iter().any(|f| f.staged || f.conflict)
        || !chosen.iter().all(|(p, id)| current.iter().any(|f| &f.path == p && &f.signature == id))
    {
        return Err(GitError::failed("stage", "The index or reviewed files changed. Refresh and review them again."));
    }
    g.stage_paths(&chosen.iter().map(|v| v.0.clone()).collect::<Vec<_>>(), dir)
}

#[derive(Default, Clone)]
pub struct Health {
    pub large: Vec<(u64, String)>,
    pub stale: Vec<String>,
    pub objects: String,
    pub growth: String,
    pub unused: Vec<String>,
}
pub fn health(dir: &Path) -> Result<Health> {
    let g = GitClient::new();
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
    let mut report = Health { objects: g.run(&["count-objects", "-vH"], dir)?, ..Default::default() };
    if g.head(dir).is_some() {
        for row in g.run(&["ls-tree", "-rlz", "HEAD"], dir)?.split_terminator('\0') {
            if let Some((meta, name)) = row.split_once('\t') {
                if let Some(size) = meta.split_whitespace().last().and_then(|s| s.parse::<u64>().ok()).filter(|n| *n >= 5 * 1024 * 1024) {
                    report.large.push((size, name.to_string()));
                }
            }
        }
        report.large.sort_by_key(|entry| std::cmp::Reverse(entry.0));
        let (added, removed) = g
            .run(
                &["log", "--since=30.days.ago", "--no-merges", "--format=", "--shortstat", "--no-ext-diff", "--no-textconv", "-n", "500"],
                dir,
            )?
            .lines()
            .fold((0u64, 0u64), |(mut add, mut del), line| {
                for col in line.split(',') {
                    let n = col.split_whitespace().next().and_then(|x| x.parse().ok()).unwrap_or(0u64);
                    if col.contains("insertion") {
                        add += n
                    }
                    if col.contains("deletion") {
                        del += n
                    }
                }
                (add, del)
            });
        report.growth = format!("+{added}   −{removed}");
    }
    for row in g.run(&["for-each-ref", "--format=%(committerdate:unix) %(refname:short)", "refs/heads"], dir)?.lines() {
        if let Some((time, name)) = row.split_once(' ') {
            if time.parse::<u64>().is_ok_and(|t| now.saturating_sub(t) > 90 * 86400) {
                report.stale.push(name.into());
            }
        }
    }
    for w in g.worktree_summaries(dir)? {
        if w.error.is_some() || (w.changed_paths == 0 && w.committed_at.is_some_and(|t| now.saturating_sub(t as u64) > 90 * 86400)) {
            report.unused.push(w.path);
        }
    }
    Ok(report)
}
#[derive(Default, Clone, Debug)]
pub struct Transcript {
    pub body: String,
    pub input: Option<u64>,
    pub output: Option<u64>,
    pub cost: Option<f64>,
    /// The session or thread ID that a later `--resume` continues.
    pub session: Option<String>,
    /// Tool names the agent was not allowed to use, without repeats.
    pub denied: Vec<String>,
    /// The failure the agent reported, when it reported one.
    pub error: Option<String>,
    /// Input tokens served from the prompt cache.
    pub cached: Option<u64>,
}

fn count(json: &Json, key: &str) -> Option<u64> {
    json.get(key).and_then(Json::as_number).map(|n| n as u64)
}

/// The session or thread ID that a stream line reports, when it is a valid ID.
pub fn session_of_line(line: &str) -> Option<String> {
    let json = parse_json(line).ok()?;
    let id = json.get("session_id").or_else(|| json.get("thread_id"))?.as_str()?;
    crate::agents::valid_session_id(id).then(|| id.to_string())
}

/// Reads a whole agent output: one JSON object per line (Claude stream-json, Codex and Cursor),
/// or a single JSON object, or plain text. With JSON, only the reported message becomes the body,
/// so raw events never appear as the answer.
pub fn parse_transcript(raw: &str) -> Transcript {
    let mut t = Transcript::default();
    let mut any_json = false;
    // Claude repeats usage only on result lines; the last one is the whole run.
    let mut last_usage: Option<(u64, u64, u64, u64)> = None;
    // Codex reports usage per turn, so turns are summed: (input, cached, output).
    let mut codex: Option<(u64, u64, u64)> = None;
    for line in raw.lines() {
        let Ok(json) = parse_json(line) else { continue };
        if !matches!(json, Json::Object(_)) {
            continue;
        }
        any_json = true;
        if t.session.is_none() {
            t.session = session_of_line(line);
        }
        let kind = json.get("type").and_then(Json::as_str).unwrap_or("");
        if let Some(cost) = json.get("total_cost_usd").and_then(Json::as_number) {
            t.cost = Some(cost);
        }
        if let Some(Json::Array(items)) = json.get("permission_denials") {
            for name in items.iter().filter_map(|item| item.get("tool_name").and_then(Json::as_str)) {
                if !t.denied.iter().any(|known| known == name) {
                    t.denied.push(name.to_string());
                }
            }
        }
        if kind == "turn.completed" {
            let (input, cached, output) = codex.unwrap_or((0, 0, 0));
            let usage = json.get("usage");
            let read = |key: &str| usage.and_then(|u| count(u, key)).unwrap_or(0);
            codex = Some((
                input.saturating_add(read("input_tokens")),
                cached.saturating_add(read("cached_input_tokens")),
                output.saturating_add(read("output_tokens")),
            ));
        } else if let Some(u) = json.get("usage") {
            last_usage = Some((
                count(u, "input_tokens").unwrap_or(0),
                count(u, "cache_creation_input_tokens").unwrap_or(0),
                count(u, "cache_read_input_tokens").unwrap_or(0),
                count(u, "output_tokens").unwrap_or(0),
            ));
        }
        let failed = json.get("is_error").and_then(Json::as_bool) == Some(true) || kind == "turn.failed" || kind == "error";
        if failed {
            let text = json
                .get("result")
                .and_then(Json::as_str)
                .or_else(|| json.get("error").and_then(|e| e.get("message")).and_then(Json::as_str))
                .or_else(|| json.get("message").and_then(Json::as_str));
            t.error = Some(text.map_or_else(|| "The agent reported an error.".to_string(), str::to_owned));
        }
        let item = json.get("item").filter(|i| i.get("type").and_then(Json::as_str) == Some("agent_message"));
        if let Some(message) = json.get("result").and_then(Json::as_str).or_else(|| item.and_then(|i| i.get("text")).and_then(Json::as_str))
        {
            t.body.push_str(message);
            t.body.push('\n');
        }
    }
    if let Some((input, cached, output)) = codex {
        t.input = Some(input);
        t.cached = Some(cached);
        t.output = Some(output);
    } else if let Some((input, creation, read, output)) = last_usage {
        t.input = Some(input.saturating_add(creation).saturating_add(read));
        t.cached = Some(read);
        t.output = Some(output);
    }
    t.body = t.body.trim_end().to_string();
    if !any_json {
        t.body = raw.chars().take(12000).collect();
    }
    t
}

/// A readable line for one event of a JSON agent stream, or None for events that show nothing.
pub fn progress_line(json_line: &str) -> Option<String> {
    let json = parse_json(json_line).ok()?;
    if !matches!(json, Json::Object(_)) {
        return None;
    }
    match json.get("type").and_then(Json::as_str)? {
        "assistant" => {
            let Json::Array(items) = json.get("message")?.get("content")? else { return None };
            items.iter().find_map(claude_item)
        }
        kind @ ("item.started" | "item.completed") => {
            let item = json.get("item")?;
            match item.get("type")?.as_str()? {
                "command_execution" if kind == "item.started" => Some(clean(&format!("Run: {}", item.get("command")?.as_str()?), 160)),
                "file_change" if kind == "item.completed" => {
                    let mut paths: Vec<&str> = match item.get("changes") {
                        Some(Json::Array(changes)) => changes.iter().filter_map(|c| c.get("path").and_then(Json::as_str)).collect(),
                        _ => Vec::new(),
                    };
                    if let Some(path) = item.get("path").and_then(Json::as_str) {
                        paths.push(path);
                    }
                    if paths.is_empty() {
                        None
                    } else {
                        Some(clean(&format!("Edit {}", paths.join(", ")), 160))
                    }
                }
                "agent_message" if kind == "item.completed" => first_line(item.get("text")?.as_str()?),
                _ => None,
            }
        }
        _ => None,
    }
}

fn claude_item(item: &Json) -> Option<String> {
    match item.get("type")?.as_str()? {
        "text" => first_line(item.get("text")?.as_str()?),
        "tool_use" => {
            let name = item.get("name")?.as_str()?;
            let input = item.get("input");
            let field = |key: &str| input.and_then(|i| i.get(key)).and_then(Json::as_str);
            let text = if name == "Bash" {
                match field("command") {
                    Some(command) => format!("Bash: {command}"),
                    None => name.to_string(),
                }
            } else if let Some(path) = field("file_path").or_else(|| field("path")) {
                format!("{name} {path}")
            } else if let Some(pattern) = field("pattern") {
                format!("{name} {pattern}")
            } else {
                name.to_string()
            };
            Some(clean(&text, 160))
        }
        _ => None,
    }
}

fn first_line(text: &str) -> Option<String> {
    let line = text.lines().map(str::trim).find(|line| !line.is_empty())?;
    Some(clean(line, 160))
}

/// Removes control characters, which could move the cursor or hide text, and cuts the result to
/// `limit` characters with an ellipsis.
fn clean(text: &str, limit: usize) -> String {
    let flat: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let flat = flat.trim();
    if flat.chars().count() > limit {
        let mut cut: String = flat.chars().take(limit - 1).collect();
        cut.push('…');
        cut
    } else {
        flat.to_string()
    }
}

#[cfg(test)]
mod transcript_tests {
    use super::*;

    const CLAUDE: &str = r#"{"type":"system","subtype":"init","session_id":"abc-123"}
{"type":"assistant","message":{"content":[{"type":"text","text":"Looking first\nmore"}],"usage":{"input_tokens":900,"output_tokens":900}}}
{"type":"result","subtype":"success","is_error":false,"result":"Done here","session_id":"abc-123","total_cost_usd":0.25,"permission_denials":[{"tool_name":"Bash"},{"tool_name":"Bash"},{"tool_name":"WebFetch"}],"usage":{"input_tokens":3,"cache_creation_input_tokens":100,"cache_read_input_tokens":5000,"output_tokens":20}}"#;

    #[test]
    fn claude_stream_uses_the_last_result_usage_and_only_its_message() {
        let t = parse_transcript(CLAUDE);
        assert_eq!(t.body, "Done here");
        assert_eq!(t.session.as_deref(), Some("abc-123"));
        assert_eq!(t.input, Some(5103));
        assert_eq!(t.cached, Some(5000));
        assert_eq!(t.output, Some(20));
        assert_eq!(t.cost, Some(0.25));
        assert_eq!(t.denied, vec!["Bash".to_string(), "WebFetch".to_string()]);
        assert_eq!(t.error, None);
    }

    #[test]
    fn claude_error_result_is_reported_as_the_error() {
        let raw = r#"{"type":"result","is_error":true,"result":"Not logged in","session_id":"s1"}"#;
        let t = parse_transcript(raw);
        assert_eq!(t.error.as_deref(), Some("Not logged in"));
        assert_eq!(t.body, "Not logged in");
    }

    #[test]
    fn codex_turns_are_summed_and_the_message_is_kept() {
        let raw = r#"{"type":"thread.started","thread_id":"th-9"}
{"type":"item.completed","item":{"type":"agent_message","text":"First"}}
{"type":"item.completed","item":{"type":"command_execution","command":"ls"}}
{"type":"turn.completed","usage":{"input_tokens":10,"cached_input_tokens":4,"output_tokens":2}}
{"type":"turn.completed","usage":{"input_tokens":6,"cached_input_tokens":1,"output_tokens":3}}"#;
        let t = parse_transcript(raw);
        assert_eq!(t.session.as_deref(), Some("th-9"));
        assert_eq!(t.body, "First");
        assert_eq!((t.input, t.cached, t.output), (Some(16), Some(5), Some(5)));
        assert_eq!(t.error, None);
    }

    #[test]
    fn codex_failure_is_reported() {
        let raw = r#"{"type":"thread.started","thread_id":"th-1"}
{"type":"turn.failed","error":{"message":"rate limited"}}"#;
        let t = parse_transcript(raw);
        assert_eq!(t.error.as_deref(), Some("rate limited"));
        assert_eq!(t.body, "");
    }

    #[test]
    fn single_object_format_still_reads() {
        let t = parse_transcript(r#"{"result":"Changed notes","usage":{"input_tokens":8,"output_tokens":4}}"#);
        assert_eq!(t.body, "Changed notes");
        assert_eq!((t.input, t.output), (Some(8), Some(4)));
    }

    #[test]
    fn plain_text_becomes_the_body_and_json_without_a_message_leaves_it_empty() {
        assert_eq!(parse_transcript("hello\nworld").body, "hello\nworld");
        let t = parse_transcript(r#"{"type":"system","subtype":"init","session_id":"s"}"#);
        assert_eq!(t.body, "");
    }

    #[test]
    fn invalid_session_ids_are_ignored() {
        assert_eq!(session_of_line(r#"{"session_id":"-bad"}"#), None);
        assert_eq!(session_of_line(r#"{"session_id":"a b"}"#), None);
        assert_eq!(session_of_line(&format!(r#"{{"session_id":"{}"}}"#, "a".repeat(65))), None);
        assert_eq!(session_of_line(r#"{"session_id":"ok-1"}"#).as_deref(), Some("ok-1"));
    }

    #[test]
    fn progress_lines_describe_claude_events() {
        let edit = r#"{"type":"assistant","message":{"content":[{"type":"tool_use","name":"Edit","input":{"file_path":"src/a.rs"}}]}}"#;
        assert_eq!(progress_line(edit).as_deref(), Some("Edit src/a.rs"));
        let read = r#"{"type":"assistant","message":{"content":[{"type":"tool_use","name":"Read","input":{"file_path":"x.md"}}]}}"#;
        assert_eq!(progress_line(read).as_deref(), Some("Read x.md"));
        let bash = r#"{"type":"assistant","message":{"content":[{"type":"tool_use","name":"Bash","input":{"command":"cargo test"}}]}}"#;
        assert_eq!(progress_line(bash).as_deref(), Some("Bash: cargo test"));
        let text = r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Plan\u0007 now\nsecond"}]}}"#;
        assert_eq!(progress_line(text).as_deref(), Some("Plan  now"));
        let long = format!(r#"{{"type":"assistant","message":{{"content":[{{"type":"text","text":"{}"}}]}}}}"#, "x".repeat(300));
        let line = progress_line(&long).unwrap();
        assert_eq!(line.chars().count(), 160);
        assert!(line.ends_with('…'));
        assert_eq!(progress_line(r#"{"type":"system","subtype":"init"}"#), None);
        assert_eq!(progress_line("not json"), None);
    }

    #[test]
    fn progress_lines_describe_codex_events() {
        let run = r#"{"type":"item.started","item":{"type":"command_execution","command":"cargo fmt"}}"#;
        assert_eq!(progress_line(run).as_deref(), Some("Run: cargo fmt"));
        let edit = r#"{"type":"item.completed","item":{"type":"file_change","changes":[{"path":"a.rs"},{"path":"b.rs"}]}}"#;
        assert_eq!(progress_line(edit).as_deref(), Some("Edit a.rs, b.rs"));
        let message = r#"{"type":"item.completed","item":{"type":"agent_message","text":"Done\nthanks"}}"#;
        assert_eq!(progress_line(message).as_deref(), Some("Done"));
        assert_eq!(progress_line(r#"{"type":"item.completed","item":{"type":"reasoning","text":"hm"}}"#), None);
    }
}
