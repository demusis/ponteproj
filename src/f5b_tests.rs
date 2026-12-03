//! F5b: o recibo no mesmo commit, onde uma transação comporta. No principal,
//! consulta do recibo, efeito, identidades e recibo são uma só transação; o
//! e-mail local ou em pasta grava registro, anexos, recibo de importação e
//! fila juntos; anexos só se completam com a fonte provada. Só testes.

use super::f5a_tests::{cards, eml, files, legacy_capture, local, mails, question, reasons};
use super::*;
use crate::attachments::Owner;
use crate::f3a2_tests::{applied_by_an_older_host, capture, fsync, two, Team};
use crate::idents::hooks;
use crate::intranet::{process_rpc, ConflictResolution, IntranetMutation, RpcRequest, RpcResponse};
use crate::storage::Store;
use sha2::{Digest, Sha256};

fn three() -> Vec<u8> {
    eml(
        "Texto comum",
        "um",
        &[
            ("a.pdf", "anexo a"),
            ("b.pdf", "anexo b"),
            ("c.pdf", "anexo c"),
        ],
    )
}

fn shas(bytes: &[u8]) -> Vec<String> {
    let mut out: Vec<String> = parse(bytes)
        .unwrap()
        .attachments
        .iter()
        .map(|a| format!("{:x}", Sha256::digest(&a.data)))
        .collect();
    out.sort();
    out
}

fn count(store: &Store, sql: &str) -> i64 {
    store.conn.query_row(sql, [], |r| r.get(0)).unwrap()
}

/// The manifests of the import receipts, with their state.
fn receipts(store: &Store) -> Vec<(String, String)> {
    store
        .conn
        .prepare("SELECT state,manifest FROM import_receipts ORDER BY request_id")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .map(|r| r.unwrap())
        .collect()
}

/// One receipt, done, in the versioned form, listing the files of `bytes`.
fn assert_manifest(store: &Store, bytes: &[u8]) {
    let all = receipts(store);
    assert_eq!(all.len(), 1, "{all:?}");
    assert_eq!(all[0].0, "done");
    let manifest: serde_json::Value = serde_json::from_str(&all[0].1).unwrap();
    assert_eq!(manifest["v"], 2, "{manifest}");
    let mut listed: Vec<String> = serde_json::from_value(manifest["anexos"].clone()).unwrap();
    listed.sort();
    assert_eq!(listed, shas(bytes));
}

// ------------------------------------------------- o principal --

const EVENTS: &str = "SELECT count(*) FROM team_events";

fn send(store: &mut Store, request: RpcRequest) -> Result<RpcResponse> {
    let cfg = store.load_intranet_config().unwrap();
    process_rpc(
        store,
        &cfg,
        RpcRequest::V2 {
            level: crate::sharedfolder::LEVEL,
            request: Box::new(request),
        },
    )
}

fn change(uid: &str, mutation: &IntranetMutation) -> RpcRequest {
    RpcRequest::Mutate {
        actor: "SERVIDOR-A".into(),
        mutation: mutation.clone(),
        client_schema: crate::storage::FOLDER_CONTENT_SCHEMA,
        expected_generation: String::new(),
        mutation_uid: uid.into(),
        idents: Vec::new(),
        refs: None,
        leaves: None,
        frame: None,
    }
}

fn asked(store: &mut Store, uid: &str) -> RpcResponse {
    send(
        store,
        RpcRequest::ReceiptOf {
            mutation_uid: uid.into(),
            idents: Vec::new(),
        },
    )
    .unwrap()
}

/// A main computer's library with the two changes that carry no version: a
/// link switched off and the description of a file.
fn host_with_changes() -> (tempfile::TempDir, Store, [IntranetMutation; 2]) {
    let (dir, mut store) = local();
    let one = store
        .import_capture(&capture("SEFAZ-PRO-2026/00001", "Um."))
        .unwrap()
        .document_id;
    let other = store
        .import_capture(&capture("SEFAZ-PRO-2026/00002", "Outro."))
        .unwrap()
        .document_id;
    store
        .add_document_link(one, other, "relacionado", "base")
        .unwrap();
    let link = store.document_links(one).unwrap()[0].id;
    let file = store
        .add_attachment(Owner::Document(one), "a.pdf", "antes", b"%PDF-1.4 a")
        .unwrap();
    let changes = [
        IntranetMutation::SetLinkActive {
            id: link,
            active: false,
        },
        IntranetMutation::UpdateAttachment {
            id: file,
            description: "depois".into(),
        },
    ];
    (dir, store, changes)
}

