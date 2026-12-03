//! F5a: o pedido de um e-mail (repetição), a fonte (resumo do MIME
//! inteiro) e o registro separados, com um só resolvedor de chaves nos três
//! executores, a pergunta "Mesmo e-mail?" na transição e os apelidos que
//! viajam. Só testes.

use super::*;
use crate::attachments::Owner;
use crate::f3a2_tests::{fsync, two, Team};
use crate::intranet::{ConflictResolution, SyncConflict};
use crate::model::Capture;
use crate::storage::Store;

const MID: &str = "f5a-1@exemplo.org";
const QUESTION: &str = "mesmo identificador de e-mail (Message-ID) e o mesmo texto";

/// A message with the Message-ID [`MID`]: a plain and an HTML rendering of
/// one text, and files.
fn eml(text: &str, html: &str, files: &[(&str, &str)]) -> Vec<u8> {
    let mut out = format!(
        "From: servidor.a@exemplo.org\r\nTo: servidor.b@exemplo.org\r\nSubject: Pedido de ORG-X\r\nDate: Tue, 3 Nov 2026 14:05:00 -0300\r\nMessage-ID: <{MID}>\r\nContent-Type: multipart/mixed; boundary=m\r\n\r\n--m\r\nContent-Type: multipart/alternative; boundary=a\r\n\r\n--a\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n{text}\r\n--a\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<p>{html}</p>\r\n--a--\r\n"
    );
    for (name, content) in files {
        out.push_str(&format!(
            "--m\r\nContent-Type: application/pdf\r\nContent-Disposition: attachment; filename=\"{name}\"\r\n\r\n%PDF-1.4 {content}\r\n"
        ));
    }
    out.push_str("--m--\r\n");
    out.into_bytes()
}

fn m1() -> Vec<u8> {
    eml("Texto comum", "um", &[("a.pdf", "anexo a")])
}
fn m2() -> Vec<u8> {
    eml(
        "Texto comum",
        "dois",
        &[("a.pdf", "anexo a"), ("b.pdf", "anexo b")],
    )
}

/// What a Ponte 0.53 sent to the library for a message: the request from the
/// Message-ID (or, for a second content, from the content), no digest of the
/// MIME; before 0.22 not even the digest of the text.
fn legacy_capture(bytes: &[u8], content_key: bool, with_digest: bool) -> Capture {
    let parsed = parse(bytes).unwrap();
    let (text, _) = record_text(&parsed);
    let digest = content_digest(&text, &parsed.attachments);
    let request = if content_key {
        request_id_for_content(&parsed.message_id, &digest)
    } else {
        request_id_for_message_id(&parsed.message_id)
    };
    let mut extra = BTreeMap::new();
    extra.insert("mail_message_id".to_owned(), parsed.message_id.clone());
    extra.insert("mail_from".to_owned(), parsed.from.clone());
    extra.insert("imported_from".to_owned(), "arquivo .eml".to_owned());
    if with_digest {
        extra.insert("mail_digest".to_owned(), digest);
    }
    ManualFields {
        kind: "email".into(),
        title: parsed.subject.clone(),
        origin: parsed.from.clone(),
        document_date: parsed.date.clone(),
        text,
    }
    .capture_with(MANUAL_PENDING, "Teste", request, extra)
}

fn legacy_import(store: &mut Store, bytes: &[u8], content_key: bool, with_digest: bool) -> i64 {
    let capture = legacy_capture(bytes, content_key, with_digest);
    let id = store.import_capture(&capture).unwrap().document_id;
    for file in parse(bytes).unwrap().attachments {
        let description = format!("Anexo do e-mail ({})", file.mime);
        store
            .add_attachment(Owner::Document(id), &file.name, &description, &file.data)
            .unwrap();
    }
    id
}

fn local() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("acervo.sqlite3")).unwrap();
    (dir, store)
}

