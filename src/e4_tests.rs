//! E4 of the 0.54: the portable copy in streaming, format 2 (RF14). Tests
//! only.
//!
//! The library is far smaller than 200 MB here: the size of the blocks is
//! given to the writer (the header carries it, so the reader follows), and
//! the memory is measured with a counting allocator (`mem_probe`) against the
//! size of the library, not with a file of the real size.

use crate::mem_probe::peak_of;
use crate::portable_copy::{self, Header};
use crate::portable_stream::{Reader, Writer};
use crate::recovery::Place;
use crate::sharedfolder::PORTABLE_MAGIC;
use crate::storage::Store;
use chrono::NaiveDateTime;
use std::io::Cursor;
use std::path::{Path, PathBuf};

const PASSWORD: &str = "senha longa da copia";
const PDF: &[u8] = include_bytes!("../tests/fixtures/document.pdf");

fn capture(number: &str) -> crate::model::Capture {
    let mut c = crate::model::sample_capture();
    c.document_number = number.into();
    c.source_url = format!(
        "https://www.sigadoc.mt.gov.br/sigaex/app/expediente/doc?sigla={}",
        number.replace('/', "%2F")
    );
    c
}

fn now() -> NaiveDateTime {
    NaiveDateTime::parse_from_str("2026-11-22 10:15:00", "%Y-%m-%d %H:%M:%S").unwrap()
}

fn folders(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// `size` bytes of a PDF-looking attachment that differs from every other
/// `seed` (so no two share a hash).
fn attachment_bytes(seed: u64, size: usize) -> Vec<u8> {
    let mut bytes = b"%PDF-1.4\n".to_vec();
    let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    while bytes.len() < size {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        bytes.extend_from_slice(&state.to_le_bytes());
    }
    bytes.truncate(size);
    bytes
}

/// A library of `documents` documents with one attachment of `size` bytes
/// each, plus one record with a PDF of the fixture (with its text).
fn library(db: &Path, documents: usize, size: usize) {
    use base64::Engine;
    let mut store = Store::open(db).unwrap();
    for n in 0..documents {
        let receipt = store
            .import_capture(&capture(&format!("SEFAZ-PRO-2026/{:05}", n + 1)))
            .unwrap();
        store
            .add_attachment(
                crate::attachments::Owner::Document(receipt.document_id),
                &format!("anexo{n}.pdf"),
                "anexo de teste",
                &attachment_bytes(n as u64 + 1, size),
            )
            .unwrap();
    }
    let mut record = capture("SEFAZ-PRO-2026/90001");
    let url = "https://www.sigadoc.mt.gov.br/arquivos/teste.pdf".to_owned();
    record.references.push(crate::model::DocumentReference {
        label: "PDF de teste".into(),
        url: url.clone(),
        kind: "attachment".into(),
    });
    store
        .import_bundle(
            &record,
            &[crate::files::FileInput {
                url,
                data_base64: base64::engine::general_purpose::STANDARD.encode(PDF),
            }],
        )
        .unwrap();
}

fn plenty(_: &Path) -> std::io::Result<u64> {
    Ok(u64::MAX / 2)
}

/// A main folder with `library`, a copy exported at `block` bytes per block,
/// and an empty folder of another computer to import into.
struct Setup {
    _dir: tempfile::TempDir,
    db: PathBuf,
    file: PathBuf,
    elsewhere: PathBuf,
    place: Place,
}

fn setup(documents: usize, size: usize, block: usize) -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("PonteProj");
    std::fs::create_dir_all(&home).unwrap();
    let db = crate::paths::db_path_in(&home);
    library(&db, documents, size);
    let file = dir.path().join("acervo.pontecopia");
    portable_copy::export_tuned(&db, &file, PASSWORD, block, &plenty, &|| {}).unwrap();
    let elsewhere = dir.path().join("outro").join("PonteProj");
    std::fs::create_dir_all(&elsewhere).unwrap();
    let place = Place::new(Some(&elsewhere), &elsewhere);
    Setup {
        _dir: dir,
        db,
        file,
        elsewhere,
        place,
    }
}

