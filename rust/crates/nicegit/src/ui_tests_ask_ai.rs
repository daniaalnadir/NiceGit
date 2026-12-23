//! Interface tests for Ask AI's Claude destination, its presets and their evidence, and the answer.
//! Stand-ins replace the function that asks Claude, so no test reaches the network.

use std::sync::Mutex;
use std::time::Duration;

use egui_kittest::kittest::Queryable;
use egui_kittest::Harness;

use crate::app::NiceGitApp;
use crate::claude::{self, AskJob};
use crate::ui_tests::*;
use nicegit_core::ai_message::{Answer, Role};

/// What each stand-in was asked, in order, as (role, text) pairs.
type Asked = Vec<(Role, String)>;

static REVIEW_ASKED: Mutex<Vec<Asked>> = Mutex::new(Vec::new());
static FOLLOW_ASKED: Mutex<Vec<Asked>> = Mutex::new(Vec::new());

fn record(store: &Mutex<Vec<Asked>>, job: &AskJob) {
    let asked = job.turns.iter().map(|turn| (turn.role, turn.text.clone())).collect();
    store.lock().unwrap().push(asked);
}

fn answer_text() -> Answer {
    Answer {
        text: "## Findings\n\n- Looks **fine** in `notes.txt`\n- See [the guide](https://example.invalid)\n\n```\ncargo test\n```".into(),
        shortened: false,
    }
}

/// Records the question and answers it.
fn answer_review(job: AskJob) -> Result<Answer, String> {
    record(&REVIEW_ASKED, &job);
    Ok(answer_text())
}

/// Records the question and answers it, for the follow-up test.
fn answer_follow_up(job: AskJob) -> Result<Answer, String> {
    record(&FOLLOW_ASKED, &job);
    Ok(answer_text())
}

/// Waits a while, as a slow request does, so a test can press Stop while it runs.
fn slow_question(_job: AskJob) -> Result<Answer, String> {
    std::thread::sleep(Duration::from_millis(3000));
    Ok(answer_text())
}

/// A key file for the test, so Claude is the destination Ask AI starts with.
fn key_file() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().expect("temporary folder");
    let path = dir.path().join("anthropic-key");
    std::fs::write(&path, "sk-ant-ui-test-key\n").unwrap();
    (dir, path)
}

/// A repository whose notes.txt and .env both have unstaged edits. The .env edit holds a secret.
fn edited_repository() -> tempfile::TempDir {
    let repo = repository();
    std::fs::write(repo.path().join(".env"), "TOKEN=old\n").unwrap();
    git(repo.path(), &["add", ".env"]);
    git(repo.path(), &["commit", "-q", "-m", "Add settings"]);
    std::fs::write(repo.path().join("notes.txt"), "first\nsecond\nthird\n").unwrap();
    std::fs::write(repo.path().join(".env"), "TOKEN=secret-value\n").unwrap();
    repo
}

/// Whether the button labelled exactly `label` is enabled. A longer label containing it does not count.
fn button_enabled(harness: &Harness<'static, NiceGitApp>, label: &str) -> bool {
    !format!("{:?}", harness.get_by_label(label)).contains("disabled: true")
}

/// Opens Ask AI on a loaded repository and waits for its presets.
/// Scrolls the control whose label contains `label` into view, then clicks it.
fn click_contains(harness: &mut Harness<'static, NiceGitApp>, label: &str) {
    harness.get_by_label_contains(label).scroll_to_me();
    harness.run_steps(3);
    harness.get_by_label_contains(label).click();
}

fn open_ask_ai(harness: &mut Harness<'static, NiceGitApp>) {
    loaded(harness);
    click_contains(harness, "Ask AI");
    wait(harness, "the presets", |h| has_label(h, "Explain"));
    settle(harness);
}

fn desk<'a>(harness: &'a Harness<'static, NiceGitApp>) -> &'a crate::ui::desk::Desk {
    &harness.state().repo().expect("a repository is open").desk
}

fn wait_for_evidence(harness: &mut Harness<'static, NiceGitApp>) {
    wait(harness, "the evidence to be gathered", |h| desk(h).auto.is_some());
}

fn wait_for_answer(harness: &mut Harness<'static, NiceGitApp>, count: usize) {
    wait(harness, "Claude's answer", |h| {
        let turns = &desk(h).conversation;
        turns.iter().filter(|turn| turn.role == Role::Assistant).count() == count && desk(h).ask.is_none()
    });
}

#[test]
fn review_attaches_the_working_diff_and_leaves_out_the_env_file() {
    let repo = edited_repository();
    let mut h = open(repo.path());
    open_ask_ai(&mut h);
    h.get_by_label("Review").click();
    wait_for_evidence(&mut h);
    let evidence = desk(&h).auto.clone().expect("evidence");
    assert_eq!(evidence.label, "Added for Review: working changes");
    assert!(evidence.text.contains("+third"), "{}", evidence.text);
    assert!(!evidence.text.contains("secret-value"), "the .env edit is not sent: {}", evidence.text);
    assert!(evidence.text.contains("Changes to .env are not shown: the file may hold secrets."), "{}", evidence.text);
    assert_eq!(evidence.left_out, 1);
    assert!(has_label(&h, "Added for Review: working changes"));
}

