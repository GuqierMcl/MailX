use std::sync::Mutex;

use super::*;
use crate::imap::test_writable_session_with;

#[derive(Default)]
struct Recorder {
    calls: Mutex<Vec<String>>,
    give_back_on_refusal: u32,
}

impl Recorder {
    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
    fn push(&self, call: String) {
        self.calls.lock().unwrap().push(call);
    }
}

impl MoveQueue for Recorder {
    fn note_target(
        &self,
        message_ids: &[String],
        uid_validity: u32,
        uid_next: Option<u32>,
    ) -> Result<(), AppError> {
        self.push(format!(
            "note {} {uid_validity} {uid_next:?}",
            message_ids.join(",")
        ));
        Ok(())
    }
    fn moved(&self, landed: &[MoveLanding], lost: &[String]) -> Result<(), AppError> {
        let landed: Vec<String> = landed
            .iter()
            .map(|l| format!("{}@{}:{}", l.message_id, l.uid_validity, l.uid))
            .collect();
        self.push(format!(
            "moved [{}] lost [{}]",
            landed.join(","),
            lost.join(",")
        ));
        Ok(())
    }
    fn refused(&self, message_ids: &[String]) -> Result<u32, AppError> {
        self.push(format!("refused {}", message_ids.join(",")));
        Ok(self.give_back_on_refusal)
    }
    fn impossible(&self, message_ids: &[String]) -> Result<u32, AppError> {
        self.push(format!("impossible {}", message_ids.join(",")));
        Ok(message_ids.len() as u32)
    }
}

fn pending(uid: u32) -> PendingMove {
    PendingMove {
        message_id: format!("m{uid}"),
        folder_id: "folder-inbox".into(),
        folder_remote_name: "INBOX".into(),
        uid_validity: 9,
        uid,
        target_folder_id: "folder-work".into(),
        target_remote_name: "Work".into(),
        target_uid_validity: None,
        target_uid_next: None,
        message_id_header: Some(format!("<{uid}@example.test>")),
        attempts: 0,
    }
}

fn retried(uid: u32, uid_next: u32) -> PendingMove {
    PendingMove {
        target_uid_validity: Some(20),
        target_uid_next: Some(uid_next),
        ..pending(uid)
    }
}

fn examine_work(uid_next: u32) -> (String, String) {
    (
        "EXAMINE \"Work\"".into(),
        format!(
            "* 4 EXISTS\r\n* OK [UIDVALIDITY 20] x\r\n* OK [UIDNEXT {uid_next}] x\r\n{{tag}} OK [READ-ONLY] done\r\n"
        ),
    )
}

fn select_inbox() -> (String, String) {
    (
        "SELECT \"INBOX\"".into(),
        "* 3 EXISTS\r\n* OK [PERMANENTFLAGS (\\Deleted \\Seen \\*)] x\r\n* OK [UIDVALIDITY 9] x\r\n{tag} OK [READ-WRITE] done\r\n"
            .into(),
    )
}

fn reply(command: &str, reply: &str) -> (String, String) {
    (command.into(), reply.into())
}

#[tokio::test]
async fn move_with_copyuid_in_an_untagged_ok_lands_each_message() {
    let (mut session, server) = test_writable_session_with(
        "IMAP4rev1 MOVE UIDPLUS",
        vec![
            examine_work(40),
            select_inbox(),
            reply(
                "UID MOVE 4,7 \"Work\"",
                "* OK [COPYUID 20 4,7 40:41] moved\r\n* 1 EXPUNGE\r\n* 1 EXPUNGE\r\n{tag} OK done\r\n",
            ),
        ],
    )
    .await;
    let queue = Recorder::default();
    let report = push_moves(&mut session, &queue, vec![pending(4), pending(7)])
        .await
        .unwrap();
    assert_eq!(
        report,
        MoveReport {
            moved: 2,
            given_back: 0,
            waiting: 0
        }
    );
    assert_eq!(
        queue.calls(),
        [
            "note m4,m7 20 Some(40)",
            "moved [m4@20:40,m7@20:41] lost []"
        ]
    );
    server.await.unwrap();
}

#[tokio::test]
async fn copy_and_uid_expunge_take_copyuid_from_the_tagged_completion() {
    let (mut session, server) = test_writable_session_with(
        "IMAP4rev1 UIDPLUS",
        vec![
            examine_work(40),
            select_inbox(),
            reply(
                "UID COPY 4 \"Work\"",
                "{tag} OK [COPYUID 20 4 40] copied\r\n",
            ),
            reply("UID STORE 4 +FLAGS.SILENT (\\Deleted)", "{tag} OK done\r\n"),
            reply("UID EXPUNGE 4", "* 1 EXPUNGE\r\n{tag} OK done\r\n"),
        ],
    )
    .await;
    let queue = Recorder::default();
    push_moves(&mut session, &queue, vec![pending(4)])
        .await
        .unwrap();
    assert_eq!(queue.calls()[1], "moved [m4@20:40] lost []");
    server.await.unwrap();
}