impl Setup {
    fn siblings(&self) -> Vec<String> {
        folders(self.elsewhere.parent().unwrap())
    }
    fn export_again(&self, name: &str, block: usize) -> PathBuf {
        let path = self._dir.path().join(name);
        portable_copy::export_tuned(&self.db, &path, PASSWORD, block, &plenty, &|| {}).unwrap();
        path
    }
    fn import(&self, file: &Path) -> anyhow::Result<crate::recovery::Built> {
        portable_copy::import(file, PASSWORD, &self.place, now())
    }
    /// The file `bytes` under a name of its own, apart from the folders.
    fn bad(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let dir = self._dir.path().join("ruins");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }
}

/// Where the body starts, the block size and the plain bytes of the header
/// line of a format 2 file.
fn layout(bytes: &[u8]) -> (usize, usize, serde_json::Value) {
    assert!(bytes.starts_with(PORTABLE_MAGIC));
    let rest = &bytes[PORTABLE_MAGIC.len()..];
    let end = rest.iter().position(|b| *b == b'\n').unwrap();
    let header: serde_json::Value = serde_json::from_slice(&rest[..end]).unwrap();
    let block = header["bloco"].as_u64().unwrap() as usize;
    (PORTABLE_MAGIC.len() + end + 1, block + 16, header)
}

fn assert_refused_and_nothing_visible(setup: &Setup, file: &Path, what: &str) {
    let before = setup.siblings();
    let error = setup.import(file).err().unwrap_or_else(|| {
        panic!("{what}: a cópia foi aceita");
    });
    let text = error.to_string();
    assert!(
        text.contains("Nada foi criado") || text.contains("Senha incorreta"),
        "{what}: {text}"
    );
    assert_eq!(setup.siblings(), before, "{what}: algo ficou visível");
}

/// RF14, memory: the library is read and written item by item. A library
/// of some 48 MB is exported and imported with the heap, at its peak, a
/// fraction of the library, whatever the file's size.
#[test]
fn e4_round_trip_300mb_bounded_memory() {
    let s = setup_for_memory();
    let library_bytes = std::fs::metadata(&s.file).unwrap().len() as usize;
    assert!(library_bytes > 48 * 1024 * 1024, "{library_bytes}");
    let header = layout(&std::fs::read(&s.file).unwrap()).2;
    assert_eq!(header["formato"], 2);
    assert_eq!(header["bloco"], 64 * 1024);

    // Export again, measured (the setup's was not).
    let again = s._dir.path().join("medida.pontecopia");
    let (result, export_peak) = peak_of(|| {
        portable_copy::export_tuned(&s.db, &again, PASSWORD, 64 * 1024, &plenty, &|| {})
    });
    result.unwrap();
    let (built, import_peak) = peak_of(|| s.import(&s.file));
    let built = built.unwrap();
    eprintln!(
        "e4 memória: arquivo {library_bytes}, exportar {export_peak}, importar {import_peak}"
    );
    // The probe sees what it should: a buffer of 5 MB is 5 MB.
    let (_, probe) = peak_of(|| std::hint::black_box(vec![1u8; 5 * 1024 * 1024]).len());
    assert!(probe >= 5 * 1024 * 1024, "{probe}");
    let limit = 16 * 1024 * 1024;
    assert!(
        export_peak < limit,
        "exportar segurou {export_peak} bytes de uma cópia de {library_bytes}"
    );
    assert!(
        import_peak < limit,
        "importar segurou {import_peak} bytes de uma cópia de {library_bytes}"
    );

    // And nothing was lost.
    let before = Store::open(&s.db).unwrap();
    let after = Store::open(&crate::paths::db_path_in(&built.folder)).unwrap();
    let (a, b) = (
        before.export_snapshot().unwrap(),
        after.export_snapshot().unwrap(),
    );
    assert_eq!(
        serde_json::to_value(&a.attachments).unwrap(),
        serde_json::to_value(&b.attachments).unwrap()
    );
    assert_eq!(a.attachments.len(), 24);
    assert_eq!(
        serde_json::to_value(&a.files_meta).unwrap(),
        serde_json::to_value(&b.files_meta).unwrap()
    );
    assert_eq!(a.files_meta.len(), 1);
    assert_eq!(
        serde_json::to_value(&a.page_texts).unwrap(),
        serde_json::to_value(&b.page_texts).unwrap()
    );
    for row in &a.attachments {
        assert_eq!(
            before.attachment_bytes(row.id).unwrap().1,
            after.attachment_bytes(row.id).unwrap().1
        );
    }
    for meta in &a.files_meta {
        assert_eq!(
            before.pdf_bytes(meta.id, meta.capture_id).unwrap(),
            after.pdf_bytes(meta.id, meta.capture_id).unwrap()
        );
        assert_eq!(after.pdf_bytes(meta.id, meta.capture_id).unwrap(), PDF);
    }
}