/// The e-mail records, by number.
fn mails(store: &Store) -> Vec<(i64, String)> {
    let mut out: Vec<(i64, String)> = store
        .list_documents("")
        .unwrap()
        .into_iter()
        .filter(|d| d.document_number.starts_with("EMAIL-"))
        .map(|d| (d.id, d.title))
        .collect();
    out.sort();
    out
}
fn files(store: &Store, id: i64) -> Vec<String> {
    let mut out: Vec<String> = store
        .list_attachments(Owner::Document(id))
        .unwrap()
        .into_iter()
        .map(|a| a.name)
        .collect();
    out.sort();
    out
}
fn cards(store: &Store) -> Vec<SyncConflict> {
    store.list_sync_conflicts().unwrap()
}
fn reasons(store: &Store) -> Vec<String> {
    cards(store).into_iter().map(|c| c.reason).collect()
}
fn question(store: &Store) -> SyncConflict {
    let all = cards(store);
    assert_eq!(all.len(), 1, "{:?}", reasons(store));
    assert!(all[0].reason.contains(QUESTION), "{}", all[0].reason);
    all[0].clone()
}
fn meta(store: &Store, id: i64, key: &str) -> Option<String> {
    store
        .load_document(id)
        .unwrap()
        .capture
        .metadata
        .get(key)
        .cloned()
}

#[test]
fn f5a_same_message_two_devices_one_record() {
    let (_dir, _path, mut a, mut b) = two();
    a.import_eml_bytes(&m2()).unwrap();
    fsync(&mut a);
    let source = MailSource::Account {
        name: "Conta B".into(),
        address: "servidor.b@exemplo.org".into(),
    };
    b.import_mail_bytes(&m2(), &source).unwrap();
    fsync(&mut b);
    fsync(&mut a);
    for store in [&a, &b] {
        let all = mails(store);
        assert_eq!(all.len(), 1, "{all:?}");
        assert_eq!(files(store, all[0].0), ["a.pdf", "b.pdf"]);
        assert!(cards(store).is_empty(), "{:?}", reasons(store));
    }
}

#[test]
fn f5a_html_alternative_differs_same_text() {
    let (_dir, _path, mut a, mut b) = two();
    let one = eml("Texto comum", "um", &[]);
    let two_ = eml("Texto comum", "dois", &[]);
    a.import_eml_bytes(&one).unwrap();
    fsync(&mut a);
    b.import_eml_bytes(&two_).unwrap();
    fsync(&mut b);
    fsync(&mut a);
    for store in [&a, &b] {
        assert_eq!(mails(store).len(), 2, "{:?}", mails(store));
        assert!(cards(store).is_empty(), "{:?}", reasons(store));
    }
    // Each one again is recognized as itself.
    for bytes in [&one, &two_] {
        assert!(a.import_eml_bytes(bytes).unwrap().already_imported);
    }
    assert_eq!(mails(&a).len(), 2);
}

#[test]
fn f5a_legacy_digest_equal_is_a_question_not_a_join() {
    for choice in [
        ConflictResolution::Merge,
        ConflictResolution::KeepLocal,
        ConflictResolution::KeepHost,
    ] {
        let (_dir, mut store) = local();
        let old = legacy_import(&mut store, &m1(), false, true);
        // The same text and the same files, another HTML: for the old digest
        // the very same message.
        let other = eml("Texto comum", "dois", &[("a.pdf", "anexo a")]);
        let asked = store.import_eml_bytes(&other).unwrap_err().to_string();
        assert!(asked.contains(QUESTION), "{choice:?}: {asked}");
        assert_eq!(mails(&store).len(), 1, "{choice:?}");
        assert_eq!(files(&store, old), ["a.pdf"], "{choice:?}");
        let card = question(&store);
        // Asked once, however often the message is imported.
        store.import_eml_bytes(&other).unwrap_err();
        assert_eq!(question(&store).id, card.id);

        store.resolve_sync_conflict(card.id, choice).unwrap();
        assert!(cards(&store).is_empty(), "{:?}", reasons(&store));
        assert!(store.resolve_sync_conflict(card.id, choice).is_err());
        match choice {
            ConflictResolution::Merge => {
                assert_eq!(mails(&store).len(), 1);
                let again = store.import_eml_bytes(&other).unwrap();
                assert!(again.already_imported);
                assert_eq!(again.receipt.document_id, old);
                assert_eq!(again.attachments_added, 0);
            }
            ConflictResolution::KeepLocal => {
                assert_eq!(mails(&store).len(), 2);
                let again = store.import_eml_bytes(&other).unwrap();
                assert!(again.already_imported);
                assert_ne!(again.receipt.document_id, old);
                assert_eq!(files(&store, again.receipt.document_id), ["a.pdf"]);
            }
            ConflictResolution::KeepHost => assert_eq!(mails(&store).len(), 1),
        }
        assert_eq!(files(&store, old), ["a.pdf"], "{choice:?}");
        assert!(cards(&store).is_empty(), "{:?}", reasons(&store));
    }
}