#[test]
fn f5b_host_crash_before_commit_is_not_applied() {
    let (dir, mut store, changes) = host_with_changes();
    let db = dir.path().join("acervo.sqlite3");
    for mutation in &changes {
        let uid = uuid::Uuid::new_v4().simple().to_string();
        let before = count(&store, EVENTS);
        hooks::FAIL_BEFORE_COMMIT.arm(&db);
        let first = send(&mut store, change(&uid, mutation));
        assert!(!hooks::FAIL_BEFORE_COMMIT.disarm(&db), "{mutation:?}: fell");
        assert_eq!(count(&store, EVENTS), before, "{mutation:?}: nothing kept");
        assert!(first.is_err(), "{mutation:?}: {first:?}");
        assert!(
            matches!(asked(&mut store, &uid), RpcResponse::NotApplied),
            "{mutation:?}"
        );
        for _ in 0..2 {
            let sent = send(&mut store, change(&uid, mutation)).unwrap();
            assert!(matches!(sent, RpcResponse::Mutated { .. }), "{sent:?}");
            assert_eq!(count(&store, EVENTS), before + 1, "{mutation:?}: once");
        }
    }
}

#[test]
fn f5b_host_crash_after_commit_before_reply_is_already_applied() {
    let (dir, mut store, changes) = host_with_changes();
    let db = dir.path().join("acervo.sqlite3");
    for mutation in &changes {
        let uid = uuid::Uuid::new_v4().simple().to_string();
        let before = count(&store, EVENTS);
        hooks::FAIL_AFTER_COMMIT.arm(&db);
        let first = send(&mut store, change(&uid, mutation));
        assert!(!hooks::FAIL_AFTER_COMMIT.disarm(&db), "{mutation:?}: fell");
        assert!(first.is_err(), "{mutation:?}: {first:?}");
        assert_eq!(count(&store, EVENTS), before + 1);
        let known = asked(&mut store, &uid);
        assert!(
            matches!(
                known,
                RpcResponse::Mutated { .. } | RpcResponse::AlreadyApplied { .. }
            ),
            "{mutation:?}: {known:?}"
        );
        send(&mut store, change(&uid, mutation)).unwrap();
        assert_eq!(count(&store, EVENTS), before + 1, "{mutation:?}: once");
    }
}

/// A refusal of the change itself keeps nothing and is not "applied".
#[test]
fn f5b_host_refusal_keeps_nothing() {
    let (_dir, mut store, _) = host_with_changes();
    let uid = uuid::Uuid::new_v4().simple().to_string();
    let before = count(&store, EVENTS);
    let missing = IntranetMutation::UpdateAttachment {
        id: 9999,
        description: "x".into(),
    };
    send(&mut store, change(&uid, &missing)).unwrap_err();
    assert!(matches!(asked(&mut store, &uid), RpcResponse::NotApplied));
    assert_eq!(count(&store, EVENTS), before);
}

/// A change whose effect committed on a Ponte 0.53 main computer without its
/// receipt (the pending durable log) is completed, never executed again.
#[test]
fn f5b_pending_carry_log_from_0_53_completed() {
    let mut t = Team::new();
    t.offline();
    let number = "SEFAZ-PRO-2026/00903";
    let x = t
        .client
        .import_capture(&capture(number, "Criado sem conexão."))
        .unwrap()
        .document_id;
    t.client.save_note(x, "Nota em X").unwrap();
    applied_by_an_older_host(&mut t);
    t.online();
    t.client.sync_from_host(false).unwrap();
    t.client.sync_from_host(false).unwrap();
    let on_host: Vec<i64> = t
        .host
        .list_documents("")
        .unwrap()
        .into_iter()
        .filter(|d| d.document_number == number)
        .map(|d| d.id)
        .collect();
    assert_eq!(on_host.len(), 1, "applied once");
    assert_eq!(t.host.load_document(on_host[0]).unwrap().note, "Nota em X");
    assert_eq!(count(&t.host, "SELECT count(*) FROM carry_log"), 0);
    assert_eq!(t.cards(), 0, "{:?}", t.client.list_sync_conflicts());
}