fn setup_for_memory() -> Setup {
    setup(24, 2 * 1024 * 1024, 64 * 1024)
}

/// RF14, strict end and position: a truncated stream (at a block boundary
/// and inside a block), two blocks swapped, a block (and a header) of another
/// copy put in, and bytes after the last block (a stray byte, a whole extra
/// block, a copy of a valid block) are all refused, and nothing is created:
/// no library in the list and no assembly folder left.
#[test]
fn e4_truncated_reordered_swapped_or_trailing_refused_before_anything_visible() {
    let s = setup(3, 5000, 4096);
    let bytes = std::fs::read(&s.file).unwrap();
    let (start, raw, _) = layout(&bytes);
    let blocks = (bytes.len() - start).div_ceil(raw);
    assert!(blocks > 6, "{blocks}");
    // The intact copy imports (and is removed from the list afterwards).
    let ok = s.import(&s.file).unwrap();
    std::fs::remove_dir_all(&ok.folder).unwrap();

    // Truncated: the last block gone (at a boundary), half a block gone.
    let last_len = bytes.len() - (start + (blocks - 1) * raw);
    let cut_boundary = bytes[..bytes.len() - last_len].to_vec();
    let cut_inside = bytes[..bytes.len() - last_len / 2 - 1].to_vec();
    let cut_header_only = bytes[..start].to_vec();
    for (name, data) in [
        ("cortada-no-limite", cut_boundary),
        ("cortada-no-meio", cut_inside),
        ("so-cabecalho", cut_header_only),
    ] {
        let path = s.bad(&format!("{name}.pontecopia"), &data);
        assert_refused_and_nothing_visible(&s, &path, name);
    }

    // Reordered: blocks 1 and 2 swapped.
    let mut reordered = bytes.clone();
    let (one, two) = (start + raw, start + 2 * raw);
    let first: Vec<u8> = bytes[one..one + raw].to_vec();
    reordered[one..one + raw].copy_from_slice(&bytes[two..two + raw]);
    reordered[two..two + raw].copy_from_slice(&first);
    let path = s.bad("trocada.pontecopia", &reordered);
    assert_refused_and_nothing_visible(&s, &path, "blocos trocados de lugar");

    // Swapped between files: the same library, the same password, another
    // export (another salt and another nonce prefix).
    let other = std::fs::read(s.export_again("outra.pontecopia", 4096)).unwrap();
    let (other_start, other_raw, _) = layout(&other);
    assert_eq!(other_raw, raw);
    let mut swapped = bytes.clone();
    let at = start + 3 * raw;
    let from = other_start + 3 * other_raw;
    swapped[at..at + raw].copy_from_slice(&other[from..from + raw]);
    let path = s.bad("bloco-de-outro.pontecopia", &swapped);
    assert_refused_and_nothing_visible(&s, &path, "bloco de outro arquivo");
    // The header of the other file over the body of this one, and the other
    // way round.
    let mut header_swapped = other[..other_start].to_vec();
    header_swapped.extend_from_slice(&bytes[start..]);
    let path = s.bad("cabecalho-de-outro.pontecopia", &header_swapped);
    assert_refused_and_nothing_visible(&s, &path, "cabeçalho de outro arquivo");

    // Trailing bytes after the last block.
    let mut one_byte = bytes.clone();
    one_byte.push(0);
    let mut whole_block = bytes.clone();
    whole_block.extend(std::iter::repeat_n(0u8, raw));
    let mut repeated = bytes.clone();
    repeated.extend_from_slice(&bytes[start..start + raw]);
    let mut repeated_last = bytes.clone();
    repeated_last.extend_from_slice(&bytes[bytes.len() - last_len..]);
    for (name, data) in [
        ("um-byte-a-mais", one_byte),
        ("bloco-inteiro-a-mais", whole_block),
        ("bloco-valido-repetido", repeated),
        ("ultimo-bloco-repetido", repeated_last),
    ] {
        let path = s.bad(&format!("{name}.pontecopia"), &data);
        assert_refused_and_nothing_visible(&s, &path, name);
    }
}

