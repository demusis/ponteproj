//! F3.4 of Frente F (atendimentos, lots and examples addressed by identity):
//! what a number held by a screen or a queued change still names after an
//! exchange that crosses the numbers of two devices. The sample record of
//! the harness has an atendimento of its own on every device; the tests
//! leave it out and look at the ones they make.
use crate::attachments::Owner;
use crate::f31a2_tests::sync;
use crate::f3a2_tests::two;
use crate::saiop::{RawSpreadsheetRow, SaiopAttendance, SaiopImportPreview};
use crate::storage::Store;
use crate::work_templates::{Example, Scope, WorkTemplate};

/// A lot of one row, imported as a person does (the change is queued where
/// the library queues): the row is not edited, so undoing the lot removes it.
pub(crate) fn batch(store: &mut Store, file: &str, sha: char, subject: &str) -> i64 {
    let mut row = SaiopAttendance::new_manual();
    row.subject = subject.into();
    row.source_row = Some(2);
    row.human_edited = false;
    let raw = RawSpreadsheetRow {
        sheet_name: "Processos".into(),
        row_number: 2,
        cells: Default::default(),
        formulas: Default::default(),
    };
    store
        .commit_saiop_import(&SaiopImportPreview {
            file_name: file.into(),
            file_sha256: sha.to_string().repeat(64),
            sheet_name: "Processos".into(),
            headers: Vec::new(),
            items: vec![(row, raw)],
            ignored_formula_rows: 0,
            repeated_references: 0,
            flagged_count: 0,
            linked_documents: 0,
            tramitado_keep_open: false,
            already_registered: vec![None],
        })
        .unwrap()
        .id
}

/// The atendimentos the test made (not the one of the sample record), by
/// subject.
fn made(store: &Store) -> Vec<(String, Option<i64>)> {
    let mut rows: Vec<_> = store
        .list_saiop_attendances()
        .unwrap()
        .into_iter()
        .filter(|a| a.document_id.is_none())
        .map(|a| (a.subject, a.batch_id))
        .collect();
    rows.sort();
    rows
}

/// Two devices make an atendimento at the same number, exchange, and one
/// removes the one it made, through the number it kept for it: only that
/// one goes, on both devices.
#[test]
fn removing_an_attendance_held_across_sync_removes_only_that_attendance() {
    let (_dir, _path, mut a, mut b) = two();
    let mut a_row = SaiopAttendance::new_manual();
    a_row.subject = "Atendimento de A".into();
    let mut b_row = SaiopAttendance::new_manual();
    b_row.subject = "Atendimento de B".into();
    let a_id = a.save_saiop_attendance(&a_row, None).unwrap();
    let held = b.save_saiop_attendance(&b_row, None).unwrap();
    assert_eq!(a_id, held, "both offline copies assigned the same number");
    sync(&mut a);
    sync(&mut b);
    assert_eq!(made(&b).len(), 2, "B has both");
    crate::f6c_tests::delete_attendance_for_good(&mut b, held);
    sync(&mut b);
    sync(&mut a);

    for store in [&a, &b] {
        assert_eq!(made(store), vec![("Atendimento de A".to_owned(), None)]);
    }
}

/// The same for a lot: undoing the one a device made, through the number it
/// kept for it, removes that lot and its row only.
#[test]
fn undoing_a_batch_held_across_sync_keeps_the_other_batch() {
    let (_dir, _path, mut a, mut b) = two();
    let a_id = batch(&mut a, "A.xlsx", 'a', "Linha de A");
    let held = batch(&mut b, "B.xlsx", 'b', "Linha de B");
    assert_eq!(a_id, held);
    sync(&mut a);
    sync(&mut b);
    assert_eq!(b.undo_saiop_batch(held).unwrap(), (1, 0));
    sync(&mut b);
    sync(&mut a);
    for store in [&a, &b] {
        let batches = store.list_saiop_batches().unwrap();
        assert_eq!(batches.len(), 1);
        assert_eq!(batches[0].file_name, "A.xlsx");
        assert_eq!(
            made(store),
            vec![("Linha de A".to_owned(), Some(batches[0].id))]
        );
    }
}

#[test]
fn an_example_attachment_keeps_its_owner_when_example_numbers_cross() {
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
        store
            .add_attachment(
                Owner::Example(example.id),
                &format!("{label}.txt"),
                "",
                label.as_bytes(),
            )
            .unwrap();
        example.id
    };
    let a_id = make(&mut a, "A");
    let held = make(&mut b, "B");
    assert_eq!(a_id, held);
    sync(&mut a);
    sync(&mut b);
    sync(&mut a);

    for (store, our_number) in [(&a, None), (&b, Some(held))] {
        let examples = store.examples_of(&template.uid).unwrap();
        assert_eq!(examples.len(), 2);
        for label in ["A", "B"] {
            let example = examples
                .iter()
                .find(|e| e.title == format!("Exemplo de {label}"))
                .unwrap();
            if let Some(number) = our_number.filter(|_| label == "B") {
                assert_eq!(example.id, number);
            }
            let files = store.list_attachments(Owner::Example(example.id)).unwrap();
            assert_eq!(files.len(), 1);
            assert_eq!(files[0].name, format!("{label}.txt"));
            assert_eq!(
                store.attachment_bytes(files[0].id).unwrap().1,
                label.as_bytes()
            );
        }
    }
}
