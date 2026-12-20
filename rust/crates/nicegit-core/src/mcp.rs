//! Local stdio server. Only the launching client chooses a root. Tools never
//! accept paths, command lines or revision expressions from the model.
use crate::{
    ai_message::json_string as quote,
    json::{parse_json, Json},
    GitClient,
};
use std::{
    io::{self, BufRead, Read, Write},
    path::Path,
};

const TOOLS: [(&str, &str); 4] = [
    ("status", "Current branch, commit, operation and changed filenames"),
    ("branches", "Local branches and commit IDs"),
    ("history", "Twenty recent commit subjects and IDs"),
    ("worktrees", "Worktree branch and commit IDs without local paths"),
];
fn data(dir: &Path, name: &str) -> std::result::Result<String, String> {
    let git = GitClient::new();
    if !git.risky_local_settings(dir).map_err(|e| e.to_string())?.is_empty() {
        return Err("This checkout has executable Git settings. MCP access is unavailable.".into());
    }
    let result = match name {
        "status" => git.run(&["status", "--short", "--branch", "--no-renames", "--ignore-submodules=all"], dir),
        "branches" => git.run(&["for-each-ref", "--count=500", "--format=%(refname:short) %(objectname)", "refs/heads"], dir),
        "history" => git.run(&["log", "-20", "--format=%h %s", "HEAD", "--"], dir),
        "worktrees" => git
            .run(&["worktree", "list", "--porcelain", "-z"], dir)
            .map(|s| s.split('\0').filter(|line| line.starts_with("branch ") || line.starts_with("HEAD ")).collect::<Vec<_>>().join("\n")),
        _ => return Err("Unknown tool".into()),
    };
    result
        .map(|mut s| {
            if s.len() > 32768 {
                s.truncate(s.floor_char_boundary(32768));
                s.push_str("\n…");
            }
            s
        })
        .map_err(|e| e.to_string())
}

fn response(line: &str, dir: &Path, ready: &mut bool) -> Option<String> {
    let Ok(msg) = parse_json(line) else {
        return Some(r#"{"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Invalid JSON"}}"#.into());
    };
    let method = msg.get("method")?.as_str()?;
    if method.starts_with("notifications/") {
        return None;
    }
    let id = match msg.get("id")? {
        Json::String(s) => quote(s),
        Json::Number(n) if n.is_finite() && n.fract() == 0. && n.abs() <= 9007199254740991. => n.to_string(),
        _ => return None,
    };
    let error =
        |code: i32, reason: &str| Some(format!(r#"{{"jsonrpc":"2.0","id":{id},"error":{{"code":{code},"message":{}}}}}"#, quote(reason)));
    if msg.get("jsonrpc").and_then(Json::as_str) != Some("2.0") {
        return error(-32600, "Invalid request");
    }
    let result = match method {
        "initialize" => {
            *ready = true;
            format!(
                r#"{{"protocolVersion":"2025-06-18","capabilities":{{"tools":{{}}}},"serverInfo":{{"name":"nicegit","version":"{}"}}}}"#,
                env!("CARGO_PKG_VERSION")
            )
        }
        "ping" => "{}".to_string(),
        _ if !*ready => return error(-32002, "Initialize first"),
        "tools/list" => {
            let tools=TOOLS.iter().map(|(name,description)|format!(r#"{{"name":"{name}","description":"{description}","inputSchema":{{"type":"object","properties":{{}},"additionalProperties":false}},"annotations":{{"readOnlyHint":true}}}}"#)).collect::<Vec<_>>().join(",");
            format!(r#"{{"tools":[{tools}]}}"#)
        }
        "tools/call" => {
            let Some(p) = msg.get("params") else { return error(-32602, "Missing params") };
            let Some(name) = p.get("name").and_then(Json::as_str).filter(|n| TOOLS.iter().any(|(v, _)| v == n)) else {
                return error(-32602, "Unknown tool");
            };
            if let Some(args) = p.get("arguments") {
                if !matches!(args,Json::Object(items) if items.is_empty()) {
                    return error(-32602, "Tools take no arguments");
                }
            }
            let value = data(dir, name);
            let failed = value.is_err();
            format!(r#"{{"content":[{{"type":"text","text":{}}}],"isError":{failed}}}"#, quote(&value.unwrap_or_else(|e| e)))
        }
        _ => return error(-32601, "Unknown method"),
    };
    Some(format!(r#"{{"jsonrpc":"2.0","id":{id},"result":{result}}}"#))
}

pub fn serve(dir: &Path) -> io::Result<()> {
    let root = GitClient::new().repository_root(dir).map_err(|e| io::Error::other(e.to_string()))?;
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    let mut ready = false;
    loop {
        let mut line = String::new();
        let size = input.by_ref().take(1024 * 1024).read_line(&mut line)?;
        if size == 0 {
            break;
        }
        if size >= 1024 * 1024 {
            return Err(io::Error::other("Oversized request"));
        }
        if let Some(reply) = response(&line, &root, &mut ready) {
            writeln!(output, "{reply}")?;
            output.flush()?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn refuses_commands_and_paths() {
        let mut ready = false;
        let run = |line: &str, ready: &mut bool| parse_json(&response(line, Path::new("."), ready).unwrap()).unwrap();
        let init = run(r#"{"jsonrpc":"2.0","id":1,"method":"initialize"}"#, &mut ready);
        assert!(init.get("result").is_some());
        for params in [r#"{"name":"push"}"#, r#"{"name":"status","arguments":{"path":"other"}}"#] {
            let msg = format!(r#"{{"jsonrpc":"2.0","id":"2","method":"tools/call","params":{params}}}"#);
            assert!(run(&msg, &mut ready).get("error").is_some());
        }
    }
}
