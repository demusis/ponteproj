//! Third re-check of F3.3 and F3.4 (`ponte-onda2/revisao-f3-3-f3-4.md`,
//! "Reconferência 2"): R5 to R8, under the rule that a retired source is
//! inert (adendo §12, rule 16a). Each test says on which commit it was red.
#![allow(clippy::all)]

use crate::attachments::Owner;
use crate::evidence::Source;
use crate::f33_review_tests::{with, HostKinds, V52};
use crate::f34_recheck_tests::{attachment_source, cards, purge_attachment};
use crate::f3a2_tests::{fsync, two, Team};
use crate::storage::Store;

const B_NUMBER: &str = "TESTE-OFI-2026/00077";

fn doc_numbered(store: &Store, number: &str) -> i64 {
    store
        .list_documents("")
        .unwrap()
        .into_iter()
        .find(|d| d.document_number == number)
        .unwrap_or_else(|| panic!("o registro {number}"))
        .id
}

/// The record that is not the one numbered `B_NUMBER` (the sample one).
fn doc_a(store: &Store) -> i64 {
    store
        .list_documents("")
        .unwrap()
        .into_iter()
        .find(|d| d.document_number != B_NUMBER)
        .unwrap()
        .id
}

fn cap_of(store: &Store, doc: i64) -> i64 {
    store.load_document(doc).unwrap().summary.latest_capture_id
}

fn b_capture() -> crate::model::Capture {
    crate::f3a2_tests::capture(B_NUMBER, "Texto do registro B")
}

/// The stored versions of the record `doc` by text: source ids and the
/// numbers they carry.
fn stored(store: &Store, doc: i64) -> Vec<(String, Vec<(String, i64, i64)>)> {
    let mut out: Vec<_> = store
        .load_document(doc)
        .unwrap()
        .drafts
        .into_iter()
        .map(|d| {
            (
                d.body,
                d.materials
                    .into_iter()
                    .map(|s| (s.id, s.document_id, s.capture_id))
                    .collect(),
            )
        })
        .collect();
    out.sort();
    out
}

fn has_version(store: &Store, doc: i64, body: &str, retired: &str) -> bool {
    stored(store, doc)
        .iter()
        .any(|(b, s)| b == body && s.iter().map(|x| x.0.as_str()).eq([retired]))
}

// ----------------------------------------------------------------- R5 -----

/// R5: a draft on record A whose source is an attachment of record B, the
/// attachment purged, the folders exchanged. The retired source must not
/// keep B's numbers (they would be live proof sites, and a reader could
/// take them for the origin), nor be presented as A's: it carries the
/// numbers of the record that holds it as filler, which only satisfy
/// `validate`. Red on `a692589`: the adoption keeps B's document and capture.
#[test]
fn r5_a_retired_source_of_another_record_carries_the_filler_of_the_record() {
    let (_dir, _path, mut a, mut b) = two();
    let a_doc = doc_a(&a);
    let b_doc = a.import_capture(&b_capture()).unwrap().document_id;
    for _ in 0..2 {
        fsync(&mut a);
        fsync(&mut b);
    }
    let att = a
        .add_attachment(Owner::Document(b_doc), "laudo.txt", "", b"Laudo")
        .unwrap();
    let dead = attachment_source(&a, b_doc, att);
    assert_eq!(dead.document_id, b_doc, "a fonte vem do registro B");
    a.save_draft_with_sources(
        a_doc,
        cap_of(&a, a_doc),
        "resposta",
        "Minuta v1",
        &[dead.clone()],
    )
    .unwrap();
    for _ in 0..2 {
        fsync(&mut a);
        fsync(&mut b);
    }
    purge_attachment(&mut a, att);
    for _ in 0..2 {
        fsync(&mut a);
        fsync(&mut b);
    }
    let retired = crate::mapper::retired_key(&dead.id);
    for (who, store) in [("A", &a), ("B", &b)] {
        let doc = doc_a(store);
        let cap = cap_of(store, doc);
        let v1 = stored(store, doc);
        let (_, sources) = v1.iter().find(|(body, _)| body == "Minuta v1").unwrap();
        assert_eq!(
            sources,
            &vec![(retired.clone(), doc, cap)],
            "{who}: o número é o enchimento do registro que guarda a fonte"
        );
    }
}

