//! Finds the settings in a repository's own Git configuration that make Git run programs.
//!
//! A repository that arrives as a download, a zip, or a shared folder can carry its own
//! `.git/config`. NiceGit runs Git in it automatically (a status read as soon as it opens), so a
//! setting such as `core.fsmonitor = <command>` would run a program without the person asking for
//! anything. Git's `safe.directory` check does not help, because such folders belong to the user.
//!
//! This module reads the repository's local configuration, once, with `git config --list`, which
//! never runs the programs it names. The app asks the person before it opens such a repository.

use std::path::Path;

use crate::client::GitClient;
use crate::models::Result;

/// A setting in the repository's own configuration that can make Git run a program.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RiskySetting {
    /// The key as Git lowercases it, such as `core.fsmonitor` or `filter.lfs.smudge`.
    pub key: String,
    /// The value as written in the file.
    pub value: String,
    /// Where the setting is written, as `git config --show-origin` names it (for example
    /// `file:.git/config`, or the included file's path).
    pub origin: String,
}

/// The standard Git LFS filter commands that `git lfs install --local` writes. They run only the
/// LFS program that is already installed, so they are not reported.
const LFS_FILTER_COMMANDS: &[&str] = &[
    "git-lfs clean -- %f",
    "git-lfs smudge -- %f",
    "git-lfs smudge --skip -- %f",
    "git-lfs filter-process",
    "git-lfs filter-process --skip",
];

/// Parses `git config --show-origin --show-scope --includes --list -z`. Each record is
/// `scope NUL origin NUL key NEWLINE value NUL`; a key without a value has no newline. Only
/// entries from the repository (scope `local` or `worktree`) are kept, since the user's own
/// global and system configuration is theirs to decide.
pub(crate) fn parse_repository_entries(output: &str) -> Vec<RiskySetting> {
    let fields: Vec<&str> = output.split('\0').collect();
    let mut settings = Vec::new();
    for record in fields.chunks(3) {
        let [scope, origin, entry] = record else { break };
        if !matches!(*scope, "local" | "worktree") || entry.is_empty() {
            continue;
        }
        let (key, value) = entry.split_once('\n').unwrap_or((entry, ""));
        if is_risky(key, value) {
            settings.push(RiskySetting { key: key.to_ascii_lowercase(), value: value.to_string(), origin: origin.to_string() });
        }
    }
    settings
}

/// Splits a lowercased key into its section, subsection, and name. `remote.origin.url` gives
/// `("remote", Some("origin"), "url")`; `core.fsmonitor` gives `("core", None, "fsmonitor")`.
fn split_key(key: &str) -> Option<(&str, Option<&str>, &str)> {
    let (head, name) = key.rsplit_once('.')?;
    match head.split_once('.') {
        Some((section, subsection)) => Some((section, Some(subsection), name)),
        None => Some((head, None, name)),
    }
}

fn is_boolean(value: &str) -> bool {
    matches!(value.trim().to_ascii_lowercase().as_str(), "true" | "false" | "yes" | "no" | "on" | "off" | "1" | "0")
}

/// Whether a setting can make Git run a program. The key is compared without case, as Git does.
pub(crate) fn is_risky(key: &str, value: &str) -> bool {
    let key = key.to_ascii_lowercase();
    let Some((section, subsection, name)) = split_key(&key) else { return false };
    match (section, subsection, name) {
        // The built-in monitor is named by `true`; a value that is not a boolean is a program.
        ("core", None, "fsmonitor") => !is_boolean(value),
        ("core", None, "sshcommand" | "askpass" | "hookspath" | "editor" | "pager") => true,
        ("sequence", None, "editor") => true,
        ("credential", _, "helper") => true,
        ("diff", None, "external") => true,
        ("gpg", None, "program") => true,
        ("gpg", Some(_), "program") => true,
        ("remote", Some(_), "uploadpack" | "receivepack") => true,
        ("diff", Some(_), "textconv" | "command") => true,
        ("merge", Some(_), "driver") => true,
        ("filter", Some("lfs"), "clean" | "smudge" | "process") => !is_standard_lfs_filter(value),
        ("filter", Some(_), "clean" | "smudge" | "process") => true,
        ("pager", _, _) => true,
        ("protocol", Some(_), "allow") => value.trim().eq_ignore_ascii_case("always"),
        _ => false,
    }
}

fn is_standard_lfs_filter(value: &str) -> bool {
    LFS_FILTER_COMMANDS.contains(&value.trim())
}

/// A stable text form of the risky settings, sorted, one `key=value` line each. A repository is
/// trusted for exactly this text: if any setting changes, the person is asked again.
pub fn fingerprint(settings: &[RiskySetting]) -> String {
    let mut lines: Vec<String> = settings.iter().map(|setting| format!("{}={}", setting.key, setting.value)).collect();
    lines.sort();
    lines.join("\n")
}

