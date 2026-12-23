//! Interface tests for the Agents window: starting an agent on a task from the window, following
//! an agent's worktree with its progress, and keeping Start disabled without a task. The app
//! records the agent it would start instead of running it, so no coding agent runs in a test.

use egui_kittest::kittest::{NodeT, Queryable};
use egui_kittest::Harness;
use nicegit_core::agents::{AgentKind, AgentTask};
use nicegit_core::GitClient;

use crate::app::NiceGitApp;
use crate::tools::agents::AgentsWindow;
use crate::ui_tests::*;

/// Opens the Agents window in the app and waits for it to draw.
fn open_agents(harness: &mut Harness<'static, NiceGitApp>) {
    harness.state_mut().open_tool(Box::new(AgentsWindow::new()));
    wait(harness, "the agents window", |h| h.state().tools.iter().any(|tool| tool.id() == "agents"));
    settle(harness);
}

/// Scrolls the control whose label contains `label` into view, then clicks it.
fn click_contains(harness: &mut Harness<'static, NiceGitApp>, label: &str) {
    harness.get_by_label_contains(label).scroll_to_me();
    harness.run_steps(3);
    harness.get_by_label_contains(label).click();
}

/// The text a text field with this accessible label holds, or an empty string.
fn field_value(harness: &Harness<'static, NiceGitApp>, label: &str) -> String {
    harness
        .query_by_role_and_label(egui::accesskit::Role::TextInput, label)
        .and_then(|node| node.accesskit_node().value().map(|value| value.to_string()))
        .unwrap_or_default()
}

#[test]
fn start_an_agent_on_a_task_from_the_window() {
    let repo = repository();
    let mut harness = open(repo.path());
    loaded(&mut harness);
    open_agents(&mut harness);

    type_into(&mut harness, "Task", "Fix the search box crash");
    settle(&mut harness);
    wait(&mut harness, "the branch name to follow the task", |h| field_value(h, "Branch") == "agent/fix-the-search-box-crash");
    wait(&mut harness, "Start agent to be enabled", |h| enabled(h, "Start agent"));
    click_contains(&mut harness, "Start agent");

    wait(&mut harness, "the agent to be started", |h| h.state().agent_launches.len() == 1 && h.state().busy.is_none());
    idle(&mut harness);

    let parent = repo.path().parent().expect("a parent folder");
    let folder = parent.join(format!("{}.worktrees", folder_name(repo.path()))).join("agent-fix-the-search-box-crash");
    assert!(folder.is_dir(), "the worktree folder should exist at {}", folder.display());
    git(repo.path(), &["rev-parse", "--verify", "refs/heads/agent/fix-the-search-box-crash"]);

    let (launched_in, program, args) = harness.state().agent_launches[0].clone();
    assert_eq!(program, "claude");
    assert_eq!(args, vec!["Fix the search box crash".to_string()]);
    assert_eq!(launched_in.canonicalize().expect("launch folder"), folder.canonicalize().expect("canonical worktree"));
    let active = harness.state().repo().expect("an open repository").path.clone();
    assert_eq!(active.canonicalize().expect("open folder"), folder.canonicalize().expect("canonical worktree"));

    let record = nicegit_core::agents::read_record(&folder).expect("the task record beside the worktree");
    assert_eq!(record.agent, AgentKind::Claude);
    assert_eq!(record.base_branch, "main");
}

#[test]
fn an_agent_worktree_shows_its_progress_and_opens_a_comparison() {
    let repo = repository();
    let parent = temp_dir();
    let folder = parent.path().join("agent-search");
    let base = git(repo.path(), &["rev-parse", "HEAD"]);
    let task = AgentTask {
        agent: AgentKind::Codex,
        task: "Fix the search box crash".to_string(),
        base_branch: "main".to_string(),
        base_commit: base.clone(),
        started_at: 1_700_000_000,
    };
    GitClient::new().create_agent_worktree(&task, "agent/search", &base, &folder, repo.path()).expect("the agent worktree");
    git(&folder, &["commit", "--allow-empty", "-q", "-m", "Try a fix"]);

    let mut harness = open(repo.path());
    loaded(&mut harness);
    open_agents(&mut harness);

    wait(&mut harness, "the card's task", |h| h.query_all_by_label_contains("Fix the search box crash").next().is_some());
    wait(&mut harness, "the progress of one commit", |h| h.query_all_by_label_contains("1 commit ·").next().is_some());

    let comparison = "agent/search and main";
    // The card sits below the window's first screen; a click on an off-screen button does nothing.
    harness.get_by_label_contains("Review changes").scroll_to_me();
    harness.run_steps(3);
    click_until(
        &mut harness,
        "the branch comparison to open",
        |h| {
            if let Some(button) = h.query_by_label_contains("Review changes").filter(|_| enabled(h, "Review changes")) {
                button.click();
            }
        },
        |h| h.state().tools.iter().any(|tool| tool.title() == comparison),
    );
    assert!(harness.state().tools.iter().any(|tool| tool.title() == comparison));
}