/// Critique S8: the last block altered. The verification of the whole stream
/// comes before anything is published, so no library appears in the list and
/// no assembly folder is left. And a failure after the mounting began (here
/// forced, with the library already filled) takes the assembly folder away.
#[test]
fn e4_last_block_bad_leaves_no_library() {
    let s = setup(3, 5000, 4096);
    let mut bytes = std::fs::read(&s.file).unwrap();
    let at = bytes.len() - 5;
    bytes[at] ^= 0x01;
    let path = s.bad("ultimo-bloco.pontecopia", &bytes);
    assert_refused_and_nothing_visible(&s, &path, "último bloco alterado");

    // A wrong password: the same.
    let before = s.siblings();
    let error = portable_copy::import(&s.file, "outra senha qualquer", &s.place, now())
        .unwrap_err()
        .to_string();
    assert!(error.contains("Senha incorreta"), "{error}");
    assert_eq!(s.siblings(), before);

    // A failure while the library is being mounted.
    let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
    let sink = seen.clone();
    let parent = s.elsewhere.parent().unwrap().to_path_buf();
    portable_copy::AFTER_APPLY.with(|hook| {
        *hook.borrow_mut() = Some(Box::new(move |folder| {
            // The assembly folder exists, under its private name, and it is
            // the only thing that is new in the place.
            sink.borrow_mut()
                .push(folder.file_name().unwrap().to_string_lossy().into_owned());
            assert!(folder.is_dir());
            assert_eq!(folders(&parent).len(), 2, "{:?}", folders(&parent));
            anyhow::bail!("falha forçada durante a montagem")
        }));
    });
    let outcome = s.import(&s.file);
    portable_copy::AFTER_APPLY.with(|hook| *hook.borrow_mut() = None);
    let error = outcome.err().unwrap().to_string();
    assert!(error.contains("falha forçada"), "{error}");
    let names = seen.borrow();
    assert_eq!(names.len(), 1);
    assert!(names[0].ends_with(".montando"), "{names:?}");
    assert_eq!(s.siblings(), before, "a pasta de montagem ficou");
}

/// RF14: a new salt and a new nonce prefix in every file, so a new key and
/// no nonce in common, even for the same library and the same password.
#[test]
fn e4_two_exports_same_password_different_keys_and_nonces() {
    let s = setup(2, 3000, 4096);
    let second = s.export_again("segunda.pontecopia", 4096);
    let a = std::fs::read(&s.file).unwrap();
    let b = std::fs::read(&second).unwrap();
    let ((start_a, raw, ha), (start_b, _, hb)) = (layout(&a), layout(&b));
    for h in [&ha, &hb] {
        assert_eq!(h["formato"], 2);
        assert_eq!(h["bloco"], 4096);
        assert_eq!(h["kdf"]["nome"], "PBKDF2-SHA256");
        assert_eq!(h["kdf"]["iteracoes"], 600_000);
    }
    use base64::Engine;
    let decode = |h: &serde_json::Value, key: &str| {
        base64::engine::general_purpose::STANDARD
            .decode(h[key].as_str().unwrap())
            .unwrap()
    };
    assert_eq!(decode(&ha, "sal").len(), 16);
    assert_eq!(decode(&hb, "sal").len(), 16);
    assert_ne!(decode(&ha, "sal"), decode(&hb, "sal"));
    assert_eq!(decode(&ha, "nonce").len(), 7);
    assert_eq!(decode(&hb, "nonce").len(), 7);
    assert_ne!(decode(&ha, "nonce"), decode(&hb, "nonce"));
    // The same first block of plain content, a different block on the disk.
    assert_ne!(a[start_a..start_a + raw], b[start_b..start_b + raw]);
    // Both open.
    for file in [&s.file, &second] {
        let built = s.import(file).unwrap();
        std::fs::remove_dir_all(built.folder).unwrap();
    }
}

