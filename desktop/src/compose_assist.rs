//! Writing help in the composer (`docs/architecture/ai-chat-ui.md` section
//! 5.3). Open to composer windows and the main window's inline composer, and
//! narrower than the assistant's commands: a composer window may only start
//! a compose run for its own draft, and only follow or stop compose runs of
//! that draft.

use crate::rpc_bridge::desktop_rpc_commands;

desktop_rpc_commands!(
    compose_assist_state,
    compose_assist_grant_consent,
    compose_assist_start,
    compose_assist_cancel,
    compose_assist_snapshot,
);

#[cfg(test)]
mod tests {
    use mailx_host_rpc::compose_assist::owned_run;
    use uuid::Uuid;

    use crate::rpc_bridge::window_scope;
    use crate::window_access::WindowKind;

    #[test]
    fn a_composer_follows_only_its_own_drafts_compose_runs() {
        let own = Uuid::new_v4();
        let other = Uuid::new_v4().hyphenated().to_string();
        let composer = window_scope(WindowKind::Composer(own));
        let main = window_scope(WindowKind::Main);
        assert!(owned_run(composer, Some(own.hyphenated().to_string())).is_ok());
        assert!(owned_run(composer, Some(other.clone())).is_err());
        // A chat or summary run has no draft: not a compose run at all.
        assert!(owned_run(composer, None).is_err());
        assert!(owned_run(main, Some(other)).is_ok());
        assert!(owned_run(main, None).is_err());
    }
}