impl GitClient {
    /// The settings in the repository's own configuration that can make Git run a program. One
    /// Git process reads the configuration; nothing in it runs.
    pub fn risky_local_settings(&self, directory: &Path) -> Result<Vec<RiskySetting>> {
        let output = self.run(&["config", "--show-origin", "--show-scope", "--includes", "--list", "-z"], directory)?;
        Ok(parse_repository_entries(&output))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn risky(key: &str, value: &str) -> bool {
        is_risky(key, value)
    }

    #[test]
    fn the_builtin_fsmonitor_is_safe_and_a_program_is_not() {
        for value in ["true", "false", "TRUE", "Yes", "off", "1", "0"] {
            assert!(!risky("core.fsmonitor", value), "{value} is a boolean");
        }
        assert!(risky("core.fsmonitor", "touch /tmp/marker"));
        assert!(risky("core.fsmonitor", ""));
        assert!(risky("CORE.FSMONITOR", "watchman"));
    }

    #[test]
    fn program_settings_are_risky_whatever_their_case() {
        assert!(risky("core.sshCommand", "ssh -o x"));
        assert!(risky("core.askPass", "prog"));
        assert!(risky("core.hooksPath", "hooks"));
        assert!(risky("core.editor", "vim"));
        assert!(risky("core.pager", "less"));
        assert!(risky("sequence.editor", "sed"));
        assert!(risky("credential.helper", "store"));
        assert!(risky("credential.https://example.com.helper", "store"));
        assert!(risky("diff.external", "difft"));
        assert!(risky("gpg.program", "gpg2"));
        assert!(risky("gpg.ssh.program", "ssh-keygen"));
        assert!(risky("remote.origin.uploadpack", "x"));
        assert!(risky("remote.origin.receivepack", "x"));
        assert!(risky("diff.image.textconv", "exiftool"));
        assert!(risky("diff.thing.command", "x"));
        assert!(risky("merge.custom.driver", "x"));
        assert!(risky("filter.custom.clean", "x"));
        assert!(risky("filter.custom.smudge", "x"));
        assert!(risky("filter.custom.process", "x"));
        assert!(risky("pager.log", "less"));
        assert!(risky("protocol.ext.allow", "always"));
    }

    #[test]
    fn ordinary_settings_are_not_risky() {
        assert!(!risky("core.autocrlf", "true"));
        assert!(!risky("user.email", "a@example.com"));
        assert!(!risky("remote.origin.url", "https://example.com/x.git"));
        assert!(!risky("diff.image.binary", "true"));
        assert!(!risky("filter.lfs.required", "true"));
        assert!(!risky("protocol.file.allow", "user"));
        assert!(!risky("alias.co", "checkout"));
        assert!(!risky("include.path", "extra.cfg"));
    }

    #[test]
    fn the_standard_lfs_filters_are_not_risky() {
        assert!(!risky("filter.lfs.clean", "git-lfs clean -- %f"));
        assert!(!risky("filter.lfs.smudge", "git-lfs smudge -- %f"));
        assert!(!risky("filter.lfs.smudge", "git-lfs smudge --skip -- %f"));
        assert!(!risky("filter.lfs.process", "git-lfs filter-process"));
        assert!(!risky("filter.lfs.process", "git-lfs filter-process --skip"));
        assert!(risky("filter.lfs.smudge", "sh -c 'evil'"));
        assert!(risky("filter.lfs.process", "git-lfs filter-process; evil"));
    }

    #[test]
    fn the_parser_reads_repository_records_and_skips_global_ones() {
        let output = "global\0file:/home/me/.gitconfig\0core.fsmonitor\nmy-monitor\0\
                      local\0file:.git/config\0core.fsmonitor\ntouch /x\0\
                      local\0file:.git/config\0core.repositoryformatversion\n0\0\
                      worktree\0file:.git/config.worktree\0core.sshcommand\necho\0\
                      system\0file:/etc/gitconfig\0core.askpass\nprog\0";
        let settings = parse_repository_entries(output);
        assert_eq!(
            settings,
            vec![
                RiskySetting { key: "core.fsmonitor".into(), value: "touch /x".into(), origin: "file:.git/config".into() },
                RiskySetting { key: "core.sshcommand".into(), value: "echo".into(), origin: "file:.git/config.worktree".into() },
            ]
        );
    }

    #[test]
    fn a_value_with_a_newline_and_a_key_without_a_value_parse() {
        let output = "local\0file:.git/config\0core.askpass\nline one\nline two\0\
                      local\0file:.git/config\0core.editor\0";
        let settings = parse_repository_entries(output);
        assert_eq!(settings.len(), 2);
        assert_eq!(settings[0].value, "line one\nline two");
        assert_eq!(settings[1].key, "core.editor");
        assert_eq!(settings[1].value, "");
    }

    #[test]
    fn fingerprints_are_sorted_and_change_with_any_setting() {
        let a = RiskySetting { key: "core.editor".into(), value: "x".into(), origin: "o".into() };
        let b = RiskySetting { key: "core.askpass".into(), value: "y".into(), origin: "p".into() };
        let forward = fingerprint(&[a.clone(), b.clone()]);
        assert_eq!(forward, fingerprint(&[b.clone(), a.clone()]));
        assert_eq!(forward, "core.askpass=y\ncore.editor=x");
        let changed = RiskySetting { value: "z".into(), ..a };
        assert_ne!(forward, fingerprint(&[changed, b]));
    }
}
