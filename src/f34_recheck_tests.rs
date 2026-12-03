//! Re-check of F3.3 and F3.4 (`ponte-onda2/revisao-f3-3-f3-4.md`): one test
//! per finding. Each says on which commit it was red and why.
#![allow(clippy::all)]

use crate::attachments::Owner;
use crate::evidence::Source;
use crate::f31a2_tests::sync;
use crate::f33_review_tests::{with, HostKinds, V52};
use crate::f3a2_tests::{fsync, two, Team};
use crate::storage::Store;
use std::collections::BTreeMap;

pub(crate) fn document(store: &Store) -> i64 {
    store.list_documents("").unwrap()[0].id
}

pub(crate) fn capture(store: &Store, doc: i64) -> i64 {
    store.load_document(doc).unwrap().summary.latest_capture_id
}

/// The source the editor makes of an attachment (`A{n}H{hash}`).
pub(crate) fn attachment_source(store: &Store, doc: i64, attachment: i64) -> Source {
    let meta = store
        .list_attachments(Owner::Document(doc))
        .unwrap()
        .into_iter()
        .find(|m| m.id == attachment)
        .unwrap();
    Source {
        id: crate::evidence::attachment_source_id(attachment, &meta.sha256),
        document_id: doc,
        capture_id: capture(store, doc),
        label: "Anexo".into(),
        file_id: None,
        page: None,
        method: "captura".into(),
        text: "Texto do anexo".into(),
    }
}

pub(crate) fn purge_attachment(store: &mut Store, id: i64) {
    let target = crate::trash::Target {
        kind: crate::trash::Kind::Attachment,
        id,
    };
    store.trash_item(target.clone()).unwrap();
    store.purge_trash_item(target).unwrap();
}

/// The draft versions of the record, by text, with the names of their sources.
pub(crate) fn drafts(store: &Store) -> BTreeMap<String, Vec<String>> {
    let doc = document(store);
    store
        .load_document(doc)
        .unwrap()
        .drafts
        .into_iter()
        .map(|d| (d.body, d.materials.into_iter().map(|s| s.id).collect()))
        .collect()
}

pub(crate) fn cards(store: &Store) -> Vec<String> {
    store
        .list_sync_conflicts()
        .unwrap()
        .into_iter()
        .map(|c| format!("{} | {}", c.item_label, c.reason))
        .collect()
}

/// The draft is saved with the retired key of the dead source, on this
/// device and on the other, and no change of the queue names a row that
/// nothing proves.
fn assert_saved(store: &Store, dead: &Source, who: &str) {
    let all = drafts(store);
    let retired = crate::mapper::retired_key(&dead.id);
    assert_eq!(
        all.get("Minuta v2"),
        Some(&vec![retired]),
        "{who}: a versão 2 foi salva com a fonte retirada ({all:?})"
    );
    assert_eq!(cards(store), Vec::<String>::new(), "{who}: nenhum cartão");
}

pub(crate) fn no_unprovable(store: &Store, when: &str) {
    for entry in store.list_offline_outbox().unwrap() {
        if let Some(refs) = &entry.refs {
            for site in refs.mutation.iter().chain(refs.base.iter()) {
                assert!(
                    !matches!(site.proof, crate::idrefs::Proof::Unprovable),
                    "{when}: {:?} {} sem prova",
                    site.kind,
                    site.row
                );
            }
        }
    }
}

// ----------------------------------------------------------------- F1 -----

/// F1, folder: A purges an attachment that a saved draft names, and saves
/// version 2 from the editor (it keeps the stored sources) before the next
/// exchange. Red on `bf17f3a`: the change carries `(Attachment, n,
/// Unprovable)`, becomes a card, version 2 never reaches B.
#[test]
fn f1_folder_a_dead_source_is_retired_before_the_proofs() {
    let (_dir, _path, mut a, mut b) = two();
    let doc = document(&a);
    let att = a
        .add_attachment(Owner::Document(doc), "laudo.txt", "", b"Laudo")
        .unwrap();
    let dead = attachment_source(&a, doc, att);
    a.save_draft_with_sources(
        doc,
        capture(&a, doc),
        "resposta",
        "Minuta v1",
        &[dead.clone()],
    )
    .unwrap();
    fsync(&mut a);
    fsync(&mut a);
    purge_attachment(&mut a, att);
    let materials = a.load_document(doc).unwrap().drafts[0].materials.clone();
    a.save_draft_with_sources(doc, capture(&a, doc), "resposta", "Minuta v2", &materials)
        .unwrap();
    no_unprovable(&a, "A, antes de enviar");
    fsync(&mut a);
    fsync(&mut a);
    fsync(&mut b);
    fsync(&mut a);
    assert_saved(&a, &dead, "A");
    assert_saved(&b, &dead, "B");
}