// ------------------------------------------------------ o e-mail --

#[test]
fn f5b_mail_with_attachments_one_commit() {
    for folder in [false, true] {
        let dir;
        let mut store;
        let mut peer = None;
        if folder {
            let (d, _path, a, b) = two();
            (dir, store, peer) = (d, a, Some(b));
        } else {
            (dir, store) = local();
        }
        let events = count(&store, EVENTS);
        let documents = count(&store, "SELECT count(*) FROM documents");
        let queued = store.list_offline_outbox().unwrap().len();
        hooks::FAIL_MAIL_FILE.with(|h| h.set(3));
        let failed = store.import_eml_bytes(&three());
        assert_eq!(hooks::FAIL_MAIL_FILE.with(|h| h.replace(0)), 0, "{folder}");
        assert_eq!(
            count(&store, "SELECT count(*) FROM documents"),
            documents,
            "{folder}: nothing of the message stays"
        );
        assert!(failed.is_err(), "{folder}: {failed:?}");
        assert_eq!(count(&store, "SELECT count(*) FROM attachments"), 0);
        assert_eq!(count(&store, EVENTS), events, "{folder}");
        assert_eq!(store.list_offline_outbox().unwrap().len(), queued);
        assert!(receipts(&store).is_empty(), "{folder}");

        let done = store.import_eml_bytes(&three()).unwrap();
        assert_eq!(done.attachments_added, 3, "{folder}");
        assert_manifest(&store, &three());
        if let Some(mut other) = peer {
            assert_eq!(store.list_offline_outbox().unwrap().len(), queued + 4);
            fsync(&mut store);
            fsync(&mut other);
            let all = mails(&other);
            assert_eq!(all.len(), 1);
            assert_eq!(files(&other, all[0].0), ["a.pdf", "b.pdf", "c.pdf"]);
            assert!(cards(&other).is_empty(), "{:?}", reasons(&other));
        }
        drop(dir);
    }
}

#[test]
fn f5b_legacy_partial_mail_completed_only_with_proof() {
    let (_dir, mut store) = local();
    let id = store
        .import_capture(&legacy_capture(&three(), false, true))
        .unwrap()
        .document_id;
    let first = &parse(&three()).unwrap().attachments[0].data;
    store
        .add_attachment(
            Owner::Document(id),
            "a.pdf",
            "Anexo do e-mail (application/pdf)",
            first,
        )
        .unwrap();
    store.import_eml_bytes(&three()).unwrap_err();
    assert_eq!(files(&store, id), ["a.pdf"], "no proof, no file");
    assert!(receipts(&store).is_empty());
    let card = question(&store);
    store
        .resolve_sync_conflict(card.id, ConflictResolution::Merge)
        .unwrap();
    assert_eq!(files(&store, id), ["a.pdf", "b.pdf", "c.pdf"]);
    assert_manifest(&store, &three());
}

/// With the source proved, each missing file is completed, whatever the
/// record already has and whatever its receipt says.
#[test]
fn f5b_proved_mail_completes_each_missing_file() {
    let (_dir, mut store) = local();
    let id = store
        .import_eml_bytes(&three())
        .unwrap()
        .receipt
        .document_id;
    assert_manifest(&store, &three());
    let gone = store
        .list_attachments(Owner::Document(id))
        .unwrap()
        .into_iter()
        .find(|a| a.name == "b.pdf")
        .unwrap();
    store
        .conn
        .execute("DELETE FROM attachments WHERE id=?1", [gone.id])
        .unwrap();
    // A receipt of the old form, listing only what was there.
    store
        .conn
        .execute("UPDATE import_receipts SET manifest='[]'", [])
        .unwrap();
    let again = store.import_eml_bytes(&three()).unwrap();
    assert!(again.already_imported);
    assert_eq!(again.attachments_added, 1);
    assert_eq!(files(&store, id), ["a.pdf", "b.pdf", "c.pdf"]);
    assert_manifest(&store, &three());
}

