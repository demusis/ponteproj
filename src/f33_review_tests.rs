//! Review of F3.3 (files, attachments, the texts of the pages and of the
//! files of the examples): one test per gap found when `e7a4c72` was
//! checked against `desenho-f3-v2.md` §3.3, `desenho-f3-v3-adendo.md` §12
//! and the obligations of `plano-frente-f.md` §9. Each test says why it
//! fails on `e7a4c72`, or that it is a guard.
#![allow(clippy::all)]

use crate::attachments::Owner;
use crate::f31a2_tests::sync;
use crate::f33_tests::{import_pdf, ocr};
use crate::f3a2_tests::{two, Team};
use crate::idrefs::Proof;
use crate::storage::Store;
use std::collections::BTreeMap;

/// The kinds Ponte 0.52.0 maps, and 0.53.0 (which adds the tasks).
pub(crate) const V52: &[&str] = &["document", "capture", "note", "draft", "analysis", "link"];
pub(crate) const V53: &[&str] = &[
    "document", "capture", "note", "draft", "analysis", "link", "task",
];

/// Runs `f` on this thread with the kind set of a build (`None`: this one).
pub(crate) fn with<T>(kinds: Option<&[&'static str]>, f: impl FnOnce() -> T) -> T {
    crate::mapper::hooks::ADDRESSED.with(|k| *k.borrow_mut() = kinds.map(|k| k.to_vec()));
    let out = f();
    crate::mapper::hooks::ADDRESSED.with(|k| *k.borrow_mut() = None);
    out
}

/// Restores the main computer's kind set when a cell ends.
pub(crate) struct HostKinds(pub(crate) std::path::PathBuf);

impl Drop for HostKinds {
    fn drop(&mut self) {
        crate::mapper::hooks::host_addressed(&self.0, None);
    }
}

fn epoch(store: &Store) -> String {
    crate::idents::origin(&store.conn).unwrap().2.unwrap()
}

fn document(store: &Store) -> i64 {
    store.list_documents("").unwrap()[0].id
}

fn attachment(store: &Store, name: &str) -> i64 {
    let doc = document(store);
    store
        .list_attachments(Owner::Document(doc))
        .unwrap()
        .into_iter()
        .find(|m| m.name == name)
        .unwrap_or_else(|| panic!("anexo {name}"))
        .id
}

/// The name of a PDF the helper made: the marker at the end of its bytes.
fn marker(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .rsplit("% ")
        .next()
        .unwrap_or("")
        .trim()
        .to_owned()
}

fn file_of(store: &Store, name: &str) -> (i64, i64) {
    let snapshot = store.export_snapshot().unwrap();
    let found: Vec<_> = snapshot
        .files_meta
        .iter()
        .filter(|f| marker(&store.pdf_bytes(f.id, f.capture_id).unwrap()) == name)
        .collect();
    assert_eq!(found.len(), 1, "um PDF {name}");
    (found[0].id, found[0].capture_id)
}

/// What a library shows of its files and attachments, by name: no number.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Out {
    /// Attachment name → (description, content).
    attachments: BTreeMap<String, (String, String)>,
    /// PDF marker → text of its first page.
    pages: BTreeMap<String, String>,
    cards: usize,
}

pub(crate) fn outcome(store: &Store) -> Out {
    let mut attachments = BTreeMap::new();
    for doc in store.list_documents("").unwrap() {
        for meta in store.list_attachments(Owner::Document(doc.id)).unwrap() {
            let bytes = store.attachment_bytes(meta.id).unwrap().1;
            attachments.insert(
                meta.name.clone(),
                (
                    meta.description.clone(),
                    String::from_utf8_lossy(&bytes).into_owned(),
                ),
            );
        }
    }
    let mut pages = BTreeMap::new();
    for f in store.export_snapshot().unwrap().files_meta {
        let name = marker(&store.pdf_bytes(f.id, f.capture_id).unwrap());
        let text = store
            .load_page_text(f.id, 0)
            .unwrap()
            .map(|p| p.text)
            .unwrap_or_default();
        pages.insert(name, text);
    }
    Out {
        attachments,
        pages,
        cards: store.list_sync_conflicts().unwrap().len(),
    }
}

// ------------------------------------------------------------- blobs --

