//! Only application bundles load Sparkle. Command-line builds, tests, managed
//! copies and other operating systems do not link or initialise AppKit.
use crate::app::NiceGitApp;
use crate::updates::UpdateMode;

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub enum State {
    #[default]
    Inactive,
    Idle,
    Available,
    Downloading,
    Ready,
    Scheduled,
    Unavailable,
}

#[cfg(all(target_os = "macos", not(test)))]
mod native {
    use nicegit_core::install::InstallMethod;
    use std::{ffi::CString, os::unix::ffi::OsStrExt, sync::OnceLock};
    type Entry = unsafe extern "C" fn(i32, i32, i32) -> i32;

    fn load() -> Option<Entry> {
        let InstallMethod::MacBundle(bundle) = crate::install::current_method() else { return None };
        let path = bundle.join("Contents/Frameworks/NiceGitUpdater.dylib");
        let file = CString::new(path.as_os_str().as_bytes()).ok()?;
        // SAFETY: Only load the signed, embedded bridge. The bundle signs it
        // with the same identity as the executable. Keep it loaded for the
        // lifetime of any Objective-C delegates or scheduled callbacks.
        unsafe {
            let handle = libc::dlopen(file.as_ptr(), libc::RTLD_LOCAL | libc::RTLD_NOW);
            if handle.is_null() {
                return None;
            }
            let symbol = libc::dlsym(handle, c"nicegit_sparkle".as_ptr());
            if symbol.is_null() {
                return None;
            }
            Some(std::mem::transmute::<*mut libc::c_void, Entry>(symbol))
        }
    }
    pub(super) fn call(mode: i32, blocked: bool, action: i32) -> Option<i32> {
        static ENTRY: OnceLock<Option<Entry>> = OnceLock::new();
        let InstallMethod::MacBundle(_) = crate::install::current_method() else { return None };
        // A failed load must not silently fall back to the old bundle swap.
        let Some(entry) = ENTRY.get_or_init(load) else { return Some(-1) };
        // SAFETY: Called from eframe's UI and shutdown callbacks on the main
        // thread. The bridge checks that constraint before invoking Sparkle.
        Some(unsafe { entry(mode, i32::from(blocked), action) })
    }
}

#[cfg(any(not(target_os = "macos"), test))]
mod native {
    pub(super) fn call(_: i32, _: bool, _: i32) -> Option<i32> {
        None
    }
}

fn preference(enabled: bool, mode: UpdateMode) -> i32 {
    if !enabled {
        return 0;
    }
    match mode {
        UpdateMode::Notify => 1,
        UpdateMode::Download => 2,
        UpdateMode::OnQuit => 3,
    }
}

impl NiceGitApp {
    pub(crate) fn sync_sparkle(&mut self, check: bool) {
        let mode = preference(self.settings.check_for_updates, self.settings.update_mode);
        let blocked = self.busy.is_some() || self.has_unsaved_editor();
        self.sparkle = match native::call(mode, blocked, i32::from(check)) {
            None => State::Inactive,
            Some(0) => State::Idle,
            Some(1) => State::Available,
            Some(2) => State::Downloading,
            Some(3) => State::Ready,
            Some(4) => State::Scheduled,
            Some(_) => State::Unavailable,
        };
    }
    pub(crate) fn uses_sparkle(&self) -> bool {
        self.sparkle != State::Inactive
    }
    pub(crate) fn finish_sparkle(&self) {
        if self.uses_sparkle() {
            native::call(0, true, 2);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_modes_are_distinct_and_disabled_checks_override_all() {
        for (mode, expected) in [(UpdateMode::Notify, 1), (UpdateMode::Download, 2), (UpdateMode::OnQuit, 3)] {
            assert_eq!(preference(true, mode), expected);
            assert_eq!(preference(false, mode), 0);
        }
    }
}
