//! 0.54.1: um aviso de renumeração que esta conta do Windows não abre não
//! impede a cópia de contar como boa (tests only).
//!
//! Os avisos de renumeração são só informativos, e o leitor do programa
//! (`all_renumber_notices`) já pula um aviso que não abre. A conferência da
//! cópia aceita o que o leitor aceita; nada essencial ganha a mesma folga.

use crate::recovery::{self, Place};
use crate::storage::Store;
use chrono::NaiveDateTime;
use rusqlite::types::ValueRef;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

fn now() -> NaiveDateTime {
    NaiveDateTime::parse_from_str("2026-12-08 08:00:00", "%Y-%m-%d %H:%M:%S").unwrap()
}

/// Outra conta do Windows sela com outra chave: o valor tem a marca de
/// selado e não abre aqui (como em `recovery::tests::foreign`).
fn foreign(bytes: &[u8]) -> Vec<u8> {
    let mut sealed = crate::protection::seal(bytes).unwrap();
    let last = sealed.len() - 1;
    sealed[last] ^= 0x5a;
    sealed[20] ^= 0x5a;
    sealed
}

fn notice_json(title: &str) -> Vec<u8> {
    serde_json::to_vec(&crate::renumber::RenumberNotice {
        id: 0,
        uids: vec!["ORG-req-1".into()],
        title: title.into(),
        from: "ORG-001".into(),
        to: "ORG-002".into(),
        at: "2026-12-01T10:00:00Z".into(),
        dismissed: false,
    })
    .unwrap()
}

/// Uma pasta principal com um acervo de um documento, um aviso de
/// renumeração de outra conta (registro nº 1, como o caso relatado) e um
/// aviso desta conta.
fn library_with_foreign_notice(local: &Path) -> (PathBuf, PathBuf) {
    let home = local.join("PonteProj");
    std::fs::create_dir_all(&home).unwrap();
    let db = crate::paths::db_path_in(&home);
    let mut store = Store::open(&db).unwrap();
    store
        .import_capture(&crate::model::sample_capture())
        .unwrap();
    store.ensure_renumber_notices().unwrap();
    store
        .conn
        .execute(
            "INSERT INTO renumber_notices(id,dedup,dismissed,payload) VALUES(1,?1,0,?2)",
            rusqlite::params![
                Sha256::digest(b"aviso-de-outra-conta").to_vec(),
                foreign(&notice_json("Servidor A"))
            ],
        )
        .unwrap();
    store
        .conn
        .execute(
            "INSERT INTO renumber_notices(dedup,dismissed,payload) VALUES(?1,0,?2)",
            rusqlite::params![
                Sha256::digest(b"aviso-desta-conta").to_vec(),
                crate::protection::seal(&notice_json("Servidor B")).unwrap()
            ],
        )
        .unwrap();
    drop(store);
    (home, db)
}

#[test]
fn renumber_aviso_ilegivel_e_pulado_pelo_leitor() {
    let local = tempfile::tempdir().unwrap();
    let (_, db) = library_with_foreign_notice(local.path());
    let store = Store::open(&db).unwrap();
    let pending = store.pending_renumber_notices().unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].title, "Servidor B");
}

/// O caso relatado: a cópia automática do dia conta como boa.
#[test]
fn renumber_backup_copia_automatica_com_aviso_de_outra_conta_conta_como_boa() {
    let local = tempfile::tempdir().unwrap();
    let (home, db) = library_with_foreign_notice(local.path());
    let report = crate::auto_backup::run(&db, &home, now()).unwrap();
    assert!(report.copy.is_some());
    assert!(report.warning.is_none(), "{:?}", report.warning);
}

/// Restaurar uma cópia com um aviso de outra conta funciona: a conferência
/// antes da migração (`verify_sealed`) também o pula.
#[test]
fn renumber_copia_com_aviso_de_outra_conta_e_restaurada() {
    let local = tempfile::tempdir().unwrap();
    let (home, db) = library_with_foreign_notice(local.path());
    let copy = local.path().join("copia.sqlite3");
    Store::open(&db).unwrap().backup(&copy).unwrap();
    let conn = recovery::open_raw(&copy).unwrap();
    recovery::verify_sealed(&conn).expect("o aviso ilegível é pulado");
    recovery::verify_sealed_strict(&conn)
        .unwrap()
        .expect("o aviso ilegível é pulado");
    drop(conn);
    let place = Place::new(Some(&home), &home);
    let built = recovery::restore_local_copy(&copy, &place, now());
    assert!(built.is_ok(), "{:?}", built.err());
}