/// Obligation (revisao-f3-0b-ii #4): the PDFs and attachments a library
/// already holds are found by identity, not by the number the copy gives
/// them. Once the kinds are mapped, file 1 of the copy is file 2 here, and
/// the lookup by number read another file, found another hash and fetched
/// the bytes again on every exchange.
///
/// Red on `e7a4c72`: both kinds are fetched again.
#[test]
fn f33_bytes_already_here_are_never_fetched_again() {
    let (_dir, _path, mut a, mut b) = two();
    let doc = document(&a);
    a.add_attachment(Owner::Document(doc), "a.txt", "", b"Anexo A")
        .unwrap();
    import_pdf(&mut a, "PDF A");
    b.add_attachment(Owner::Document(doc), "b.txt", "", b"Anexo B")
        .unwrap();
    import_pdf(&mut b, "PDF B");
    for _ in 0..2 {
        sync(&mut a);
        sync(&mut b);
    }
    sync(&mut a);
    // The numbers cross: the copy of A and the library of B number the same
    // two items the other way round.
    assert_ne!(attachment(&a, "a.txt"), attachment(&b, "a.txt"));
    assert_ne!(file_of(&a, "PDF A").0, file_of(&b, "PDF A").0);

    let copy = a.export_with_idents(&epoch(&a)).unwrap();
    let fetched = std::cell::RefCell::new(Vec::new());
    b.apply_snapshot_and(
        &copy,
        |file, _| {
            fetched.borrow_mut().push(format!("PDF {file}"));
            anyhow::bail!("PDF buscado de novo")
        },
        |attachment| {
            fetched.borrow_mut().push(format!("anexo {attachment}"));
            anyhow::bail!("anexo buscado de novo")
        },
        |_| Ok(()),
    )
    .unwrap();
    assert!(
        fetched.borrow().is_empty(),
        "bytes already here were fetched: {:?}",
        fetched.borrow()
    );
    assert_eq!(outcome(&a).attachments, outcome(&b).attachments);
    assert_eq!(
        outcome(&a).pages.keys().collect::<Vec<_>>(),
        ["PDF A", "PDF B"]
    );
}

// ------------------------------------------- the texts of example files --

/// The text read from the file of an example travels with the copy
/// (`templates.attachment_texts`, keyed by the attachment's number): once
/// attachments are mapped it follows its attachment, like every other
/// reference to one (§12 of the contract: "every reference between kinds
/// rewritten by the mapper before the kind is addressed").
///
/// Red on `e7a4c72`: the mapper does not walk those rows; the text of
/// attachment 1 of the copy lands on the number 1 here, which is another
/// file (and, when no such number exists here, the foreign key fails and
/// the whole adoption is refused).
#[test]
fn f33_the_text_of_an_example_file_follows_its_attachment() {
    use crate::work_templates::{Example, Scope, WorkTemplate};
    let (_dir, _path, mut a, mut b) = two();
    let mut template = WorkTemplate::new("Resposta de teste", "resposta", "Texto de teste");
    template.scope = Scope::Shared;
    let template = a.save_template(&template, None).unwrap();
    sync(&mut a);
    sync(&mut b);
    let make = |store: &mut Store, label: &str| {
        let example = store
            .save_example(
                &Example {
                    template_uid: template.uid.clone(),
                    title: format!("Exemplo de {label}"),
                    demand: "Solicitação de teste".into(),
                    reply: "Resposta de teste".into(),
                    ..Default::default()
                },
                None,
            )
            .unwrap();
        let id = store
            .add_attachment(
                Owner::Example(example.id),
                &format!("{label}.txt"),
                "",
                format!("Texto do exemplo {label}").as_bytes(),
            )
            .unwrap();
        store.extract_attachment_text(id).unwrap();
        (example.id, id)
    };
    let (a_example, a_file) = make(&mut a, "A");
    let (b_example, b_file) = make(&mut b, "B");
    assert_eq!((a_example, a_file), (b_example, b_file));
    for _ in 0..2 {
        sync(&mut a);
        sync(&mut b);
    }
    sync(&mut a);
    for store in [&a, &b] {
        let examples = store.examples_of(&template.uid).unwrap();
        assert_eq!(examples.len(), 2);
        for label in ["A", "B"] {
            let example = examples
                .iter()
                .find(|e| e.title == format!("Exemplo de {label}"))
                .unwrap();
            let files = store.example_files(example).unwrap();
            assert_eq!(files.len(), 1, "o texto do exemplo {label}");
            assert_eq!(files[0].name, format!("{label}.txt"));
            assert_eq!(files[0].text, format!("Texto do exemplo {label}"));
        }
    }
}

// ----------------------------------------------------- the prefix matrix --