/// F1, after the update: the purge happened under 0.52.0 rules and was
/// exchanged; the stored draft still names the dead number. This build opens
/// the library, a quiet exchange passes, then the person saves version 2.
/// Red on `bf17f3a`: a card, and version 2 is lost.
#[test]
fn f1_folder_a_dead_source_stored_before_this_build() {
    let (_dir, _path, mut a, mut b) = two();
    let doc = document(&a);
    let cap = capture(&a, doc);
    let (att, dead) = with(Some(V52), || {
        let att = a
            .add_attachment(Owner::Document(doc), "laudo.txt", "", b"Laudo")
            .unwrap();
        let dead = attachment_source(&a, doc, att);
        a.save_draft_with_sources(doc, cap, "resposta", "Minuta v1", &[dead.clone()])
            .unwrap();
        fsync(&mut a);
        fsync(&mut a);
        purge_attachment(&mut a, att);
        fsync(&mut a);
        fsync(&mut a);
        (att, dead)
    });
    let _ = att;
    with(Some(V52), || {
        fsync(&mut b);
    });
    assert_eq!(
        drafts(&a)["Minuta v1"],
        vec![dead.id.clone()],
        "a Minuta v1 guarda o número morto"
    );
    fsync(&mut a);
    let materials = a.load_document(doc).unwrap().drafts[0].materials.clone();
    a.save_draft_with_sources(doc, cap, "resposta", "Minuta v2", &materials)
        .unwrap();
    no_unprovable(&a, "A, depois da atualização");
    fsync(&mut a);
    fsync(&mut a);
    fsync(&mut b);
    fsync(&mut a);
    assert_saved(&a, &dead, "A");
    assert_saved(&b, &dead, "B");
}

/// F1, team, on-line and off-line: the client saves version 2 over the dead
/// source stored before this build. Red on `bf17f3a`: on-line the save
/// fails ("não pôde ser reconhecido"); off-line it becomes a card.
#[test]
fn f1_team_a_dead_source_is_saved_on_line_and_off_line() {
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
        // Purged under 0.52.0 rules: the stored draft keeps the number.
        with(Some(V52), || {
            purge_attachment(&mut t.client, att);
            t.client.sync_from_host(false).unwrap();
        });
        let materials = t.client.load_document(doc).unwrap().drafts[0]
            .materials
            .clone();
        assert_eq!(materials[0].id, dead.id, "o número morto está guardado");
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
        assert_saved(&t.host, &dead, &format!("principal (offline={offline})"));
        assert_saved(&t.client, &dead, &format!("cliente (offline={offline})"));
    }
}

/// F1, analysis: the sources of an analysis saved over a purged attachment
/// are retired together with the citations and facts that name them.
/// Red on `bf17f3a`: the dead name is kept.
#[test]
fn f1_analysis_over_a_dead_source_renames_citations_and_facts_together() {
    let (_dir, _path, mut a, _b) = two();
    let doc = document(&a);
    let cap = capture(&a, doc);
    let att = a
        .add_attachment(Owner::Document(doc), "laudo.txt", "", b"Laudo")
        .unwrap();
    let dead = attachment_source(&a, doc, att);
    let live = {
        let mut s = dead.clone();
        s.id = "C1".into();
        s.label = "Texto".into();
        s.text = "Outro texto da fonte viva".into();
        s
    };
    purge_attachment(&mut a, att);
    let analysis = crate::model::Analysis {
        capture_id: cap,
        subjects: vec!["Ciência".into()],
        priority: "normal".into(),
        reason: "Apenas ciência".into(),
        summary: "Documento para ciência".into(),
        model: "test".into(),
        created_at: chrono::Utc::now().to_rfc3339(),
        materials: vec![dead.clone(), live.clone()],
        citations: vec![crate::evidence::Citation {
            source_id: dead.id.clone(),
            quote: "Texto do anexo".into(),
            claim: "O anexo diz isto".into(),
        }],
        ..Default::default()
    };
    a.save_analysis(doc, &analysis).unwrap();
    let saved = a.load_document(doc).unwrap().analysis.unwrap();
    let retired = crate::mapper::retired_key(&dead.id);
    let ids: Vec<_> = saved.materials.iter().map(|s| s.id.clone()).collect();
    assert_eq!(ids, vec![retired.clone(), "C1".to_owned()]);
    assert_eq!(saved.citations[0].source_id, retired);
}