#[tokio::test]
async fn without_copyuid_a_single_message_id_match_above_uidnext_is_taken() {
    let (mut session, server) = test_writable_session_with(
        "IMAP4rev1 MOVE",
        vec![
            examine_work(40),
            select_inbox(),
            reply("UID MOVE 4:6 \"Work\"", "{tag} OK done\r\n"),
            examine_work(43),
            reply(
                "UID SEARCH UID 40:* HEADER Message-ID \"<4@example.test>\"",
                "* SEARCH 41\r\n{tag} OK done\r\n",
            ),
            // Two copies: neither is taken.
            reply(
                "UID SEARCH UID 40:* HEADER Message-ID \"<5@example.test>\"",
                "* SEARCH 40 42\r\n{tag} OK done\r\n",
            ),
            // `40:*` matched only an older, lower UID.
            reply(
                "UID SEARCH UID 40:* HEADER Message-ID \"<6@example.test>\"",
                "* SEARCH 12\r\n{tag} OK done\r\n",
            ),
        ],
    )
    .await;
    let queue = Recorder::default();
    let report = push_moves(
        &mut session,
        &queue,
        vec![pending(4), pending(5), pending(6)],
    )
    .await
    .unwrap();
    assert_eq!(report.moved, 3);
    assert_eq!(queue.calls()[1], "moved [m4@20:41] lost [m5,m6]");
    server.await.unwrap();
}

#[tokio::test]
async fn a_server_without_move_or_uidplus_is_never_touched() {
    let (mut session, server) = test_writable_session_with("IMAP4rev1", vec![]).await;
    let queue = Recorder::default();
    let report = push_moves(&mut session, &queue, vec![pending(4)])
        .await
        .unwrap();
    assert_eq!(report.given_back, 1);
    assert_eq!(queue.calls(), ["impossible m4"]);
    server.await.unwrap();
}

#[tokio::test]
async fn a_refused_move_stays_queued_and_a_changed_generation_gives_it_back() {
    let (mut session, server) = test_writable_session_with(
        "IMAP4rev1 MOVE UIDPLUS",
        vec![
            examine_work(40),
            select_inbox(),
            reply("UID MOVE 4 \"Work\"", "{tag} NO over quota\r\n"),
        ],
    )
    .await;
    let queue = Recorder::default();
    let report = push_moves(&mut session, &queue, vec![pending(4)])
        .await
        .unwrap();
    assert_eq!(
        report,
        MoveReport {
            moved: 0,
            given_back: 0,
            waiting: 1
        }
    );
    assert_eq!(queue.calls()[1], "refused m4");
    server.await.unwrap();

    let (mut session, server) = test_writable_session_with(
        "IMAP4rev1 MOVE UIDPLUS",
        vec![
            examine_work(40),
            (
                "SELECT \"INBOX\"".into(),
                "* OK [UIDVALIDITY 77] x\r\n{tag} OK [READ-WRITE] done\r\n".into(),
            ),
        ],
    )
    .await;
    let queue = Recorder::default();
    let report = push_moves(&mut session, &queue, vec![pending(4)])
        .await
        .unwrap();
    assert_eq!(report.given_back, 1);
    assert_eq!(queue.calls()[1], "impossible m4");
    server.await.unwrap();
}

#[tokio::test]
async fn a_retry_does_not_move_again_what_already_left_the_source() {
    // UID 4 reached the server last time (the connection dropped before the
    // answer); UID 5 is still in the source.
    let (mut session, server) = test_writable_session_with(
        "IMAP4rev1 MOVE UIDPLUS",
        vec![
            select_inbox(),
            reply("UID SEARCH UID 4:5", "* SEARCH 5\r\n{tag} OK done\r\n"),
            reply(
                "UID MOVE 5 \"Work\"",
                "* OK [COPYUID 20 5 41] moved\r\n{tag} OK done\r\n",
            ),
            examine_work(42),
            reply(
                "UID SEARCH UID 40:* HEADER Message-ID \"<4@example.test>\"",
                "* SEARCH 40\r\n{tag} OK done\r\n",
            ),
        ],
    )
    .await;
    let queue = Recorder::default();
    push_moves(&mut session, &queue, vec![retried(4, 40), retried(5, 40)])
        .await
        .unwrap();
    assert_eq!(queue.calls(), ["moved [m5@20:41,m4@20:40] lost []"]);
    server.await.unwrap();
}

#[test]
fn copyuid_sets_pair_in_order_and_refuse_mismatched_or_huge_sets() {
    use async_imap::imap_proto::rfc4315::UidSetMember::{Uid, UidRange};
    // A range may be written high end first; it still covers the same UIDs.
    let backwards = std::ops::RangeInclusive::new(42, 40);
    let copy = CopyUid::parse(20, &[Uid(4), UidRange(7..=8)], &[UidRange(backwards)]).unwrap();
    assert_eq!(copy.pairs, [(4, 40), (7, 41), (8, 42)]);
    assert_eq!(copy.destination(7), Some(41));
    assert!(CopyUid::parse(20, &[Uid(4)], &[UidRange(40..=41)]).is_none());
    assert!(CopyUid::parse(20, &[UidRange(1..=u32::MAX)], &[UidRange(1..=u32::MAX)]).is_none());
}
