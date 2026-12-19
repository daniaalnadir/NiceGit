//! Git commands, output parsers, and commit graph layout for NiceGit.
//!
//! NiceGit drives the `git` command-line program rather than a Git library, so it behaves
//! exactly like the user's own Git, including their configuration, hooks, and credentials.

pub mod absorb;
pub mod agents;
pub mod ai_message;
pub mod azure_devops;
pub mod bisect;
pub mod bitbucket;
pub mod blame;
pub mod branch_compare;
pub mod cleanup;
pub mod client;
pub mod command_log;
pub mod commit_tree;
pub mod compare;
pub mod conflict;
pub mod containing;
pub mod diff;
pub mod discover;
pub mod external;
pub mod feedback;
pub mod file_history;
pub mod forge_api;
pub mod git_config;
pub mod gitea;
pub mod gitflow;
pub mod github;
pub mod github_review;
pub mod gitlab;
pub mod graph;
pub mod hosting;
pub mod inline;
pub mod insights;
pub mod install;
mod json;
pub mod lfs;
pub mod line_counts;
pub mod merge_preview;
pub mod models;
pub mod parsers;
pub mod patch_apply;
pub mod practice;
pub mod range_diff;
pub mod rebase;
pub mod reflog;
pub mod repo_trust;
pub mod restore;
pub mod runner;
pub mod safe_path;
pub mod search;
pub mod settings;
pub mod signature;
pub mod snapshots;
pub mod split;
pub mod stack;
pub mod staging;
pub mod submodule;
pub mod tracked;
pub mod undo;
pub mod updates;
pub mod word_diff;
pub mod worktree;

pub use client::{GitClient, NewRepository, PullStrategy};
pub use models::*;
pub use safe_path::{refused_symlink, safe_link_target, safe_target};