/// A file the library never takes does not hold the message back, and no
/// receipt calls that record complete.
#[test]
fn f5b_refused_file_does_not_block_the_message() {
    let (_dir, mut store) = local();
    let bytes = eml("Texto comum", "um", &[("a.pdf", "anexo a"), ("x.exe", "x")]);
    let done = store.import_eml_bytes(&bytes).unwrap();
    assert_eq!(done.attachments_added, 1);
    assert_eq!(done.attachments_skipped.len(), 1);
    assert_eq!(mails(&store).len(), 1);
    assert!(receipts(&store).is_empty(), "{:?}", receipts(&store));
}

fn id_of(store: &Store, record: i64, name: &str) -> i64 {
    store
        .list_attachments(Owner::Document(record))
        .unwrap()
        .into_iter()
        .find(|a| a.name == name)
        .unwrap()
        .id
}

/// What the receipt of the import lists, the person deleted for good: it does
/// not come back, and the import says so. A file the receipt does not list,
/// or any file of a new record, goes in.
#[test]
fn f5b_deleted_for_good_never_comes_back() {
    let (_dir, mut store) = local();
    let id = store
        .import_eml_bytes(&three())
        .unwrap()
        .receipt
        .document_id;
    store.delete_attachment(id_of(&store, id, "b.pdf")).unwrap();
    for _ in 0..2 {
        let again = store.import_eml_bytes(&three()).unwrap();
        assert_eq!(again.attachments_added, 0);
        assert_eq!(files(&store, id), ["a.pdf", "c.pdf"]);
        assert!(
            again.notes.iter().any(|n| n.contains("b.pdf")),
            "{:?}",
            again.notes
        );
        assert_manifest(&store, &three());
    }
    // A receipt that never listed it holds nothing back.
    let listed: Vec<String> = shas(&three())
        .into_iter()
        .filter(|s| {
            *s != format!(
                "{:x}",
                Sha256::digest(&parse(&three()).unwrap().attachments[1].data)
            )
        })
        .collect();
    store
        .conn
        .execute(
            "UPDATE import_receipts SET manifest=?1",
            [serde_json::json!({"v": 2, "anexos": listed}).to_string()],
        )
        .unwrap();
    assert_eq!(
        store.import_eml_bytes(&three()).unwrap().attachments_added,
        1
    );
    // The whole record deleted for good: the message imported again is a new
    // record, with every file.
    store.delete_document(id).unwrap();
    let new = store.import_eml_bytes(&three()).unwrap();
    assert_eq!(new.attachments_added, 3, "{:?}", new.notes);
}

/// A card resolved in two goes: the receipt lists every file of the message,
/// not only those left for the second.
#[test]
fn f5b_card_receipt_lists_every_file() {
    let (_dir, mut store) = local();
    let id = store
        .import_capture(&legacy_capture(&three(), false, true))
        .unwrap()
        .document_id;
    for n in 1..crate::attachments::MAX_PER_OWNER {
        store
            .add_attachment(
                Owner::Document(id),
                &format!("x{n}.txt"),
                "",
                format!("arquivo {n}").as_bytes(),
            )
            .unwrap();
    }
    store.import_eml_bytes(&three()).unwrap_err();
    store
        .resolve_sync_conflict(question(&store).id, ConflictResolution::Merge)
        .unwrap();
    assert!(receipts(&store).is_empty(), "two files wait in the card");
    for n in 1..3 {
        let spare = id_of(&store, id, &format!("x{n}.txt"));
        store.delete_attachment(spare).unwrap();
    }
    store
        .resolve_sync_conflict(question(&store).id, ConflictResolution::Merge)
        .unwrap();
    assert!(cards(&store).is_empty(), "{:?}", reasons(&store));
    assert_manifest(&store, &three());
}