#[test]
fn f5a_confirmed_same_mail_completes_the_missing_files() {
    let (_dir, mut store) = local();
    // A record whose second file never arrived.
    let capture = legacy_capture(&m2(), false, true);
    let old = store.import_capture(&capture).unwrap().document_id;
    let a = &parse(&m2()).unwrap().attachments[0];
    store
        .add_attachment(Owner::Document(old), &a.name, "Anexo", &a.data)
        .unwrap();
    store.import_eml_bytes(&m2()).unwrap_err();
    assert_eq!(files(&store, old), ["a.pdf"]);
    let card = question(&store);
    store
        .resolve_sync_conflict(card.id, ConflictResolution::Merge)
        .unwrap();
    assert_eq!(files(&store, old), ["a.pdf", "b.pdf"]);
    assert_eq!(mails(&store).len(), 1);
}

#[test]
fn f5a_pre_digest_record_never_gets_other_bytes() {
    let (_dir, mut store) = local();
    let old = legacy_import(&mut store, &m1(), false, false);
    // The same names, other bytes: the same text as the old rule saw it.
    let other = eml("Texto comum", "um", &[("a.pdf", "outros bytes")]);
    let outcome = store.import_eml_bytes(&other);
    assert_eq!(files(&store, old), ["a.pdf"], "nothing is added");
    assert!(outcome.is_err());
    question(&store);
}

#[test]
fn f5a_content_derived_legacy_key_is_found() {
    let (_dir, mut store) = local();
    legacy_import(&mut store, &m1(), false, true);
    // The second message of the old rule: another text, under the request
    // derived from its content.
    let second = eml("Outro texto", "um", &[]);
    let old = legacy_import(&mut store, &second, true, true);
    let number = store.load_document(old).unwrap().capture.document_number;
    store.import_eml_bytes(&second).unwrap_err();
    assert_eq!(mails(&store).len(), 2);
    let card = question(&store);
    assert!(card.reason.contains(&number), "{}", card.reason);
}

/// The record of a 0.53 in the copy and the creation of a 0.54 in a queue,
/// and the mirror: one record and one question, on the second to arrive.
#[test]
fn f5a_both_orders_same_result() {
    for old_first in [true, false] {
        let (_dir, _path, mut a, mut b) = two();
        legacy_import(&mut a, &m1(), false, true);
        // Another HTML: for the old digest of the text and of the files, the
        // very same message.
        let same_names = eml("Texto comum", "dois", &[("a.pdf", "anexo a")]);
        b.import_eml_bytes(&same_names).unwrap();
        let (first, second) = if old_first {
            (&mut a, &mut b)
        } else {
            (&mut b, &mut a)
        };
        fsync(first);
        fsync(second);
        fsync(first);
        for store in [&*first, &*second] {
            let all = mails(store);
            assert_eq!(all.len(), 1, "{old_first}: {all:?} {:?}", reasons(store));
            assert_eq!(files(store, all[0].0), ["a.pdf"], "{old_first}");
        }
        assert!(cards(first).is_empty(), "{old_first}: {:?}", reasons(first));
        let card = question(second);
        // "É a mesma" travels: neither side asks again.
        second
            .resolve_sync_conflict(card.id, ConflictResolution::Merge)
            .unwrap();
        fsync(second);
        fsync(first);
        for store in [&*first, &*second] {
            assert_eq!(mails(store).len(), 1, "{old_first}");
            assert!(cards(store).is_empty(), "{old_first}: {:?}", reasons(store));
        }
        let again = first.import_eml_bytes(&same_names).unwrap();
        assert!(again.already_imported, "{old_first}");
    }
}

/// The question made by a replay carries the files of the message, and its
/// confirmation (with them) travels.
#[test]
fn f5a_question_of_a_replay_keeps_the_files_in_one_card() {
    let (_dir, _path, mut a, mut b) = two();
    let capture = legacy_capture(&m2(), false, true);
    a.import_capture(&capture).unwrap();
    fsync(&mut a);
    b.import_eml_bytes(&m2()).unwrap();
    fsync(&mut b);
    let card = question(&b);
    assert_eq!(files(&b, mails(&b)[0].0), Vec::<String>::new());
    b.resolve_sync_conflict(card.id, ConflictResolution::Merge)
        .unwrap();
    fsync(&mut b);
    fsync(&mut a);
    for store in [&a, &b] {
        let all = mails(store);
        assert_eq!(all.len(), 1);
        assert_eq!(files(store, all[0].0), ["a.pdf", "b.pdf"]);
        assert!(cards(store).is_empty(), "{:?}", reasons(store));
    }
}