/// A copy of format 1 (what a 0.53 writes) is still read.
#[test]
fn e4_reads_format_1() {
    let s = setup(2, 3000, 4096);
    let old = s._dir.path().join("antiga.pontecopia");
    portable_copy::export_v1(&s.db, &old, PASSWORD).unwrap();
    let bytes = std::fs::read(&old).unwrap();
    let rest = &bytes[PORTABLE_MAGIC.len()..];
    let end = rest.iter().position(|b| *b == b'\n').unwrap();
    let header: Header = serde_json::from_slice(&rest[..end]).unwrap();
    assert_eq!(header.formato, 1);
    let built = s.import(&old).unwrap();
    let before = Store::open(&s.db).unwrap();
    let after = Store::open(&crate::paths::db_path_in(&built.folder)).unwrap();
    let (a, b) = (
        before.export_snapshot().unwrap(),
        after.export_snapshot().unwrap(),
    );
    assert_eq!(a.attachments.len(), 2);
    assert_eq!(
        serde_json::to_value(&a.attachments).unwrap(),
        serde_json::to_value(&b.attachments).unwrap()
    );
    for row in &a.attachments {
        assert_eq!(
            before.attachment_bytes(row.id).unwrap().1,
            after.attachment_bytes(row.id).unwrap().1
        );
    }
    assert_eq!(b.files_meta.len(), 1);
    // A damaged format 1 copy is still refused, as before.
    let mut damaged = bytes.clone();
    let middle = damaged.len() / 2;
    damaged[middle] ^= 1;
    let path = s.bad("antiga-danificada.pontecopia", &damaged);
    assert_refused_and_nothing_visible(&s, &path, "formato 1 danificado");
}

/// The reader of the 0.52 and 0.53 (verbatim from `portable_copy::open` of
/// `v0.53.0`, up to and including the decryption), run on a file.
fn reader_of_0_53(bytes: &[u8], password: &str) -> anyhow::Result<()> {
    use anyhow::{ensure, Context};
    use base64::{engine::general_purpose::STANDARD, Engine};
    const FORMAT: u32 = 1;
    const NONCE_BYTES: usize = 12;
    const DAMAGED: &str = "A cópia portátil está incompleta ou danificada (o arquivo terminou de ser copiado?). Nada foi criado.";
    let mut bytes = bytes.to_vec();
    ensure!(bytes.starts_with(PORTABLE_MAGIC), "não é cópia portátil");
    let rest = &bytes[PORTABLE_MAGIC.len()..];
    let line_end = rest
        .iter()
        .take(64 * 1024)
        .position(|b| *b == b'\n')
        .context(DAMAGED)?;
    let header_bytes = &rest[..line_end];
    let header: Header = serde_json::from_slice(header_bytes).context(DAMAGED)?;
    ensure!(
        header.formato == FORMAT,
        "Esta cópia portátil foi gravada por uma versão mais nova do Ponte. Atualize o Ponte e tente de novo. Nada foi criado."
    );
    ensure!(
        header.esquema <= crate::storage::SCHEMA_VERSION,
        "Esta cópia portátil foi feita por uma versão mais nova do Ponte (versão {} do acervo; este Ponte conhece até a {}). Atualize o Ponte e tente de novo. Nada foi criado.",
        header.esquema,
        crate::storage::SCHEMA_VERSION
    );
    let salt = STANDARD.decode(&header.sal).context(DAMAGED)?;
    let nonce = STANDARD.decode(&header.nonce).context(DAMAGED)?;
    ensure!(nonce.len() == NONCE_BYTES, DAMAGED);
    let header_bytes = header_bytes.to_vec();
    let body_start = PORTABLE_MAGIC.len() + line_end + 1;
    bytes.drain(..body_start);
    let key = ring::aead::LessSafeKey::new(
        ring::aead::UnboundKey::new(
            &ring::aead::AES_256_GCM,
            &crate::sharedfolder::derive_key(password, &salt),
        )
        .map_err(|_| anyhow::anyhow!("Senha da cópia portátil inválida."))?,
    );
    let nonce = ring::aead::Nonce::try_assume_unique_for_key(&nonce)
        .map_err(|_| anyhow::anyhow!(DAMAGED))?;
    key.open_in_place(nonce, ring::aead::Aad::from(&header_bytes), &mut bytes)
        .map_err(|_| anyhow::anyhow!("Senha incorreta, ou a cópia portátil está danificada."))?;
    Ok(())
}