/// R5, guard: a retired source stored with the number 0 (or with any number
/// of another record) takes the filler of the record being saved, and no
/// reader takes it for the origin (`Source::origin`).
#[test]
fn r5_a_stored_retired_source_is_normalized_and_has_no_origin() {
    let (_dir, _path, mut a, _b) = two();
    let a_doc = doc_a(&a);
    let a_cap = cap_of(&a, a_doc);
    let retired = crate::mapper::retired_key("A1Hb89eba6c");
    for (document_id, capture_id) in [(0, 0), (9999, 9998)] {
        let source = Source {
            id: retired.clone(),
            document_id,
            capture_id,
            label: "Anexo do registro B".into(),
            file_id: Some(77),
            page: Some(3),
            method: "pdf".into(),
            text: "Texto do anexo".into(),
        };
        assert_eq!(source.origin(), None, "uma fonte retirada não tem origem");
        assert!(a.sources_stale(&[source.clone()]));
        a.save_draft_with_sources(a_doc, a_cap, "resposta", "Minuta", &[source])
            .unwrap_or_else(|e| panic!("{document_id}: {e}"));
        let saved = a.load_document(a_doc).unwrap().drafts[0].materials.clone();
        assert_eq!(
            (saved[0].document_id, saved[0].capture_id),
            (a_doc, a_cap),
            "enchimento"
        );
        assert_eq!((saved[0].file_id, saved[0].page), (None, None));
        assert_eq!(saved[0].method, "captura");
    }
    let live = Source {
        id: "C1".into(),
        document_id: a_doc,
        capture_id: a_cap,
        label: "Texto".into(),
        file_id: None,
        page: None,
        method: "captura".into(),
        text: "Texto".into(),
    };
    assert_eq!(live.origin(), Some((a_doc, a_cap)));
}

// ----------------------------------------------------------------- R6 -----

