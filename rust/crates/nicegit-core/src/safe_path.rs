//! Choosing where NiceGit may write inside a repository. A write must never follow a symbolic
//! link out of the work tree, so every component on the way is checked before anything is
//! created or written.

use std::io;
use std::path::{Component, Path, PathBuf};

/// The path to write `relative` at inside the work tree `root`, if it is safe to write there.
///
/// Refused: an absolute path, any `..`, and any component that `symlink_metadata` reports as a
/// symbolic link, including the final file itself. An existing parent folder must be a real
/// directory. Trailing components that do not exist yet are fine, since they are created by
/// the write. `root` itself is not checked, so a repository inside a symlinked folder still works.
pub fn safe_target(root: &Path, relative: &Path) -> io::Result<PathBuf> {
    check_path(root, relative, false)
}

/// Like `safe_target`, but the final component may be a symbolic link. Use it only to replace the
/// link itself, such as when a snapshot restores a link; the parents must still be real folders.
pub fn safe_link_target(root: &Path, relative: &Path) -> io::Result<PathBuf> {
    check_path(root, relative, true)
}

fn check_path(root: &Path, relative: &Path, allow_final_link: bool) -> io::Result<PathBuf> {
    // Every component is checked before the walk, since the walk stops at the first missing folder.
    let mut names = Vec::new();
    for component in relative.components() {
        match component {
            Component::Normal(name) => names.push(name),
            Component::CurDir => {}
            Component::ParentDir => return Err(invalid(&format!("{} goes outside the repository.", relative.display()))),
            Component::RootDir | Component::Prefix(_) => {
                return Err(invalid(&format!("{} is not a path inside the repository.", relative.display())));
            }
        }
    }
    if names.is_empty() {
        return Err(invalid("The path is empty."));
    }
    let mut checked = PathBuf::new();
    for (index, name) in names.iter().enumerate() {
        checked.push(name);
        let is_last = index + 1 == names.len();
        match root.join(&checked).symlink_metadata() {
            Ok(metadata) => {
                if metadata.file_type().is_symlink() && !(is_last && allow_final_link) {
                    return Err(symlink_error(&checked));
                }
                if !is_last && !metadata.is_dir() {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        format!("{} is not a folder, so NiceGit cannot write inside it.", checked.display()),
                    ));
                }
            }
            // A missing component means every later one is missing too, which is fine for new files.
            Err(error) if error.kind() == io::ErrorKind::NotFound => break,
            Err(error) => return Err(error),
        }
    }
    Ok(root.join(relative))
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.to_string())
}

fn symlink_error(path: &Path) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, SymlinkRefused { path: path.to_path_buf() })
}

/// The error `safe_target` gives for a symbolic link. It is identifiable, so a caller can show
/// its own translated message, and it is distinct from an ordinary permission failure.
#[derive(Debug)]
struct SymlinkRefused {
    path: PathBuf,
}

impl std::fmt::Display for SymlinkRefused {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{} is a symbolic link, so NiceGit will not write through it.", self.path.display())
    }
}

impl std::error::Error for SymlinkRefused {}

/// The path of the symbolic link that `safe_target` refused, or `None` for any other error.
pub fn refused_symlink(error: &io::Error) -> Option<String> {
    error.get_ref()?.downcast_ref::<SymlinkRefused>().map(|refused| refused.path.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_normal_new_file_is_allowed() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        assert_eq!(safe_target(dir.path(), Path::new("src/new/file.txt")).unwrap(), dir.path().join("src/new/file.txt"));
        assert_eq!(safe_target(dir.path(), Path::new("top.txt")).unwrap(), dir.path().join("top.txt"));
    }

    #[test]
    fn rejects_parent_and_absolute_paths() {
        let dir = tempfile::tempdir().unwrap();
        assert!(safe_target(dir.path(), Path::new("../outside.txt")).is_err());
        assert!(safe_target(dir.path(), Path::new("a/../../outside.txt")).is_err());
        assert!(safe_target(dir.path(), Path::new("/etc/passwd")).is_err());
        assert!(safe_target(dir.path(), Path::new("")).is_err());
    }

    #[test]
    fn a_folder_in_the_way_of_a_parent_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("plain"), "x").unwrap();
        let error = safe_target(dir.path(), Path::new("plain/child.txt")).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_parent_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(outside.path(), dir.path().join("linked")).unwrap();
        let error = safe_target(dir.path(), Path::new("linked/new.txt")).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert!(error.to_string().contains("symbolic link, so NiceGit will not write through it."));
        assert_eq!(refused_symlink(&error).as_deref(), Some("linked"));
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_file_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let target = outside.path().join("secret.txt");
        std::fs::write(&target, "keep").unwrap();
        std::os::unix::fs::symlink(&target, dir.path().join("link.txt")).unwrap();
        let error = safe_target(dir.path(), Path::new("link.txt")).unwrap_err();
        assert!(error.to_string().contains("link.txt is a symbolic link"));
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "keep");
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_folder_as_the_final_component_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(outside.path(), dir.path().join("dir-link")).unwrap();
        assert!(safe_target(dir.path(), Path::new("dir-link")).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_final_link_may_be_replaced_but_a_linked_parent_may_not() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(outside.path(), dir.path().join("dir-link")).unwrap();
        std::os::unix::fs::symlink("target", dir.path().join("link")).unwrap();
        assert_eq!(safe_link_target(dir.path(), Path::new("link")).unwrap(), dir.path().join("link"));
        assert!(safe_link_target(dir.path(), Path::new("dir-link/inner.txt")).is_err());
    }
}