/// A 0.52 or 0.53 that meets a format 2 copy of up to 512 MB (above that they
/// refuse by the size, which the reader below leaves out) refuses it cleanly,
/// asking for an update, without opening anything. (The reader below is theirs; the
/// header of format 2 carries every field it requires, so it gets as far as
/// the format.)
#[test]
fn e4_a_0_53_reader_refuses_format_2_asking_to_update() {
    let s = setup(2, 3000, 4096);
    let bytes = std::fs::read(&s.file).unwrap();
    let error = reader_of_0_53(&bytes, PASSWORD).unwrap_err().to_string();
    assert!(error.contains("versão mais nova"), "{error}");
    assert!(error.contains("Atualize o Ponte"), "{error}");
    assert!(error.contains("Nada foi criado"), "{error}");
    // The control: the same reader opens a copy of format 1.
    let old = s._dir.path().join("antiga.pontecopia");
    portable_copy::export_v1(&s.db, &old, PASSWORD).unwrap();
    reader_of_0_53(&std::fs::read(&old).unwrap(), PASSWORD).unwrap();
}

/// A header of format 2 that asks for what this reader will not do (a block
/// of absurd size, other key-derivation parameters, a number of blocks that
/// cannot be) is refused before any key is derived or any buffer made.
#[test]
fn e4_a_header_with_odd_parameters_is_refused() {
    let s = setup(2, 3000, 4096);
    let bytes = std::fs::read(&s.file).unwrap();
    let (start, _, header) = layout(&bytes);
    let edits: Vec<(&str, serde_json::Value)> = vec![
        ("bloco", serde_json::json!(0)),
        ("bloco", serde_json::json!(16)),
        ("bloco", serde_json::json!(1u64 << 31)),
        (
            "kdf",
            serde_json::json!({"nome":"PBKDF2-SHA256","iteracoes":4_000_000_000u64}),
        ),
        (
            "kdf",
            serde_json::json!({"nome":"PBKDF2-SHA256","iteracoes":1}),
        ),
        (
            "kdf",
            serde_json::json!({"nome":"scrypt","iteracoes":600_000}),
        ),
        ("nonce", serde_json::json!("AAAA")),
        ("sal", serde_json::json!("AAAA")),
        ("formato", serde_json::json!(3)),
        ("esquema", serde_json::json!(999)),
    ];
    let intact: crate::portable_stream::Header2 = serde_json::from_value(header.clone()).unwrap();
    intact.check().unwrap();
    for (n, (key, value)) in edits.into_iter().enumerate() {
        let mut edited = header.clone();
        edited[key] = value;
        let parsed: crate::portable_stream::Header2 =
            serde_json::from_value(edited.clone()).unwrap();
        assert!(
            parsed.check().is_err(),
            "{key}: o cabeçalho passou na conferência"
        );
        let mut file = PORTABLE_MAGIC.to_vec();
        file.extend_from_slice(&serde_json::to_vec(&edited).unwrap());
        file.push(b'\n');
        file.extend_from_slice(&bytes[start..]);
        let path = s.bad(&format!("cabecalho-{n}.pontecopia"), &file);
        let before = s.siblings();
        let error = s.import(&path).err().unwrap().to_string();
        assert!(error.contains("Nada foi criado"), "{key}: {error}");
        assert_eq!(s.siblings(), before);
    }
}

