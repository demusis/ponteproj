//! Second re-check of F3.3 and F3.4 (`ponte-onda2/revisao-f3-3-f3-4.md`,
//! "Reconferência"): R1 and R3. Each test says on which commit it was red.
#![allow(clippy::all)]

use crate::attachments::Owner;
use crate::evidence::Source;
use crate::f31a2_tests::sync;
use crate::f33_review_tests::HostKinds;
use crate::f34_recheck_tests::{
    attachment_source, capture, cards, document, drafts, no_unprovable, purge_attachment,
};
use crate::f3a2_tests::{fsync, two, Team};
use crate::storage::Store;
use std::collections::BTreeMap;

/// The stored versions of the record by text, with the source ids and the
/// numbers of document and capture they carry.
fn stored(store: &Store) -> BTreeMap<String, Vec<(String, i64, i64)>> {
    let doc = document(store);
    store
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
        .collect()
}

/// A retired source of a stored version has live numbers: the one shape of a
/// retired source, whoever retired it.
fn assert_live_shape(store: &Store, who: &str) {
    for (body, sources) in stored(store) {
        for (id, document, capture) in sources {
            if crate::mapper::is_retired_key(&id) {
                assert!(
                    document > 0 && capture > 0,
                    "{who}: {body}: {id} com número {document}/{capture}"
                );
            }
        }
    }
}

fn saved_versions(store: &Store, dead: &Source, versions: &[&str], who: &str) {
    let all = drafts(store);
    let retired = crate::mapper::retired_key(&dead.id);
    for version in versions {
        assert_eq!(
            all.get(*version),
            Some(&vec![retired.clone()]),
            "{who}: {version} salva com a fonte retirada ({all:?})"
        );
    }
    assert_eq!(cards(store), Vec::<String>::new(), "{who}: nenhum cartão");
}

/// R1, folder: the attachment is purged, the folders are exchanged (the
/// adoption retires the stored source), then each device saves a new version
/// from the editor. Red on `06d7418`: the adoption stores the retired source
/// with document and capture 0 and `save_draft_full` refuses it ("Fonte
/// inválida ou duplicada.").
#[test]
fn r1_folder_purge_exchange_then_save_on_both_devices() {
    let (_dir, _path, mut a, mut b) = two();
    let doc = document(&a);
    let cap = capture(&a, doc);
    let att = a
        .add_attachment(Owner::Document(doc), "laudo.txt", "", b"Laudo")
        .unwrap();
    let dead = attachment_source(&a, doc, att);
    a.save_draft_with_sources(doc, cap, "resposta", "Minuta v1", &[dead.clone()])
        .unwrap();
    fsync(&mut a);
    fsync(&mut b);
    purge_attachment(&mut a, att);
    for _ in 0..2 {
        fsync(&mut a);
        fsync(&mut b);
    }
    assert_live_shape(&a, "A depois da troca");
    assert_live_shape(&b, "B depois da troca");
    for (store, body) in [(&mut a, "Minuta v2"), (&mut b, "Minuta v3")] {
        let materials = store.load_document(doc).unwrap().drafts[0]
            .materials
            .clone();
        store
            .save_draft_with_sources(doc, cap, "resposta", body, &materials)
            .unwrap_or_else(|e| panic!("{body}: {e}"));
    }
    for _ in 0..2 {
        fsync(&mut a);
        fsync(&mut b);
    }
    saved_versions(&a, &dead, &["Minuta v2", "Minuta v3"], "A");
    saved_versions(&b, &dead, &["Minuta v2", "Minuta v3"], "B");
    assert_live_shape(&a, "A");
    assert_live_shape(&b, "B");
}