/// One cell of the folder matrix: two devices, each of a build that maps the
/// kinds of `a` and of `b`. Both attach a file and import a PDF at the same
/// numbers offline, read the page of their own PDF, exchange, then each
/// describes the other's attachment and reads the page of the other's PDF.
fn folder_cell(a_kinds: Option<&[&'static str]>, b_kinds: Option<&[&'static str]>) -> (Out, Out) {
    let (_dir, _path, mut a, mut b) = two();
    let doc = document(&a);
    with(a_kinds, || {
        a.add_attachment(Owner::Document(doc), "a1.txt", "", b"Anexo A")
            .unwrap();
        let (file, ..) = import_pdf(&mut a, "PDF A");
        a.save_page_text(file, 0, &ocr("Página de A")).unwrap();
    });
    with(b_kinds, || {
        b.add_attachment(Owner::Document(doc), "b1.txt", "", b"Anexo B")
            .unwrap();
        let (file, ..) = import_pdf(&mut b, "PDF B");
        b.save_page_text(file, 0, &ocr("Página de B")).unwrap();
    });
    let both = |a: &mut Store, b: &mut Store| {
        with(a_kinds, || sync(a));
        with(b_kinds, || sync(b));
    };
    both(&mut a, &mut b);
    both(&mut a, &mut b);
    with(a_kinds, || {
        let id = attachment(&a, "b1.txt");
        a.update_attachment_description(id, "A viu B").unwrap();
        let (file, ..) = file_of(&a, "PDF B");
        a.save_page_text(file, 1, &ocr("Segunda página de B, lida em A"))
            .unwrap();
    });
    with(b_kinds, || {
        let id = attachment(&b, "a1.txt");
        b.update_attachment_description(id, "B viu A").unwrap();
    });
    both(&mut a, &mut b);
    both(&mut a, &mut b);
    (with(a_kinds, || outcome(&a)), with(b_kinds, || outcome(&b)))
}

