//! Read models for Mission Control. A trial never checks out the user's branch.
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
}
pub fn parse_transcript(raw: &str) -> Transcript {
    use crate::json::{parse_json, Json};
    let mut t = Transcript::default();
    for line in raw.lines() {
        let Ok(json) = parse_json(line) else { continue };
        if let Some(u) = json.get("usage") {
            for (name, target) in [("input_tokens", &mut t.input), ("output_tokens", &mut t.output)] {
                if let Some(n) = u.get(name).and_then(Json::as_number) {
                    *target = Some(target.unwrap_or(0u64).saturating_add(n as u64));
                }
            }
        }
        if let Some(cost) = json.get("total_cost_usd").and_then(Json::as_number) {
            t.cost = Some(cost);
        }
        let item = json.get("item").filter(|v| v.get("type").and_then(Json::as_str) == Some("agent_message"));
        if let Some(message) = json.get("result").or_else(|| item.and_then(|i| i.get("text"))).and_then(Json::as_str) {
            t.body.push_str(message);
            t.body.push('\n');
        }
    }
    if t.body.is_empty() {
        t.body = raw.chars().take(12000).collect();
    }
    t
}
