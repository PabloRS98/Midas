//! Desktop re-exports of the fail-closed GitHub Releases auto-updater in `midas_core`.

#[allow(unused_imports)]
pub use midas_core::updater::{
    ALLOWED_DOWNLOAD_PREFIX, CURRENT_VERSION, GITHUB_OWNER, GITHUB_REPO, RELEASES_URL,
    UpdateCheckResult, apply_self_update, cleanup_old_executable, fetch_latest_release, is_newer,
    wait_for_previous_pid,
};