/// R1, team client, on-line and off-line: purge, synchronize (the adoption
/// retires the stored source), save version 2. Red on `06d7418`: the save is
/// refused with "Fonte inválida ou duplicada.".
#[test]
fn r1_team_purge_exchange_then_save_on_line_and_off_line() {
    for offline in [false, true] {
        let mut t = Team::new();
        let _kinds = HostKinds(t.db.clone());
        let doc = document(&t.client);
        let cap = capture(&t.client, doc);
        let att = t
            .client
            .add_attachment(Owner::Document(doc), "laudo.txt", "", b"Laudo")
            .unwrap();
        let dead = attachment_source(&t.client, doc, att);
        t.client
            .save_draft_with_sources(doc, cap, "resposta", "Minuta v1", &[dead.clone()])
            .unwrap();
        t.client.sync_from_host(false).unwrap();
        purge_attachment(&mut t.client, att);
        t.client.sync_from_host(false).unwrap();
        t.client.sync_from_host(false).unwrap();
        assert_live_shape(&t.client, "cliente depois da troca");
        let materials = t.client.load_document(doc).unwrap().drafts[0]
            .materials
            .clone();
        if offline {
            t.offline();
        }
        t.client
            .save_draft_with_sources(doc, cap, "resposta", "Minuta v2", &materials)
            .unwrap_or_else(|e| panic!("offline={offline}: a minuta é salva: {e}"));
        if offline {
            no_unprovable(&t.client, "cliente, na fila");
            t.online();
        }
        t.client.sync_from_host(false).unwrap();
        t.client.sync_from_host(false).unwrap();
        let all = drafts(&t.host);
        assert_eq!(
            all.get("Minuta v2"),
            Some(&vec![crate::mapper::retired_key(&dead.id)]),
            "principal (offline={offline}): {all:?}"
        );
        assert_eq!(cards(&t.host), Vec::<String>::new(), "principal");
        saved_versions(&t.client, &dead, &["Minuta v2"], "cliente");
    }
}

/// R1, a library that already holds the number-0 shape (stored by an
/// adoption of an earlier build): the next version saved over it is accepted,
/// with the numbers of the record. Red on `06d7418`: refused.
#[test]
fn r1_a_stored_retired_source_with_number_zero_is_repaired_on_save() {
    let (_dir, _path, mut a, mut b) = two();
    let doc = document(&a);
    let cap = capture(&a, doc);
    let att = a
        .add_attachment(Owner::Document(doc), "laudo.txt", "", b"Laudo")
        .unwrap();
    let dead = attachment_source(&a, doc, att);
    a.save_draft_with_sources(doc, cap, "resposta", "Minuta v1", &[dead.clone()])
        .unwrap();
    for _ in 0..2 {
        sync(&mut a);
        sync(&mut b);
    }
    purge_attachment(&mut a, att);
    let epoch = crate::idents::origin(&a.conn).unwrap().2.unwrap();
    let mut copy = a.export_with_idents(&epoch).unwrap();
    copy.revision += 1;
    // What an earlier build stored: retired, document and capture 0.
    for row in &mut copy.drafts {
        for source in &mut row.materials {
            source.id = crate::mapper::retired_key(&dead.id);
            source.document_id = 0;
            source.capture_id = 0;
        }
    }
    b.apply_snapshot_and(
        &copy,
        |_, _| anyhow::bail!("pdf"),
        |_| anyhow::bail!("anexo"),
        |_| Ok(()),
    )
    .unwrap();
    // The adoption gives the inert shape to what it stores (frozen rule 16a).
    let held = stored(&b);
    let b_cap = capture(&b, doc);
    assert_eq!(
        held["Minuta v1"],
        vec![(crate::mapper::retired_key(&dead.id), doc, b_cap)],
        "a adoção normaliza a fonte retirada"
    );
    // What the editor sends from a draft stored by an earlier build with the
    // number 0: the save repairs it.
    let mut materials = b.load_document(doc).unwrap().drafts[0].materials.clone();
    for source in &mut materials {
        source.document_id = 0;
        source.capture_id = 0;
    }
    b.save_draft_with_sources(doc, cap, "resposta", "Minuta v2", &materials)
        .unwrap_or_else(|e| panic!("a minuta é salva: {e}"));
    let v2 = &stored(&b)["Minuta v2"];
    assert_eq!(v2.len(), 1);
    assert!(v2[0].1 > 0 && v2[0].2 > 0, "{v2:?}");
    assert_eq!(cards(&b), Vec::<String>::new());
}