#[test]
fn f5a_alias_travels_with_creation() {
    let (_dir, _path, mut a, mut b) = two();
    a.import_eml_bytes(&m1()).unwrap();
    fsync(&mut a);
    fsync(&mut b);
    let parsed = parse(&m1()).unwrap();
    let (text, _) = record_text(&parsed);
    let keys = [
        request_id_for_message_id(MID),
        request_id_for_content(MID, &content_digest(&text, &parsed.attachments)),
    ];
    for (who, store) in [("A", &a), ("B", &b)] {
        let id = mails(store)[0].0;
        for key in &keys {
            assert_eq!(
                store.document_of_request_row(key),
                Some(id),
                "{who}: the legacy key {key}"
            );
        }
        assert!(store.mail_already_imported(MID).unwrap().is_some(), "{who}");
    }
}

impl Store {
    fn document_of_request_row(&self, request: &str) -> Option<i64> {
        self.conn
            .query_row(
                "SELECT document_id FROM requests WHERE request_id=?1",
                [request],
                |r| r.get(0),
            )
            .ok()
    }
}

#[test]
fn f5a_digest_framing_no_collision() {
    let (_dir, mut store) = local();
    let message = |first: &str, second: &str| {
        format!(
            "From: servidor.a@exemplo.org\r\nSubject: Partes\r\nMessage-ID: <{MID}>\r\nContent-Type: multipart/mixed; boundary=m\r\n\r\n--m\r\nContent-Type: text/plain\r\n\r\n{first}\r\n--m\r\nContent-Type: text/plain\r\n\r\n{second}\r\n--m--\r\n"
        )
        .into_bytes()
    };
    let one = store.import_eml_bytes(&message("ab", "c")).unwrap();
    let two_ = store.import_eml_bytes(&message("a", "bc")).unwrap();
    assert_ne!(one.receipt.document_id, two_.receipt.document_id);
    let digest = |id| meta(&store, id, "mail_mime_digest").expect("the digest of the MIME");
    assert_ne!(
        digest(one.receipt.document_id),
        digest(two_.receipt.document_id)
    );
    // The same message with the line ends of a file saved elsewhere.
    let unix = String::from_utf8(message("ab", "c"))
        .unwrap()
        .replace("\r\n", "\n")
        .into_bytes();
    let again = store.import_eml_bytes(&unix).unwrap();
    assert!(again.already_imported);
}

/// A's record lost one file before it was ever sent; B imports the same
/// message from a mailbox.
#[test]
fn f5a_equal_mime_digest_existing_record_prevails() {
    let (_dir, _path, mut a, mut b) = two();
    let first = a.import_eml_bytes(&m2()).unwrap();
    let id = first.receipt.document_id;
    drop_unsent_file(&a, "b.pdf");
    let mut fields = a.manual_fields_of(id);
    fields.title = "Título corrigido em A".into();
    a.update_manual_document(id, &fields).unwrap();
    fsync(&mut a);
    let source = MailSource::Account {
        name: "Conta B".into(),
        address: "servidor.b@exemplo.org".into(),
    };
    b.import_mail_bytes(&m2(), &source).unwrap();
    fsync(&mut b);
    fsync(&mut a);
    for (who, store) in [("A", &a), ("B", &b)] {
        let all = mails(store);
        assert_eq!(all.len(), 1, "{who}: {all:?}");
        assert_eq!(all[0].1, "Título corrigido em A", "{who}");
        assert_eq!(meta(store, all[0].0, "mail_account"), None, "{who}");
        assert_eq!(files(store, all[0].0), ["a.pdf", "b.pdf"], "{who}");
        assert!(cards(store).is_empty(), "{who}: {:?}", reasons(store));
    }
}

