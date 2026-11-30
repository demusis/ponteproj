use crate::attachments::Owner;
use crate::f31a2_tests::sync;
use crate::f3a2_tests::two;
use crate::files::FileInput;
use crate::model::{sample_capture, DocumentReference};
use crate::pdf_reader::PageText;
use crate::storage::Store;
use base64::{engine::general_purpose::STANDARD, Engine};

#[test]
fn an_attachment_held_across_sync_still_names_the_same_bytes() {
    let (_dir, _path, mut a, mut b) = two();
    let a_doc = a.list_documents("").unwrap()[0].id;
    let b_doc = b.list_documents("").unwrap()[0].id;
    let a_owner = Owner::Document(a_doc);
    let b_owner = Owner::Document(b_doc);
    let a_id = a.add_attachment(a_owner, "a.txt", "", b"Anexo A").unwrap();
    let held = b.add_attachment(b_owner, "b.txt", "", b"Anexo B").unwrap();
    assert_eq!(a_id, held, "the offline copies assigned the same number");

    sync(&mut a);
    sync(&mut b);
    assert_eq!(b.attachment_bytes(held).unwrap().1, b"Anexo B");
    b.update_attachment_description(held, "Conferido em B")
        .unwrap();
    sync(&mut b);
    sync(&mut a);

    for (store, owner) in [(&a, a_owner), (&b, b_owner)] {
        let files = store.list_attachments(owner).unwrap();
        assert_eq!(files.len(), 2);
        let a_file = files.iter().find(|file| file.name == "a.txt").unwrap();
        let b_file = files.iter().find(|file| file.name == "b.txt").unwrap();
        assert_eq!(store.attachment_bytes(a_file.id).unwrap().1, b"Anexo A");
        assert_eq!(store.attachment_bytes(b_file.id).unwrap().1, b"Anexo B");
        assert!(a_file.description.is_empty());
        assert_eq!(b_file.description, "Conferido em B");
    }
}

pub(crate) fn import_pdf(store: &mut Store, marker: &str) -> (i64, i64, Vec<u8>) {
    let mut capture = sample_capture();
    capture.request_id = uuid::Uuid::new_v4().to_string();
    capture.text.push_str(marker);
    let url = "https://www.sigadoc.mt.gov.br/sigaex/app/arquivo/exibir?arquivo=TESTEOFI202600042A.pdf&sigla=TESTEOFI202600042A";
    capture.references.push(DocumentReference {
        label: "PDF de teste".into(),
        url: url.into(),
        kind: "original".into(),
    });
    let mut bytes = include_bytes!("../tests/fixtures/document.pdf").to_vec();
    bytes.extend_from_slice(format!("\n% {marker}\n").as_bytes());
    let receipt = store
        .import_bundle(
            &capture,
            &[FileInput {
                url: url.into(),
                data_base64: STANDARD.encode(&bytes),
            }],
        )
        .unwrap();
    let file = store.list_files(receipt.capture_id).unwrap()[0].id;
    (file, receipt.capture_id, bytes)
}

pub(crate) fn ocr(text: &str) -> PageText {
    PageText {
        text: text.into(),
        language: "pt-BR".into(),
        created_at: chrono::Utc::now().to_rfc3339(),
    }
}

#[test]
fn an_ocr_callback_held_across_sync_writes_the_page_of_its_pdf() {
    let (_dir, _path, mut a, mut b) = two();
    let (a_file, _, a_bytes) = import_pdf(&mut a, "PDF A");
    let (held, b_capture, b_bytes) = import_pdf(&mut b, "PDF B");
    assert_eq!(a_file, held, "both offline copies assigned the same number");
    a.save_page_text(a_file, 0, &ocr("Página de A")).unwrap();
    sync(&mut a);
    sync(&mut b);
    assert_eq!(b.pdf_bytes(held, b_capture).unwrap(), b_bytes);
    b.save_page_text(held, 0, &ocr("Página de B")).unwrap();
    sync(&mut b);
    sync(&mut a);

    for store in [&a, &b] {
        let snapshot = store.export_snapshot().unwrap();
        assert_eq!(snapshot.files_meta.len(), 2);
        for file in snapshot.files_meta {
            let bytes = store.pdf_bytes(file.id, file.capture_id).unwrap();
            let text = store.load_page_text(file.id, 0).unwrap().unwrap().text;
            if bytes == a_bytes {
                assert_eq!(text, "Página de A");
            } else {
                assert_eq!(bytes, b_bytes);
                assert_eq!(text, "Página de B");
            }
        }
    }
}