/// One cell of R6 on the shared folder. X has a draft on record A made from
/// an attachment of record B; the attachment is purged and the folders are
/// exchanged (the adoption retires the source); then Y (whose build maps
/// `y_kinds`) deletes record B for good while X, not yet exchanged, saves the
/// next version of the draft. The exchange must apply it on both: the retired
/// source can never be a card. Red on `a692589` (the retired source keeps B
/// as a live proof site).
fn folder_r6(y_kinds: Option<&[&'static str]>) {
    let (_dir, _path, mut x, mut y) = two();
    let a_doc = doc_a(&x);
    let b_doc = x.import_capture(&b_capture()).unwrap().document_id;
    let exchange = |x: &mut Store, y: &mut Store| {
        for _ in 0..2 {
            fsync(x);
            with(y_kinds, || fsync(y));
        }
    };
    exchange(&mut x, &mut y);
    let att = x
        .add_attachment(Owner::Document(b_doc), "laudo.txt", "", b"Laudo")
        .unwrap();
    let dead = attachment_source(&x, b_doc, att);
    let a_cap = cap_of(&x, a_doc);
    x.save_draft_with_sources(a_doc, a_cap, "resposta", "Minuta v1", &[dead.clone()])
        .unwrap();
    exchange(&mut x, &mut y);
    purge_attachment(&mut x, att);
    exchange(&mut x, &mut y);
    // Y deletes record B for good; X has not heard yet.
    with(y_kinds, || {
        let y_b = doc_numbered(&y, B_NUMBER);
        y.delete_document(y_b).unwrap();
    });
    let materials = x.load_document(a_doc).unwrap().drafts[0].materials.clone();
    x.save_draft_with_sources(a_doc, a_cap, "resposta", "Minuta v2", &materials)
        .unwrap_or_else(|e| panic!("a minuta é salva: {e}"));
    exchange(&mut x, &mut y);
    let retired = crate::mapper::retired_key(&dead.id);
    assert!(
        has_version(&x, a_doc, "Minuta v2", &retired),
        "X: {:?}",
        stored(&x, a_doc)
    );
    let y_a = doc_a(&y);
    assert!(
        has_version(&y, y_a, "Minuta v2", &retired),
        "Y: {:?}",
        stored(&y, y_a)
    );
    assert_eq!(cards(&x), Vec::<String>::new(), "X");
    assert_eq!(cards(&y), Vec::<String>::new(), "Y");
}

/// R6, shared folder, both devices of this build.
#[test]
fn r6_folder_a_retired_source_never_becomes_a_card() {
    folder_r6(None);
}

/// R6, shared folder, the other device of 0.52.0 (kind list of the first
/// release).
#[test]
fn r6_folder_with_a_052_peer() {
    folder_r6(Some(V52));
}

/// R6, team client, on-line and off-line, the main computer of this build or
/// of 0.52.0 (`host_kinds`).
fn team_r6(offline: bool, host_kinds: Option<&[&'static str]>) {
    let mut t = Team::new();
    let _kinds = HostKinds(t.db.clone());
    let a_doc = doc_a(&t.host);
    let host_b = t.host.import_capture(&b_capture()).unwrap().document_id;
    t.client.sync_from_host(false).unwrap();
    let c_b = doc_numbered(&t.client, B_NUMBER);
    let c_a = doc_a(&t.client);
    let _ = (a_doc, host_b);
    let att = t
        .client
        .add_attachment(Owner::Document(c_b), "laudo.txt", "", b"Laudo")
        .unwrap();
    let dead = attachment_source(&t.client, c_b, att);
    let a_cap = cap_of(&t.client, c_a);
    t.client
        .save_draft_with_sources(c_a, a_cap, "resposta", "Minuta v1", &[dead.clone()])
        .unwrap();
    t.client.sync_from_host(false).unwrap();
    purge_attachment(&mut t.client, att);
    t.client.sync_from_host(false).unwrap();
    t.client.sync_from_host(false).unwrap();
    if offline {
        t.offline();
    }
    // The main computer deletes record B for good meanwhile.
    crate::mapper::hooks::host_addressed(&t.db, host_kinds);
    with(host_kinds, || {
        let host_b = doc_numbered(&t.host, B_NUMBER);
        t.host.delete_document(host_b).unwrap();
    });
    let materials = t.client.load_document(c_a).unwrap().drafts[0]
        .materials
        .clone();
    t.client
        .save_draft_with_sources(c_a, a_cap, "resposta", "Minuta v2", &materials)
        .unwrap_or_else(|e| panic!("offline={offline}: a minuta é salva: {e}"));
    if offline {
        t.online();
        crate::mapper::hooks::host_addressed(&t.db, host_kinds);
    }
    t.client.sync_from_host(false).unwrap();
    t.client.sync_from_host(false).unwrap();
    let retired = crate::mapper::retired_key(&dead.id);
    let h_a = doc_a(&t.host);
    assert!(
        has_version(&t.host, h_a, "Minuta v2", &retired),
        "principal (offline={offline}): {:?}",
        stored(&t.host, h_a)
    );
    assert!(has_version(
        &t.client,
        doc_a(&t.client),
        "Minuta v2",
        &retired
    ));
    assert_eq!(cards(&t.host), Vec::<String>::new(), "principal");
    assert_eq!(cards(&t.client), Vec::<String>::new(), "cliente");
}

#[test]
fn r6_team_on_line_a_retired_source_never_becomes_a_card() {
    team_r6(false, None);
}

#[test]
fn r6_team_off_line_a_retired_source_never_becomes_a_card() {
    team_r6(true, None);
}

#[test]
fn r6_team_off_line_with_a_052_main_computer() {
    team_r6(true, Some(V52));
}

// ----------------------------------------------------------------- R7 -----

/// R7: after a lost reply the fallback queues exactly what was sent under
/// that identity: the mutation settled once, before the first send. Another
/// connection adopted a copy without the attachment in between; the queue
/// must not settle it again (the main computer may already hold the request
/// as sent). Red on `a692589`: the queue renames the source.
#[test]
fn r7_the_fallback_queues_the_mutation_that_was_sent() {
    let mut t = Team::new();
    let doc = doc_a(&t.client);
    let cap = cap_of(&t.client, doc);
    let att = t
        .client
        .add_attachment(Owner::Document(doc), "laudo.txt", "", b"Laudo")
        .unwrap();
    let sent = attachment_source(&t.client, doc, att);
    let mutation = crate::intranet::IntranetMutation::SaveDraft {
        document_id: doc,
        capture_id: cap,
        kind: "resposta".into(),
        body: "Minuta v1".into(),
        materials: vec![sent.clone()],
        provenance: None,
    };
    // Another connection adopts a copy without the attachment.
    purge_attachment(&mut t.client, att);
    t.client
        .queue_locally_as(
            "SERVIDOR-A",
            mutation,
            Some(("0123456789abcdef0123456789abcdef".into(), true)),
            None,
        )
        .unwrap();
    let names: Vec<String> = t
        .client
        .list_offline_outbox()
        .unwrap()
        .iter()
        .filter_map(|e| match &e.mutation {
            crate::intranet::IntranetMutation::SaveDraft { materials, .. } => {
                Some(materials.iter().map(|s| s.id.clone()).collect::<Vec<_>>())
            }
            _ => None,
        })
        .flatten()
        .collect();
    assert_eq!(names, vec![sent.id], "a mesma alteração que foi enviada");
}

/// R7, the other side: a change that never reached the main computer is
/// settled again when queued, so a source purged meanwhile goes as retired
/// and does not turn into a card.
#[test]
fn r7_a_mutation_never_delivered_is_settled_again() {
    let mut t = Team::new();
    let doc = doc_a(&t.client);
    let cap = cap_of(&t.client, doc);
    let att = t
        .client
        .add_attachment(Owner::Document(doc), "laudo.txt", "", b"Laudo")
        .unwrap();
    let sent = attachment_source(&t.client, doc, att);
    let mutation = crate::intranet::IntranetMutation::SaveDraft {
        document_id: doc,
        capture_id: cap,
        kind: "resposta".into(),
        body: "Minuta v1".into(),
        materials: vec![sent.clone()],
        provenance: None,
    };
    purge_attachment(&mut t.client, att);
    t.client
        .queue_locally_as(
            "SERVIDOR-A",
            mutation,
            Some(("0123456789abcdef0123456789abcdef".into(), false)),
            None,
        )
        .unwrap();
    let names: Vec<String> = t
        .client
        .list_offline_outbox()
        .unwrap()
        .iter()
        .filter_map(|e| match &e.mutation {
            crate::intranet::IntranetMutation::SaveDraft { materials, .. } => {
                Some(materials.iter().map(|s| s.id.clone()).collect::<Vec<_>>())
            }
            _ => None,
        })
        .flatten()
        .collect();
    assert_eq!(names.len(), 1);
    assert!(crate::mapper::is_retired_key(&names[0]), "{names:?}");
}

// ----------------------------------------------------------------- R8 -----

/// R8: a change that carries no sources (a note) takes no local write lock
/// before it reaches the main computer: with another connection holding the
/// writer, the on-line save still arrives. Red on `a692589`: the preflight
/// `BEGIN IMMEDIATE` fails on the lock and nothing is sent.
#[test]
fn r8_a_note_reaches_the_main_computer_while_the_local_writer_is_busy() {
    let mut t = Team::new();
    let doc = doc_a(&t.client);
    let path = t._dir.path().join("client.sqlite3");
    let other = rusqlite::Connection::open(&path).unwrap();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    let _ = t
        .client
        .save_note(doc, "Nota enviada com o escritor ocupado");
    other.execute_batch("ROLLBACK").unwrap();
    let host_doc = doc_a(&t.host);
    assert_eq!(
        t.host.load_document(host_doc).unwrap().note,
        "Nota enviada com o escritor ocupado",
        "a nota chegou ao principal"
    );
}