/// The same builds, every pair in both roles, give the same outcome on both
/// devices, with no card: 0.52.0 (no file kind mapped), 0.53.0 (tasks too)
/// and this build.
///
/// Guard on `e7a4c72` for what exists today; it is the gate every later
/// step keeps (F3.2 review F2).
#[test]
fn f33_prefix_matrix_folder() {
    let reference = folder_cell(None, None);
    assert_eq!(reference.0, reference.1, "A and B agree");
    assert_eq!(reference.0.cards, 0, "{:?}", reference.0);
    assert_eq!(reference.0.attachments["a1.txt"].0, "B viu A");
    assert_eq!(reference.0.attachments["b1.txt"].0, "A viu B");
    assert_eq!(reference.0.attachments["a1.txt"].1, "Anexo A");
    assert_eq!(reference.0.attachments["b1.txt"].1, "Anexo B");
    assert_eq!(reference.0.pages["PDF A"], "Página de A");
    assert_eq!(reference.0.pages["PDF B"], "Página de B");
    let sets: [Option<&[&'static str]>; 3] = [Some(V52), Some(V53), None];
    for a in sets {
        for b in sets {
            if a.is_some() == b.is_some() {
                continue;
            }
            let cell = folder_cell(a, b);
            let name = |k: Option<&[&str]>| k.map_or("esta".to_owned(), |k| k.len().to_string());
            assert_eq!(cell.0, reference.0, "A in cell ({}, {})", name(a), name(b));
            assert_eq!(cell.1, reference.1, "B in cell ({}, {})", name(a), name(b));
        }
    }
}

/// One cell of the team matrix: the client and the main computer of builds
/// that map `client` and `host`. Both attach a file at the same number (the
/// client offline, with a PDF and its page text, and a description of the
/// host's attachment), then the client reads the page of the host's PDF and
/// the host describes the client's attachment.
fn team_cell(client: Option<&[&'static str]>, host: Option<&[&'static str]>) -> (Out, Out) {
    let mut t = Team::new();
    let _kinds = HostKinds(t.db.clone());
    crate::mapper::hooks::host_addressed(&t.db, host);
    let sync = |t: &mut Team| with(client, || t.client.sync_from_host(false).unwrap());
    sync(&mut t);
    sync(&mut t);
    let doc = document(&t.host);
    with(host, || {
        t.host
            .add_attachment(Owner::Document(doc), "h1.txt", "", b"Anexo H1")
            .unwrap();
        let (file, ..) = import_pdf(&mut t.host, "PDF H");
        t.host.save_page_text(file, 0, &ocr("Página de H")).unwrap();
    });
    sync(&mut t);
    t.offline();
    with(host, || {
        t.host
            .add_attachment(Owner::Document(doc), "h2.txt", "", b"Anexo H2")
            .unwrap();
    });
    with(client, || {
        let doc = document(&t.client);
        t.client
            .add_attachment(Owner::Document(doc), "c1.txt", "", b"Anexo C")
            .unwrap();
        let (file, ..) = import_pdf(&mut t.client, "PDF C");
        t.client
            .save_page_text(file, 0, &ocr("Página de C"))
            .unwrap();
        let id = attachment(&t.client, "h1.txt");
        t.client
            .update_attachment_description(id, "do cliente")
            .unwrap();
    });
    t.online();
    sync(&mut t);
    sync(&mut t);
    with(client, || {
        let (file, ..) = file_of(&t.client, "PDF H");
        t.client
            .save_page_text(file, 1, &ocr("Segunda página de H, lida no cliente"))
            .unwrap();
    });
    with(host, || {
        let id = attachment(&t.host, "c1.txt");
        t.host
            .update_attachment_description(id, "do principal")
            .unwrap();
    });
    sync(&mut t);
    sync(&mut t);
    let out = (
        with(host, || outcome(&t.host)),
        with(client, || outcome(&t.client)),
    );
    out
}

/// See [`f33_prefix_matrix_folder`], for a team.
#[test]
fn f33_prefix_matrix_team() {
    let reference = team_cell(None, None);
    let (host, client) = &reference;
    assert_eq!(host, client, "host and client agree");
    assert_eq!(client.cards, 0, "{client:?}");
    assert_eq!(host.attachments["h1.txt"].0, "do cliente");
    assert_eq!(host.attachments["c1.txt"].0, "do principal");
    assert_eq!(host.attachments["h2.txt"].1, "Anexo H2");
    assert_eq!(host.pages["PDF H"], "Página de H");
    assert_eq!(host.pages["PDF C"], "Página de C");
    let sets: [Option<&[&'static str]>; 3] = [Some(V52), Some(V53), None];
    for client in sets {
        for host in sets {
            if client.is_some() == host.is_some() {
                continue;
            }
            let cell = team_cell(client, host);
            let name = |k: Option<&[&str]>| k.map_or("esta".to_owned(), |k| k.len().to_string());
            assert_eq!(
                cell.0,
                reference.0,
                "host in cell ({}, {})",
                name(client),
                name(host)
            );
            assert_eq!(
                cell.1,
                reference.1,
                "client in cell ({}, {})",
                name(client),
                name(host)
            );
        }
    }
}

// ----------------------------------------------------------- the proofs --

/// An attachment row with no identity (a failure path) is proved by `Frame`
/// on a build that does not map attachments (0.52.0, 0.53.0) and by
/// `Unprovable` on this build; the `Frame` of the older build still holds at
/// a main computer of this build in the identical frame, and is no card
/// (v2 §2.4: the wire is the same for every level-2 build).
///
/// Guard on `e7a4c72` (the kind is not in `FIRST_ADDRESSED`).
#[test]
fn f33_a_frame_proof_of_an_older_build_holds_in_its_frame() {
    for older in [V52, V53] {
        let mut t = Team::new();
        let doc = document(&t.host);
        t.host
            .add_attachment(Owner::Document(doc), "h.txt", "", b"Anexo H")
            .unwrap();
        with(Some(older), || t.client.sync_from_host(false).unwrap());
        let id = attachment(&t.client, "h.txt");
        t.client
            .conn
            .execute(
                "DELETE FROM item_ident WHERE kind='attachment' AND row_id=?1",
                [id],
            )
            .unwrap();
        t.offline();
        with(Some(older), || {
            t.client
                .update_attachment_description(id, "conferido")
                .unwrap()
        });
        let queued = t.client.list_offline_outbox().unwrap().pop().unwrap();
        assert_eq!(queued.refs.unwrap().mutation[0].proof, Proof::Frame);
        t.online();
        with(Some(older), || t.client.sync_from_host(false).unwrap());
        assert_eq!(
            t.cards(),
            0,
            "no card for the proof of {} kinds",
            older.len()
        );
        assert_eq!(outcome(&t.host).attachments["h.txt"].0, "conferido");
    }
    // This build proves the same row by no number.
    let mut t = Team::new();
    let doc = document(&t.host);
    t.host
        .add_attachment(Owner::Document(doc), "h.txt", "", b"Anexo H")
        .unwrap();
    t.client.sync_from_host(false).unwrap();
    let id = attachment(&t.client, "h.txt");
    t.client
        .conn
        .execute(
            "DELETE FROM item_ident WHERE kind='attachment' AND row_id=?1",
            [id],
        )
        .unwrap();
    t.offline();
    t.client
        .update_attachment_description(id, "conferido")
        .unwrap();
    let queued = t.client.list_offline_outbox().unwrap().pop().unwrap();
    assert_eq!(queued.refs.unwrap().mutation[0].proof, Proof::Unprovable);
}
