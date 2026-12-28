/// macOS can put the system temp directory under the /var symlink. Only
/// resolve the parent, so links created by a test still reach the instance checks.
pub(crate) fn instance_dir() -> tempfile::TempDir {
    let parent = tempfile::env::temp_dir();
    #[cfg(unix)]
    let parent = parent.canonicalize().expect("resolve temporary directory");
    tempfile::tempdir_in(parent).expect("create test instance directory")
}