/// A folga é só dos avisos de renumeração: um valor de outra conta em
/// qualquer outra coluna registrada continua recusando a cópia.
#[test]
fn renumber_so_os_avisos_toleram_um_valor_de_outra_conta() {
    let stranger = foreign(b"{}");
    for entry in recovery::CONTENT_TYPES {
        if matches!(entry.kind, recovery::ContentType::Digest(_)) {
            continue;
        }
        let verdict = recovery::judge(Some(entry), ValueRef::Blob(&stranger), None);
        let tolerant = (entry.table, entry.column) == ("renumber_notices", "payload");
        assert_eq!(
            matches!(verdict, recovery::Verdict::Good),
            tolerant,
            "{}.{}",
            entry.table,
            entry.column
        );
        if !tolerant {
            assert!(
                matches!(verdict, recovery::Verdict::NotSealed),
                "{}.{}",
                entry.table,
                entry.column
            );
        }
    }
    // E um valor sem registro também não.
    assert!(matches!(
        recovery::judge(None, ValueRef::Blob(&stranger), None),
        recovery::Verdict::NotSealed
    ));
}

/// Pular o aviso não dá folga ao resto: um valor de outra conta numa
/// tabela essencial ainda recusa a cópia.
#[test]
fn renumber_copia_com_aviso_e_nota_de_outra_conta_nao_conta_como_boa() {
    let local = tempfile::tempdir().unwrap();
    let (_, db) = library_with_foreign_notice(local.path());
    {
        let mut store = Store::open(&db).unwrap();
        let doc = store.list_documents("").unwrap()[0].id;
        store.save_note(doc, "Nota").unwrap();
        store
            .conn
            .execute("UPDATE notes SET payload=?1", [foreign(b"\"Nota\"")])
            .unwrap();
    }
    let copy = local.path().join("copia.sqlite3");
    Store::open(&db).unwrap().backup(&copy).unwrap();
    let conn = recovery::open_raw(&copy).unwrap();
    let problem = recovery::verify_sealed_strict(&conn).unwrap().unwrap_err();
    assert_eq!(problem.table, "notes");
    let error = recovery::verify_sealed(&conn).unwrap_err().to_string();
    assert!(error.contains("tabela notes"), "{error}");
}

/// A folga é só para um valor selado que não abre nesta conta: um aviso
/// gravado sem selo (em claro) continua recusando a cópia.
#[test]
fn renumber_aviso_sem_selo_nao_conta_como_copia_boa() {
    let local = tempfile::tempdir().unwrap();
    let home = local.path().join("PonteProj");
    std::fs::create_dir_all(&home).unwrap();
    let db = crate::paths::db_path_in(&home);
    let mut store = Store::open(&db).unwrap();
    store.ensure_renumber_notices().unwrap();
    let plain = notice_json("Servidor A");
    store
        .conn
        .execute(
            "INSERT INTO renumber_notices(dedup,dismissed,payload) VALUES(?1,0,?2)",
            rusqlite::params![Sha256::digest(b"aviso-em-claro").to_vec(), plain.clone()],
        )
        .unwrap();
    drop(store);
    let entry = recovery::content_type("renumber_notices", "payload");
    assert!(matches!(
        recovery::judge(entry, ValueRef::Blob(&plain), None),
        recovery::Verdict::NotSealed
    ));
    let copy = local.path().join("copia.sqlite3");
    Store::open(&db).unwrap().backup(&copy).unwrap();
    let conn = recovery::open_raw(&copy).unwrap();
    let problem = recovery::verify_sealed_strict(&conn).unwrap().unwrap_err();
    assert_eq!(problem.table, "renumber_notices");
}