#[test]
fn start_stays_disabled_without_a_task() {
    let repo = repository();
    let mut harness = open(repo.path());
    loaded(&mut harness);
    open_agents(&mut harness);

    wait(&mut harness, "the start button", |h| h.query_all_by_label_contains("Start agent").next().is_some());
    assert!(!enabled(&harness, "Start agent"), "Start should be disabled with no task");
    harness.get_by_label_contains("Start agent").click();
    settle(&mut harness);

    assert!(harness.state().agent_launches.is_empty());
    assert_eq!(git(repo.path(), &["branch", "--list", "agent/task"]), "");
}

#[test]
fn agent_patch_copy_preserves_the_source_index_and_working_file() {
    let repo = repository();
    let path = repo.path();
    std::fs::write(path.join("notes.txt"), "only the index\n").unwrap();
    git(path, &["add", "notes.txt"]);
    std::fs::write(path.join("notes.txt"), "private later edit\n").unwrap();
    let mut h = open(path);
    loaded(&mut h);
    open_agents(&mut h);
    type_into(&mut h, "Task", "Review staged notes");
    settle(&mut h);
    h.get_by_label("Preview staged patch").click();
    wait(&mut h, "patch preview", |h| has_label(h, "Copy these staged changes into the new worktree"));
    h.get_by_label("Copy these staged changes into the new worktree").click();
    settle(&mut h);
    click_contains(&mut h, "Start agent");
    wait(&mut h, "agent launched", |h| !h.state().agent_launches.is_empty());
    let dir = &h.state().agent_launches[0].0;
    assert_eq!(std::fs::read_to_string(dir.join("notes.txt")).unwrap(), "only the index\n");
    assert_eq!(git(path, &["show", ":notes.txt"]), "only the index");
    assert_eq!(std::fs::read_to_string(path.join("notes.txt")).unwrap(), "private later edit\n");
}

#[test]
fn review_handover_prepares_an_agent_without_launching_it() {
    let repo = repository();
    let mut h = open(repo.path());
    loaded(&mut h);
    click_contains(&mut h, "Ask AI");
    wait(&mut h, "local context", |h| has_label(h, "Handover"));
    h.get_by_label("Explain").click();
    wait(&mut h, "the preset's evidence", |h| h.state().repos[h.state().active].desk.auto.is_some());
    settle(&mut h);
    assert!(enabled(&h, "New agent…"));
    h.get_by_label("New agent…").click();
    wait(&mut h, "agent form", |h| !h.state().repos[h.state().active].desk.assistant);
    settle(&mut h);
    assert!(field_value(&h, "Task").contains("Explain this change"));
    assert!(h.state().agent_launches.is_empty());
}

#[test]
fn focus_expands_the_graph_and_returns_to_overview() {
    let repo = repository();
    let mut h = open(repo.path());
    loaded(&mut h);
    click_contains(&mut h, "Focus");
    settle(&mut h);
    assert!(!has_label(&h, "Commit summary"));
    assert!(has_label(&h, "Start the notes"));
    h.get_by_label("Overview").click();
    settle(&mut h);
    assert!(has_label(&h, "Commit summary"));
}

#[test]
fn agent_cards_flag_a_shared_path_even_before_commits() {
    let repo = repository();
    let parent = temp_dir();
    let base = git(repo.path(), &["rev-parse", "HEAD"]);
    for name in ["one", "two"] {
        let task = AgentTask {
            agent: AgentKind::Codex,
            task: name.to_string(),
            base_branch: "main".into(),
            base_commit: base.clone(),
            started_at: 1,
        };
        let folder = parent.path().join(name);
        GitClient::new().create_agent_worktree(&task, &format!("agent/{name}"), &base, &folder, repo.path()).unwrap();
        std::fs::write(folder.join("notes.txt"), name).unwrap();
        if name == "one" {
            git(&folder, &["commit", "-am", "First pass"]);
        }
    }
    let mut h = open(repo.path());
    loaded(&mut h);
    open_agents(&mut h);
    wait(&mut h, "committed and working file overlap", |h| h.query_all_by_label_contains("Also edited by another agent").count() == 2);
}

#[test]
fn assistant_switches_destinations_and_keeps_notes_available() {
    let repo = repository();
    let mut h = open(repo.path());
    h.set_size(egui::vec2(900., 640.));
    loaded(&mut h);
    click_contains(&mut h, "Ask AI");
    wait(&mut h, "prompt", |h| has_label(h, "Explain"));
    h.get_by_label("Explain").click();
    wait(&mut h, "the preset's evidence", |h| h.state().repos[h.state().active].desk.auto.is_some());
    settle(&mut h);
    h.get_by_role_and_label(egui::accesskit::Role::Button, "Destination").click();
    h.run_steps(8);
    h.get_by_label("Local model").click();
    settle(&mut h);
    assert!(has_label(&h, "Ask locally"));
    assert!(!has_label(&h, "New agent…"));
    h.get_by_label("Agent").click();
    wait(&mut h, "the preset's evidence", |h| enabled(h, "New agent…"));
    h.get_by_role_and_label(egui::accesskit::Role::Button, "Task").click();
    h.run_steps(8);
    h.get_by_role_and_label(egui::accesskit::Role::Button, "Handover").click();
    h.run_steps(8);
    assert!(h.get_by_label("Save notes locally").rect().bottom() < h.get_by_label("New agent…").rect().top());
    wait(&mut h, "handover details", |h| has_label(h, "Save notes locally"));
    assert!(h.state().agent_launches.is_empty());
}