/// R1, analysis and generation record: a source already retired with number
/// 0 is saved with the numbers of the record. Red on `06d7418`: the analysis
/// is refused, the record keeps 0.
#[test]
fn r1_analysis_and_generation_over_a_stored_retired_source() {
    let (_dir, _path, mut a, _b) = two();
    let doc = document(&a);
    let cap = capture(&a, doc);
    let retired = crate::mapper::retired_key("A1Hb89eba6c");
    let source = Source {
        id: retired.clone(),
        document_id: 0,
        capture_id: 0,
        label: "Anexo".into(),
        file_id: None,
        page: None,
        method: "captura".into(),
        text: "Texto do anexo".into(),
    };
    let analysis = crate::model::Analysis {
        capture_id: cap,
        subjects: vec!["Ciência".into()],
        priority: "normal".into(),
        reason: "Apenas ciência".into(),
        summary: "Documento para ciência".into(),
        model: "test".into(),
        created_at: chrono::Utc::now().to_rfc3339(),
        materials: vec![source.clone()],
        citations: vec![crate::evidence::Citation {
            source_id: retired.clone(),
            quote: "Texto do anexo".into(),
            claim: "O anexo diz isto".into(),
        }],
        ..Default::default()
    };
    a.save_analysis(doc, &analysis)
        .unwrap_or_else(|e| panic!("a análise é salva: {e}"));
    let saved = a.load_document(doc).unwrap().analysis.unwrap();
    assert_eq!(saved.materials[0].id, retired);
    assert_eq!(
        (
            saved.materials[0].document_id,
            saved.materials[0].capture_id
        ),
        (doc, cap)
    );
    let record = crate::work_templates::GenerationRecord {
        uid: "0123456789abcdef0123456789abcdef".into(),
        document_id: doc,
        capture_id: cap,
        sources: vec![crate::work_templates::UsedSource {
            id: retired.clone(),
            label: "Anexo".into(),
            document_id: 0,
            capture_id: 0,
            file_id: None,
        }],
        ..Default::default()
    };
    a.record_generation(&record).unwrap();
    let kept = a.generation_by_uid(doc, &record.uid).unwrap().unwrap();
    assert_eq!(
        (kept.sources[0].document_id, kept.sources[0].capture_id),
        (doc, cap)
    );
}

/// R3: the dead source is retired where the proofs are taken, inside the
/// transaction of the queue, whatever way the change got there. A change
/// handed straight to the queue (not through `save_draft_full`) names a
/// purged attachment: it is queued with the retired key and no site without
/// proof. Red on `06d7418`: the retirement is outside, the change carries
/// `(Attachment, n, Unprovable)`.
#[test]
fn r3_the_queue_retires_a_dead_source_inside_its_transaction() {
    let (_dir, _path, mut a, _b) = two();
    let doc = document(&a);
    let cap = capture(&a, doc);
    let att = a
        .add_attachment(Owner::Document(doc), "laudo.txt", "", b"Laudo")
        .unwrap();
    let dead = attachment_source(&a, doc, att);
    fsync(&mut a);
    purge_attachment(&mut a, att);
    let cfg = a.load_intranet_config().unwrap();
    a.remote_mutate(
        &cfg,
        crate::intranet::IntranetMutation::SaveDraft {
            document_id: doc,
            capture_id: cap,
            kind: "resposta".into(),
            body: "Minuta v1".into(),
            materials: vec![dead.clone()],
            provenance: None,
        },
    )
    .unwrap();
    no_unprovable(&a, "A, direto na fila");
    let names: Vec<String> = a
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
    assert_eq!(names, vec![crate::mapper::retired_key(&dead.id)]);
}