/// F1, generation record: the sources of a record of a generation made over
/// a purged attachment are retired. Red on `bf17f3a`: the dead name is kept.
#[test]
fn f1_generation_record_over_a_dead_source() {
    let (_dir, _path, mut a, _b) = two();
    let doc = document(&a);
    let cap = capture(&a, doc);
    let att = a
        .add_attachment(Owner::Document(doc), "laudo.txt", "", b"Laudo")
        .unwrap();
    let dead = attachment_source(&a, doc, att);
    purge_attachment(&mut a, att);
    let record = crate::work_templates::GenerationRecord {
        uid: "0123456789abcdef0123456789abcdef".into(),
        document_id: doc,
        capture_id: cap,
        sources: vec![crate::work_templates::UsedSource {
            id: dead.id.clone(),
            label: "Anexo".into(),
            document_id: doc,
            capture_id: cap,
            file_id: None,
        }],
        ..Default::default()
    };
    a.record_generation(&record).unwrap();
    let saved = a.generation_by_uid(doc, &record.uid).unwrap().unwrap();
    assert_eq!(
        saved.sources[0].id,
        crate::mapper::retired_key(&dead.id),
        "a fonte morta foi retirada"
    );
}

/// F1, guard: a source whose attachment is alive is not touched.
#[test]
fn f1_a_live_source_keeps_its_name() {
    let (_dir, _path, mut a, _b) = two();
    let doc = document(&a);
    let att = a
        .add_attachment(Owner::Document(doc), "laudo.txt", "", b"Laudo")
        .unwrap();
    let live = attachment_source(&a, doc, att);
    a.save_draft_with_sources(
        doc,
        capture(&a, doc),
        "resposta",
        "Minuta v1",
        &[live.clone()],
    )
    .unwrap();
    assert_eq!(drafts(&a)["Minuta v1"], vec![live.id]);
}

// ----------------------------------------------------------------- F2 -----

/// F2: the text of an example file whose sealed value carries 0 as the
/// number of its attachment, with the row naming a live attachment, is kept
/// (the row decides), and its value follows the row. Red on `bf17f3a`: the
/// text is dropped.
#[test]
fn f2_a_text_is_kept_by_the_number_of_its_row() {
    use crate::work_templates::{Example, Scope, WorkTemplate};
    let (_dir, _path, mut a, mut b) = two();
    let mut template = WorkTemplate::new("Resposta de teste", "resposta", "Texto de teste");
    template.scope = Scope::Shared;
    let template = a.save_template(&template, None).unwrap();
    let example = a
        .save_example(
            &Example {
                template_uid: template.uid.clone(),
                title: "Exemplo".into(),
                demand: "Solicitação de teste".into(),
                reply: "Resposta de teste".into(),
                ..Default::default()
            },
            None,
        )
        .unwrap();
    let id = a
        .add_attachment(
            Owner::Example(example.id),
            "ex.txt",
            "",
            b"Texto do exemplo",
        )
        .unwrap();
    a.extract_attachment_text(id).unwrap();
    for _ in 0..2 {
        sync(&mut a);
        sync(&mut b);
    }
    let epoch = crate::idents::origin(&a.conn).unwrap().2.unwrap();
    let mut copy = a.export_with_idents(&epoch).unwrap();
    copy.revision += 1;
    assert_eq!(copy.templates.attachment_texts.len(), 1);
    copy.templates.attachment_texts[0].value.attachment_id = 0;
    b.apply_snapshot_and(
        &copy,
        |_, _| anyhow::bail!("pdf"),
        |_| anyhow::bail!("anexo"),
        |_| Ok(()),
    )
    .unwrap();
    let after = b.export_snapshot().unwrap().templates.attachment_texts;
    assert_eq!(after.len(), 1, "o texto continua");
    assert_eq!(
        after[0].attachment_id, after[0].value.attachment_id,
        "o valor repete o número da linha"
    );
}

// ----------------------------------------------------------------- F4 -----

fn seal_of(bytes: &[u8]) -> Vec<u8> {
    crate::protection::seal(bytes).unwrap()
}

fn sha(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(bytes))
}