/// The limit is the free space, checked before anything is written: on the
/// volume of the file to write (the library's size plus a margin), and, on
/// import, on the volume of the folder to create (about twice the file).
#[test]
fn e4_free_space_is_checked_before_writing_or_creating() {
    let s = setup(3, 200 * 1024, 4096);
    // Export: not enough space.
    let out = s._dir.path().join("nova.pontecopia");
    let tiny = |_: &Path| Ok(1024 * 1024);
    let error = portable_copy::export_tuned(&s.db, &out, PASSWORD, 4096, &tiny, &|| {})
        .unwrap_err()
        .to_string();
    assert!(error.contains("espaço"), "{error}");
    assert!(error.contains("Nada foi gravado"), "{error}");
    assert!(!out.exists());
    assert!(folders(s._dir.path()).iter().all(|n| !n.ends_with(".tmp")));
    // A volume that cannot be measured is a refusal, not a guess.
    let unknown = |_: &Path| Err(std::io::Error::other("sem resposta"));
    let error = portable_copy::export_tuned(&s.db, &out, PASSWORD, 4096, &unknown, &|| {})
        .unwrap_err()
        .to_string();
    assert!(error.contains("espaço"), "{error}");
    assert!(!out.exists());
    // Enough: it goes.
    portable_copy::export_tuned(&s.db, &out, PASSWORD, 4096, &plenty, &|| {}).unwrap();
    // The volume asked is the one of the destination.
    let asked = std::cell::RefCell::new(Vec::<PathBuf>::new());
    let record = |p: &Path| {
        asked.borrow_mut().push(p.to_path_buf());
        Ok(u64::MAX / 2)
    };
    let again = s._dir.path().join("de-novo.pontecopia");
    portable_copy::export_tuned(&s.db, &again, PASSWORD, 4096, &record, &|| {}).unwrap();
    assert_eq!(asked.borrow().as_slice(), [s._dir.path().to_path_buf()]);

    // Import: not enough space, nothing created, the file untouched.
    let before = s.siblings();
    let sealed = std::fs::read(&s.file).unwrap();
    let error = portable_copy::import_tuned(&s.file, PASSWORD, &s.place, now(), &tiny)
        .err()
        .unwrap()
        .to_string();
    assert!(error.contains("espaço"), "{error}");
    assert!(error.contains("Nada foi criado"), "{error}");
    assert_eq!(s.siblings(), before);
    assert_eq!(std::fs::read(&s.file).unwrap(), sealed);
    let asked = std::cell::RefCell::new(Vec::<PathBuf>::new());
    let record = |p: &Path| {
        asked.borrow_mut().push(p.to_path_buf());
        Ok(u64::MAX / 2)
    };
    let built = portable_copy::import_tuned(&s.file, PASSWORD, &s.place, now(), &record).unwrap();
    assert_eq!(
        asked.borrow().as_slice(),
        [s.elsewhere.parent().unwrap().to_path_buf()]
    );
    assert!(built.folder.is_dir());
}

/// An export that fails after it began writing (here, an attachment that
/// cannot be read) leaves no file under the name and no temporary file.
#[test]
fn e4_export_failing_midway_leaves_no_file() {
    let s = setup(4, 3000, 4096);
    {
        let store = Store::open_service(&s.db).unwrap();
        let last: i64 = store
            .conn
            .query_row("SELECT max(id) FROM attachments", [], |r| r.get(0))
            .unwrap();
        store
            .conn
            .execute(
                "UPDATE attachments SET payload=x'00112233' WHERE id=?1",
                [last],
            )
            .unwrap();
    }
    let out = s._dir.path().join("quebrada.pontecopia");
    let before = folders(s._dir.path());
    let error = portable_copy::export_tuned(&s.db, &out, PASSWORD, 4096, &plenty, &|| {});
    assert!(error.is_err());
    assert!(!out.exists());
    assert_eq!(folders(s._dir.path()), before);
}

