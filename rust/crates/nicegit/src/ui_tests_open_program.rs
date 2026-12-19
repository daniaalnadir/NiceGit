//! Interface test for opening a file that can run as a program: the person confirms first, and
//! nothing is handed to the system until they press Open. It uses the helpers in `ui_tests`.

use std::path::Path;

use egui_kittest::kittest::Queryable;

use crate::ui_tests::*;

fn opened_files() -> Vec<std::path::PathBuf> {
    crate::ui::changes::OPENED.with(|opened| opened.borrow().clone())
}

#[test]
fn a_script_is_confirmed_before_its_default_app_opens_it() {
    let repo = repository();
    let path = repo.path();
    std::fs::write(path.join("setup.command"), "#!/bin/sh\necho hi\n").unwrap();
    let mut harness = open(path);
    loaded(&mut harness);
    crate::ui::changes::OPENED.with(|opened| opened.borrow_mut().clear());
    harness.get_by_label("setup.command").click_secondary();
    wait(&mut harness, "the file's menu", |h| h.query_all_by_label_contains("Open in default app").next().is_some());
    harness.get_by_label_contains("Open in default app").click();
    settle(&mut harness);

    assert!(harness.query_by_label("Open a program?").is_some(), "the confirmation's title is shown");
    assert!(harness.query_by_label_contains("can run as a program").is_some(), "the confirmation names the file");
    assert!(opened_files().is_empty(), "nothing opens before Open is pressed");

    harness.get_by_label("Open").click();
    settle(&mut harness);
    let canonical = |p: &Path| p.canonicalize().unwrap();
    assert_eq!(opened_files().iter().map(|p| canonical(p)).collect::<Vec<_>>(), vec![canonical(&path.join("setup.command"))]);
}