#[test]
fn ask_claude_sends_the_prompt_context_and_evidence_and_shows_the_answer() {
    for size in [egui::vec2(1440., 900.), egui::vec2(900., 640.)] {
        let repo = edited_repository();
        let (_key_dir, key) = key_file();
        let mut h = open(repo.path());
        h.set_size(size);
        h.state_mut().key_file = Some(key);
        h.state_mut().asker = answer_review;
        REVIEW_ASKED.lock().unwrap().clear();
        open_ask_ai(&mut h);
        assert_eq!(desk(&h).destination, crate::ui::desk::Destination::Claude, "a saved key starts with Claude");
        h.get_by_label("Explain").click();
        wait_for_evidence(&mut h);
        wait(&mut h, "Ask Claude to be enabled", |h| button_enabled(h, "Ask Claude"));
        h.get_by_label("Ask Claude").click();
        wait_for_answer(&mut h, 1);
        let asked = REVIEW_ASKED.lock().unwrap().last().cloned().expect("the stand-in was asked");
        assert_eq!(asked.len(), 1);
        assert_eq!(asked[0].0, Role::User);
        assert!(asked[0].1.starts_with("Explain this change in plain language"), "{}", asked[0].1);
        assert!(asked[0].1.contains("Added for Explain: working changes"));
        assert!(asked[0].1.contains("+third"));
        assert!(!asked[0].1.contains("secret-value"));
        wait(&mut h, "the answer to be shown", |h| h.query_all_by_label_contains("Findings").next().is_some());
        assert!(h.query_all_by_label_contains("Answer").next().is_some());
        assert!(!h.state().repo().unwrap().desk.conversation.is_empty());
    }
}

#[test]
fn a_follow_up_sends_the_whole_conversation_of_three_turns() {
    let repo = edited_repository();
    let (_key_dir, key) = key_file();
    let mut h = open(repo.path());
    h.state_mut().key_file = Some(key);
    h.state_mut().asker = answer_follow_up;
    FOLLOW_ASKED.lock().unwrap().clear();
    open_ask_ai(&mut h);
    h.get_by_label("Review").click();
    wait_for_evidence(&mut h);
    wait(&mut h, "Ask Claude to be enabled", |h| button_enabled(h, "Ask Claude"));
    h.get_by_label("Ask Claude").click();
    wait_for_answer(&mut h, 1);
    type_into(&mut h, "Ask a follow-up", "Which test covers it?");
    settle(&mut h);
    h.get_by_label("Send").click();
    wait_for_answer(&mut h, 2);
    let asked = FOLLOW_ASKED.lock().unwrap().last().cloned().expect("the follow-up was asked");
    let roles: Vec<Role> = asked.iter().map(|(role, _)| *role).collect();
    assert_eq!(roles, [Role::User, Role::Assistant, Role::User]);
    assert_eq!(asked[2].1, "Which test covers it?");
    assert!(asked[0].1.starts_with("Review the changes against the goal"), "the first turn is the text as sent");
}

#[test]
fn stop_cancels_the_question_and_removes_its_unanswered_turn() {
    let repo = edited_repository();
    let (_key_dir, key) = key_file();
    let mut h = open(repo.path());
    h.state_mut().key_file = Some(key);
    h.state_mut().asker = slow_question;
    open_ask_ai(&mut h);
    h.get_by_label("Review").click();
    wait_for_evidence(&mut h);
    wait(&mut h, "Ask Claude to be enabled", |h| button_enabled(h, "Ask Claude"));
    h.get_by_label("Ask Claude").click();
    wait(&mut h, "the question to start", |h| desk(h).ask.is_some());
    h.get_by_label("Stop").click();
    settle(&mut h);
    assert!(desk(&h).ask.is_none(), "Stop cancels the request");
    assert!(desk(&h).conversation.is_empty(), "the unanswered question is removed");
}

#[test]
fn without_a_key_claude_shows_a_warning_and_cannot_ask() {
    if claude::environment_key().is_some() {
        return; // The environment's key would make this test's premise false.
    }
    let repo = edited_repository();
    let mut h = open(repo.path());
    open_ask_ai(&mut h);
    assert_eq!(desk(&h).destination, crate::ui::desk::Destination::Agent, "no key starts with Agent");
    h.get_by_label("Claude").click();
    settle(&mut h);
    assert!(has_label(&h, "No API key is saved. Add one in Settings, under Claude."));
    assert!(has_label(&h, "Open Settings"));
    assert!(!button_enabled(&h, "Ask Claude"));
}

#[test]
fn switching_repositories_cancels_the_question_running_for_the_other() {
    let repo = edited_repository();
    let other = repository();
    let (_key_dir, key) = key_file();
    let mut h = open(repo.path());
    h.state_mut().key_file = Some(key);
    h.state_mut().asker = slow_question;
    open_ask_ai(&mut h);
    h.get_by_label("Review").click();
    wait_for_evidence(&mut h);
    wait(&mut h, "Ask Claude to be enabled", |h| button_enabled(h, "Ask Claude"));
    h.get_by_label("Ask Claude").click();
    wait(&mut h, "the question to start", |h| desk(h).ask.is_some());
    h.state_mut().open(other.path().to_path_buf());
    wait(&mut h, "the other repository", |h| h.state().repo().is_some_and(|r| r.path != repo.path()));
    assert!(h.state().repos[0].desk.ask.is_none(), "the question for the first repository was cancelled");
    assert!(h.state().repos[0].desk.conversation.is_empty());
}