/// A file the person sent to the Lixeira is not brought back by the same
/// message arriving from another computer.
#[test]
fn f5a_join_never_brings_back_a_file_in_the_trash() {
    let (_dir, _path, mut a, mut b) = two();
    let id = a.import_eml_bytes(&m2()).unwrap().receipt.document_id;
    let gone = a
        .list_attachments(Owner::Document(id))
        .unwrap()
        .into_iter()
        .find(|x| x.name == "b.pdf")
        .unwrap();
    a.trash_item(crate::trash::Target {
        kind: crate::trash::Kind::Attachment,
        id: gone.id,
    })
    .unwrap();
    fsync(&mut a);
    b.import_eml_bytes(&m2()).unwrap();
    fsync(&mut b);
    fsync(&mut a);
    for (who, store) in [("A", &a), ("B", &b)] {
        let all = mails(store);
        assert_eq!(all.len(), 1, "{who}");
        assert_eq!(files(store, all[0].0), ["a.pdf"], "{who}");
        assert!(cards(store).is_empty(), "{who}: {:?}", reasons(store));
    }
}

/// A 0.53 client of a 0.54 main computer: the old digest alone never joins.
#[test]
fn f5a_older_client_never_joins_by_the_old_digest() {
    let (_dir, mut store) = local();
    let id = store.import_eml_bytes(&m1()).unwrap().receipt.document_id;
    let same_old = eml("Texto comum", "dois", &[("a.pdf", "anexo a")]);
    let refused = store
        .execute_mutation(
            "SERVIDOR-A",
            crate::intranet::IntranetMutation::ImportCapture {
                capture: legacy_capture(&same_old, false, true),
            },
        )
        .unwrap_err();
    assert!(refused.to_string().contains(QUESTION), "{refused}");
    assert_eq!(mails(&store), [(id, "Pedido de ORG-X".to_owned())]);
    // Another text: the old client's own rule, a record of its own.
    let different = eml("Outro texto", "um", &[]);
    legacy_import(&mut store, &different, true, true);
    assert_eq!(mails(&store).len(), 2);
}

#[test]
fn f5a_team_question_and_confirmation_reach_the_main_computer() {
    for offline in [false, true] {
        let mut t = Team::new();
        let capture = legacy_capture(&m2(), false, true);
        let old = t.host.import_capture(&capture).unwrap().document_id;
        if offline {
            // The client does not know the record yet.
            t.offline();
            t.client.import_eml_bytes(&m2()).unwrap();
            t.online();
            t.client.sync_from_host(false).unwrap();
        } else {
            t.client.sync_from_host(true).unwrap();
            t.client.import_eml_bytes(&m2()).unwrap_err();
        }
        assert!(t.client.list_offline_outbox().unwrap().is_empty());
        let card = question(&t.client);
        assert_eq!(mails(&t.host).len(), 1, "{offline}");
        assert!(files(&t.host, old).is_empty(), "{offline}");
        t.client
            .resolve_sync_conflict(card.id, ConflictResolution::Merge)
            .unwrap();
        t.client.sync_from_host(false).unwrap();
        assert_eq!(files(&t.host, old), ["a.pdf", "b.pdf"], "{offline}");
        assert_eq!(mails(&t.host).len(), 1, "{offline}");
        assert!(
            cards(&t.client).is_empty(),
            "{offline}: {:?}",
            reasons(&t.client)
        );
        let again = t.client.import_eml_bytes(&m2()).unwrap();
        assert!(again.already_imported, "{offline}");
    }
}

/// Removes a file from a record and from the queue, as one that could not be
/// attached.
fn drop_unsent_file(store: &Store, name: &str) {
    let queued = store.list_offline_outbox().unwrap();
    let entry = queued
        .iter()
        .find(|e| {
            matches!(&e.mutation, crate::intranet::IntranetMutation::AddAttachment { name: n, .. } if n == name)
        })
        .expect("the file is queued");
    store
        .conn
        .execute("DELETE FROM offline_outbox WHERE id=?1", [entry.id])
        .unwrap();
    let id = entry
        .created
        .iter()
        .find(|c| c.kind == crate::idmap::IdKind::Attachment)
        .unwrap()
        .id;
    assert_eq!(
        store
            .conn
            .execute("DELETE FROM attachments WHERE id=?1", [id])
            .unwrap(),
        1
    );
}

impl Store {
    fn manual_fields_of(&self, id: i64) -> ManualFields {
        let capture = self.load_document(id).unwrap().capture;
        ManualFields {
            kind: "email".into(),
            title: capture.title.clone(),
            origin: capture.metadata.get("origin").cloned().unwrap_or_default(),
            document_date: capture
                .metadata
                .get("document_date")
                .cloned()
                .unwrap_or_default(),
            text: capture.text.clone(),
        }
    }
}