/// The stream on its own, at the edges of the block: a content of 1 byte,
/// one byte short of a block, exactly one block, one byte over, several
/// whole blocks and several and a bit. Each reads back the same and ends
/// strictly; one block more or less at the end is refused.
#[test]
fn e4_stream_block_boundaries() {
    const BLOCK: usize = 1024;
    for size in [1, BLOCK - 1, BLOCK, BLOCK + 1, 3 * BLOCK, 3 * BLOCK + 7] {
        let plain: Vec<u8> = (0..size).map(|n| (n * 7 + 3) as u8).collect();
        let mut writer = Writer::create(
            Cursor::new(Vec::new()),
            PASSWORD,
            21,
            "2026-12-01T00:00:00Z",
            "t",
            1,
            BLOCK,
        )
        .unwrap();
        for piece in plain.chunks(333) {
            writer.put(piece).unwrap();
        }
        let (cursor, written) = writer.finish().unwrap();
        let file = cursor.into_inner();
        assert_eq!(written as usize, file.len(), "{size}");

        let mut reader = Reader::open(Cursor::new(file.clone()), PASSWORD).unwrap();
        reader.verify_all().unwrap();
        reader.rewind().unwrap();
        let mut back = vec![0u8; size];
        reader.read_exact(&mut back).unwrap();
        assert_eq!(back, plain, "{size}");
        assert!(reader.at_end().unwrap(), "{size}");
        // Asking for one byte more than there is: refused.
        reader.rewind().unwrap();
        let mut more = vec![0u8; size + 1];
        assert!(reader.read_exact(&mut more).is_err(), "{size}");

        // A byte after the end, and the last block missing.
        let mut trailing = file.clone();
        trailing.push(0);
        let mut reader = Reader::open(Cursor::new(trailing), PASSWORD).unwrap();
        assert!(reader.verify_all().is_err(), "{size}: byte a mais");
        let (start, raw, _) = layout(&file);
        let blocks = (file.len() - start).div_ceil(raw);
        let last_len = file.len() - (start + (blocks - 1) * raw);
        let missing = file[..file.len() - last_len].to_vec();
        if let Ok(mut reader) = Reader::open(Cursor::new(missing), PASSWORD) {
            assert!(reader.verify_all().is_err(), "{size}: sem o último");
        }
    }
}

/// The library mounted from the stream goes through the strict check of E2
/// before it is given its name: with the bytes of an attachment replaced by
/// others (after the apply, which checks them by hash, and before the check),
/// the import is refused and nothing is left.
#[test]
fn e4_the_mounted_library_goes_through_the_strict_check_before_it_is_visible() {
    let s = setup(2, 3000, 4096);
    let before = s.siblings();
    portable_copy::AFTER_APPLY.with(|hook| {
        *hook.borrow_mut() = Some(Box::new(|folder| {
            let conn = crate::recovery::open_raw(&crate::paths::db_path_in(folder))?;
            let changed = conn.execute(
                "UPDATE attachments SET payload=?1",
                [crate::protection::seal(b"outros bytes, de outro tamanho")?],
            )?;
            assert_eq!(changed, 2);
            Ok(())
        }));
    });
    let outcome = s.import(&s.file);
    portable_copy::AFTER_APPLY.with(|hook| *hook.borrow_mut() = None);
    let error = outcome.err().unwrap().to_string();
    assert!(error.contains("não conta como cópia boa"), "{error}");
    assert_eq!(s.siblings(), before);
    // Without the interference it is a good copy and gets its name.
    let built = s.import(&s.file).unwrap();
    assert!(built.folder.is_dir());
    assert!(!built.folder.to_string_lossy().ends_with(".montando"));
}