/// F4: a row whose stored bytes are not what its recorded hash says is not
/// reused by content: the bytes of another row with the same hash, or none
/// (they are fetched). Red on `bf17f3a`: the damaged row's bytes are handed
/// to the other item.
#[test]
fn f4_the_reuse_by_content_checks_the_bytes_not_the_recorded_hash() {
    let good = b"conteudo certo".to_vec();
    let expected = sha(&good);
    let damaged = (expected.clone(), seal_of(b"outro conteudo"));
    let sound = (expected.clone(), seal_of(&good));
    // Only a damaged row has the hash: nothing to reuse.
    let held = BTreeMap::from([(7, damaged.clone())]);
    assert_eq!(
        crate::intranet::reusable_blob(&held, Some(&Default::default()), 1, &expected),
        None
    );
    // A sound row with the same hash is found past the damaged one.
    let held = BTreeMap::from([(7, damaged), (9, sound.clone())]);
    assert_eq!(
        crate::intranet::reusable_blob(&held, Some(&Default::default()), 1, &expected),
        Some(sound.1)
    );
}

// ----------------------------------------------------------------- F6 -----

/// F6: undoing a lot removes the trashed files of the rows it removes in the
/// same transaction, on the device that undoes and on the one that replays
/// it (the Lixeira of an atendimento file is not reached by the screens, which
/// delete those for good, but a library can hold one). Red on `bf17f3a`: the
/// row goes, its file stays in `attachments` and
/// in the Lixeira with an owner that no longer exists.
#[test]
fn f6_undoing_a_lot_takes_the_trashed_files_of_its_rows() {
    let (_dir, _path, mut a, mut b) = two();
    crate::f34_tests::batch(&mut a, "A.xlsx", 'a', "Linha de A");
    let row = a
        .list_saiop_attendances()
        .unwrap()
        .into_iter()
        .find(|r| r.subject == "Linha de A")
        .unwrap()
        .id;
    a.add_attachment(Owner::Attendance(row), "ficha.txt", "", b"Ficha")
        .unwrap();
    sync(&mut a);
    sync(&mut b);
    sync(&mut a);
    // The screens delete the files of an atendimento for good (`trash_item`
    // refuses them), so the state is made as an older library could hold it:
    // on both devices, the file waits in the Lixeira.
    for store in [&a, &b] {
        let trashed = store
            .conn
            .execute(
                "INSERT INTO trash(kind,item_id,document_id,deleted_at,passage) SELECT 'attachment',id,NULL,'2026-11-01T00:00:00Z','l-teste' FROM attachments WHERE owner_kind='saiop'",
                [],
            )
            .unwrap();
        assert_eq!(trashed, 1);
    }
    let lot = a
        .list_saiop_batches()
        .unwrap()
        .into_iter()
        .find(|l| l.file_name == "A.xlsx")
        .unwrap();
    assert_eq!(a.undo_saiop_batch(lot.id).unwrap(), (1, 0));
    let orphans = |s: &Store| -> (i64, i64) {
        (
            s.conn
                .query_row(
                    "SELECT count(*) FROM attachments a WHERE owner_kind='saiop' AND NOT EXISTS(SELECT 1 FROM saiop_attendances s WHERE s.id=a.owner_id)",
                    [],
                    |r| r.get(0),
                )
                .unwrap(),
            s.conn
                .query_row(
                    "SELECT count(*) FROM trash WHERE kind='attachment'",
                    [],
                    |r| r.get(0),
                )
                .unwrap(),
        )
    };
    assert_eq!(orphans(&a), (0, 0), "A");
    sync(&mut a);
    sync(&mut b);
    sync(&mut a);
    assert_eq!(orphans(&b), (0, 0), "B, que repete o desfazer");
}

// ------------------------------------------------------------ guard -------

/// F1, guard: a draft whose source was purged keeps showing as outdated
/// after the source is retired (the retired key is no attachment name, yet
/// the item it named is gone). Passes before the fix (the dead number is
/// read as an attachment) and must keep passing after it.
#[test]
fn f1_a_retired_source_keeps_the_draft_outdated() {
    let (_dir, _path, mut a, _b) = two();
    let doc = document(&a);
    let att = a
        .add_attachment(Owner::Document(doc), "laudo.txt", "", b"Laudo")
        .unwrap();
    let dead = attachment_source(&a, doc, att);
    a.save_draft_with_sources(
        doc,
        capture(&a, doc),
        "resposta",
        "Minuta v1",
        &[dead.clone()],
    )
    .unwrap();
    purge_attachment(&mut a, att);
    let materials = a.load_document(doc).unwrap().drafts[0].materials.clone();
    a.save_draft_with_sources(doc, capture(&a, doc), "resposta", "Minuta v2", &materials)
        .unwrap();
    let detail = a.load_document(doc).unwrap();
    assert_eq!(detail.drafts.len(), 2);
    assert!(
        detail.drafts.iter().all(|d| d.stale),
        "as duas versões seguem desatualizadas"
    );
}