/// In the shared folder, where changes always wait, the card writes the
/// receipt too; a connected computer with files still to send writes none.
#[test]
fn f5b_receipt_only_where_the_files_are_known_to_be_there() {
    let (_dir, _path, mut a, _b) = two();
    a.import_capture(&legacy_capture(&three(), false, true))
        .unwrap();
    a.import_eml_bytes(&three()).unwrap_err();
    a.resolve_sync_conflict(question(&a).id, ConflictResolution::Merge)
        .unwrap();
    assert_manifest(&a, &three());

    let mut t = Team::new();
    t.offline();
    t.client.import_eml_bytes(&three()).unwrap();
    assert!(receipts(&t.client).is_empty(), "{:?}", receipts(&t.client));
}

/// The database undid the transaction under the import: nothing is written
/// after it, the receipt least of all.
#[test]
fn f5b_lost_transaction_writes_no_receipt() {
    let (_dir, mut store) = local();
    hooks::LOSE_MAIL_TX.with(|h| h.set(true));
    store
        .import_eml_bytes(&eml("Texto comum", "um", &[]))
        .unwrap_err();
    assert!(receipts(&store).is_empty(), "{:?}", receipts(&store));
    assert!(mails(&store).is_empty());
}

/// A proved message on a record with no room: what does not fit is said, the
/// rest of the import stands and no receipt calls the record complete.
#[test]
fn f5b_full_record_says_what_did_not_fit() {
    let (_dir, mut store) = local();
    let id = store
        .import_eml_bytes(&three())
        .unwrap()
        .receipt
        .document_id;
    let gone = store
        .list_attachments(Owner::Document(id))
        .unwrap()
        .into_iter()
        .find(|a| a.name == "b.pdf")
        .unwrap();
    store
        .conn
        .execute("DELETE FROM attachments WHERE id=?1", [gone.id])
        .unwrap();
    for n in 2..crate::attachments::MAX_PER_OWNER {
        store
            .add_attachment(
                Owner::Document(id),
                &format!("x{n}.txt"),
                "",
                format!("arquivo {n}").as_bytes(),
            )
            .unwrap();
    }
    store
        .conn
        .execute("DELETE FROM import_receipts", [])
        .unwrap();
    let again = store.import_eml_bytes(&three()).unwrap();
    assert_eq!(again.attachments_added, 0);
    assert_eq!(again.attachments_skipped.len(), 1);
    assert!(receipts(&store).is_empty(), "{:?}", receipts(&store));
}

/// In the folder each file is its own entry: one refused at the replay
/// becomes a card with its bytes, and the record and the others go in.
#[test]
fn f5b_folder_replay_one_attachment_refused_card_keeps_bytes() {
    let (_dir, _path, mut a, mut b) = two();
    let id = b.import_eml_bytes(&three()).unwrap().receipt.document_id;
    let gone = b
        .list_attachments(Owner::Document(id))
        .unwrap()
        .into_iter()
        .find(|x| x.name == "c.pdf")
        .unwrap();
    b.conn
        .execute("DELETE FROM attachments WHERE id=?1", [gone.id])
        .unwrap();
    b.conn
        .execute(
            "DELETE FROM offline_outbox WHERE id=(SELECT max(id) FROM offline_outbox)",
            [],
        )
        .unwrap();
    for n in 2..crate::attachments::MAX_PER_OWNER {
        b.add_attachment(
            Owner::Document(id),
            &format!("x{n}.txt"),
            "",
            format!("arquivo {n}").as_bytes(),
        )
        .unwrap();
    }
    fsync(&mut b);
    a.import_eml_bytes(&three()).unwrap();
    fsync(&mut a);
    let all = mails(&a);
    assert_eq!(all.len(), 1, "{all:?}");
    assert!(files(&a, all[0].0).contains(&"a.pdf".to_owned()));
    let kept = cards(&a);
    assert_eq!(kept.len(), 1, "{:?}", reasons(&a));
    match &kept[0].mutation {
        IntranetMutation::AddAttachment {
            name, data_base64, ..
        } => {
            assert_eq!(name, "c.pdf");
            let data = STANDARD.decode(data_base64).unwrap();
            assert_eq!(data, parse(&three()).unwrap().attachments[2].data);
        }
        other => panic!("{other:?}"),
    }
}
