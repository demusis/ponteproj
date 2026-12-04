//! N3b1 (`desenho-fechamento-v4.md` §1.2, §1.4 e §1.7): o cabeçalho ganha o
//! destino, o contrato de entrada, a descoberta do destino por listagem, a
//! regra do piso, o classificador dos nomes de destino, os campos novos do
//! retrato e o portão de sessão do cliente. Nada disso é gravado ainda:
//! `LEVEL` continua 2. Só testes.

use crate::folder_health::{
    classify, destination_name, destination_of, sibling_kind, NomeDeDestino, Sibling,
};
use crate::formatfloor::Floor;
use crate::idents::hooks;
use crate::intranet::{
    CabinetSnapshot, IntranetConfig, IntranetMode, IntranetMutation, RpcResponse, TrashRow,
};
use crate::sharedfolder::{
    self, contract, discover, piso_apos, raiz, read_hint, senha_nova_desde_a_ultima_troca,
    write_for_test, Contrato, Descoberta, Header, Listagem, Selecao, Situacao, WriteRequest,
};
use crate::storage::Store;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

const KEY: &str = "senha-de-teste-123";
const OLD_KEY: &str = "senha-antiga-de-teste";
const LINEAGE: &str = "linhagem-de-teste";

// ---------------------------------------------------------------- helpers --

fn request(lineage: &str, level: u32) -> WriteRequest<'_> {
    WriteRequest {
        lineage,
        revision: 7,
        writer: "pc",
        writer_name: "Servidor A",
        schema_version: if level >= 3 { 23 } else { 22 },
    }
}

fn at(folder: &Path, name: &str) -> PathBuf {
    folder.join(name)
}

/// A finished copy of destination `k` in its own name.
fn copy_at(folder: &Path, k: u32, password: &str) -> Header {
    write_for_test(
        &at(folder, &format!("ponte-sync-g{k}.ponte")),
        password,
        &request(LINEAGE, 3),
        3,
        k,
        "",
        "",
    )
}

/// A stub at `name` that announces destination `k`.
fn stub_at(folder: &Path, name: &str, k: u32, password: &str) -> Header {
    write_for_test(
        &at(folder, name),
        password,
        &request(LINEAGE, 3),
        3,
        k,
        "",
        &format!("ponte-sync-g{k}.ponte"),
    )
}

fn floor(destino: u32) -> Floor {
    Floor {
        format: 9,
        level: if destino >= 3 { 3 } else { 2 },
        destino,
    }
}

fn look(folder: &Path, new_password: bool, piso: Floor) -> Listagem {
    match discover(
        folder,
        "ponte-sync",
        KEY,
        new_password,
        &Selecao {
            linhagem: Some(LINEAGE),
            piso,
            plano: None,
        },
    ) {
        Descoberta::Listada(listing) => listing,
        other => panic!("{other:?}"),
    }
}

fn found(folder: &Path, new_password: bool, piso: Floor) -> Descoberta {
    discover(
        folder,
        "ponte-sync",
        KEY,
        new_password,
        &Selecao {
            linhagem: Some(LINEAGE),
            piso,
            plano: None,
        },
    )
}

fn nine_snapshot(content: i64) -> CabinetSnapshot {
    CabinetSnapshot {
        schema_version: content,
        ident_epoch: "epoca-de-teste".into(),
        ..CabinetSnapshot::default()
    }
}

fn header(format: u32, level: u32, schema: i64) -> Header {
    Header {
        format,
        schema_version: schema,
        lineage: LINEAGE.into(),
        revision: 1,
        writer: "pc".into(),
        writer_name: "Servidor A".into(),
        written_at: "2026-01-01T00:00:00Z".into(),
        salt: String::new(),
        nonce: String::new(),
        level,
        points_to: String::new(),
        destino: 0,
        em_preparo: String::new(),
    }
}

// --------------------------------------------------------------- contract --

#[test]
fn n3b_contract_table() {
    let c = |cabecalho, conteudo| {
        Some(Contrato {
            cabecalho,
            conteudo,
        })
    };
    assert_eq!(contract(8, 0), c(21, 21));
    assert_eq!(contract(9, 1), c(22, 21));
    assert_eq!(contract(9, 2), c(22, 21));
    assert_eq!(contract(9, 3), c(23, 23));
    assert_eq!(contract(9, 4), None);
    assert_eq!(contract(10, 3), None);
}

/// 9/1 e 9/2 passam por `idents::check` pelo próprio contrato, ao lado do
/// 9/3; cada par exige o seu esquema.
#[test]
fn n3b_check_accepts_9_2_donor_under_its_own_contract() {
    for level in [1, 2] {
        let h = header(9, level, 22);
        crate::idents::check(&nine_snapshot(21), Some(&h)).unwrap();
        assert!(sharedfolder::schema_readable(&h));
    }
    let three = header(9, 3, 23);
    crate::idents::check(&nine_snapshot(23), Some(&three)).unwrap();
    assert!(sharedfolder::schema_readable(&three));
    for (level, schema) in [(2, 23), (3, 22), (4, 23)] {
        let h = header(9, level, schema);
        assert!(
            crate::idents::check(&nine_snapshot(21), Some(&h)).is_err(),
            "9/{level} com esquema {schema}"
        );
    }
    // Um 9/2 não leva conteúdo de nível 3.
    assert!(crate::idents::check(&nine_snapshot(23), Some(&header(9, 2, 22))).is_err());
    assert!(!sharedfolder::schema_readable(&header(9, 2, 23)));
}

// -------------------------------------------------------------- discovery --

#[test]
fn n3b_destination_found_by_listing_without_marker() {
    let dir = tempfile::tempdir().unwrap();
    copy_at(dir.path(), 3, KEY);
    copy_at(dir.path(), 5, KEY);
    let listing = look(dir.path(), true, floor(3));
    assert_eq!(listing.destinos(), [3, 5]);
    assert_eq!(listing.oferecido, Some(5));
    assert_eq!(listing.anunciado, None);
}

#[test]
fn n3b_marker_alone_never_raises_floor() {
    let dir = tempfile::tempdir().unwrap();
    stub_at(dir.path(), "ponte-sync.ponte", 3, KEY);
    let start = floor(2);
    let result = found(dir.path(), true, start);
    let Descoberta::Listada(listing) = &result else {
        panic!("{result:?}")
    };
    assert_eq!(listing.oferecido, None);
    assert_eq!(listing.anunciado, Some(3));
    assert_eq!(listing.ainda_nao_chegou(), Some(3), "ainda não chegou");
    assert_eq!(piso_apos(start, std::slice::from_ref(&result)), start);
    // Um marcador no próprio nome de um destino também não é base.
    stub_at(dir.path(), "ponte-sync-g3.ponte", 4, KEY);
    let result = found(dir.path(), true, start);
    let Descoberta::Listada(listing) = &result else {
        panic!("{result:?}")
    };
    assert_eq!(listing.com(&Situacao::Marcador), [3]);
    assert_eq!(listing.oferecido, None);
    assert_eq!(listing.ainda_nao_chegou(), Some(4));
    assert_eq!(piso_apos(start, std::slice::from_ref(&result)), start);
}

#[test]
fn n3b_hint_never_selects_base() {
    let dir = tempfile::tempdir().unwrap();
    copy_at(dir.path(), 3, KEY);
    copy_at(dir.path(), 9, "outra-senha-qualquer");
    let hint = read_hint(&at(dir.path(), "ponte-sync-g9.ponte")).unwrap();
    assert_eq!((hint.level, hint.destino), (3, 9));
    assert_eq!(hint.lineage, LINEAGE);
    let result = found(dir.path(), true, floor(3));
    let Descoberta::Listada(listing) = &result else {
        panic!("{result:?}")
    };
    assert_eq!(listing.com(&Situacao::NaoAbre), [9]);
    assert_eq!(
        listing.arquivos[1].pista.as_ref().map(|p| p.destino),
        Some(9)
    );
    assert_eq!(listing.oferecido, Some(3));
    assert_eq!(piso_apos(floor(3), std::slice::from_ref(&result)), floor(3));
}

/// O que se autentica mas não pode ser base: em preparo, fora do lugar, de
/// outro acervo, abaixo do piso, de nível maior que o conhecido e fora do
/// contrato.
#[test]
fn n3b_only_a_finished_copy_in_its_own_name_is_offered() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path();
    let write = |k: u32, lineage: &str, level: u32, destino: u32, preparing: &str| {
        write_for_test(
            &at(folder, &format!("ponte-sync-g{k}.ponte")),
            KEY,
            &request(lineage, level),
            level,
            destino,
            preparing,
            "",
        )
    };
    write(3, LINEAGE, 3, 3, "");
    write(4, LINEAGE, 3, 4, "");
    write(5, LINEAGE, 3, 5, "plano-de-teste");
    write(6, LINEAGE, 3, 3, "");
    write(7, "outra-linhagem", 3, 7, "");
    write(8, LINEAGE, 4, 8, "");
    write(9, LINEAGE, 2, 9, "");
    let listing = look(folder, true, floor(4));
    assert_eq!(listing.com(&Situacao::Anterior), [3]);
    assert_eq!(listing.com(&Situacao::EmPreparo), [5]);
    assert_eq!(listing.com(&Situacao::ForaDoLugar), [6]);
    assert_eq!(listing.com(&Situacao::OutraLinhagem), [7]);
    assert_eq!(listing.com(&Situacao::MaisNovo), [8]);
    assert_eq!(listing.com(&Situacao::ForaDoContrato), [9]);
    assert_eq!(listing.oferecido, Some(4));
    // Abaixo do piso nada é oferecido.
    assert_eq!(look(folder, true, floor(10)).oferecido, None);
    // Sem linhagem escolhida, duas linhagens elegíveis não se decidem aqui.
    let Descoberta::Listada(open) = discover(
        folder,
        "ponte-sync",
        KEY,
        true,
        &Selecao {
            linhagem: None,
            piso: floor(3),
            plano: None,
        },
    ) else {
        panic!("listada")
    };
    assert_eq!(open.oferecido, None);
    // Os leitores de nível 2 continuam recusando o nível 3.
    assert!(sharedfolder::read_header_as(&at(folder, "ponte-sync-g3.ponte"), 9, 2).is_err());
}

#[test]
fn n3b_higher_destination_with_unchanged_password_is_not_base() {
    let dir = tempfile::tempdir().unwrap();
    copy_at(dir.path(), 3, KEY);
    copy_at(dir.path(), 9, KEY);
    let kept = found(dir.path(), false, floor(3));
    let Descoberta::Listada(listing) = &kept else {
        panic!("{kept:?}")
    };
    assert_eq!(listing.oferecido, Some(3));
    assert_eq!(listing.com(&Situacao::SemSenhaNova), [9]);
    assert_eq!(piso_apos(floor(3), std::slice::from_ref(&kept)), floor(3));
    let new = found(dir.path(), true, floor(3));
    let Descoberta::Listada(listing) = &new else {
        panic!("{new:?}")
    };
    assert_eq!(listing.oferecido, Some(9));
    assert_eq!(piso_apos(floor(3), std::slice::from_ref(&new)), floor(9));
    // O destino 3 nasce da subida, não de uma troca de senha: vale para quem
    // vem do 9/2 com a mesma senha. Acima dele, não.
    let rising = look(dir.path(), false, floor(2));
    assert_eq!(rising.oferecido, Some(3));
    assert_eq!(rising.com(&Situacao::SemSenhaNova), [9]);
}

#[test]
fn n3b_destination_number_has_nine_digits() {
    for name in [
        "ponte-sync-g4294967295.ponte",
        "ponte-sync-g0000000003.ponte",
        "ponte-sync-g03.ponte",
        "ponte-sync-g2.ponte",
    ] {
        assert_eq!(
            destination_of("ponte-sync", name),
            NomeDeDestino::ForaDoNumero,
            "{name}"
        );
    }
    assert_eq!(
        destination_of("ponte-sync", "ponte-sync-g999999999.ponte"),
        NomeDeDestino::Destino(999_999_999)
    );
    assert_eq!(
        destination_of("ponte-sync", "PONTE-SYNC-G12.ponte"),
        NomeDeDestino::Destino(12)
    );
    for name in ["ponte-sync-guarda.ponte", "ponte-sync.ponte", "g3.ponte"] {
        assert_eq!(destination_of("ponte-sync", name), NomeDeDestino::Outro);
    }
    let dir = tempfile::tempdir().unwrap();
    copy_at(dir.path(), 3, KEY);
    for name in [
        "ponte-sync-g4294967295.ponte",
        "ponte-sync-g0000000003.ponte",
    ] {
        std::fs::write(at(dir.path(), name), b"qualquer coisa").unwrap();
    }
    let listing = look(dir.path(), true, floor(3));
    assert_eq!(listing.destinos(), [3]);
    assert_eq!(listing.oferecido, Some(3));
    assert_eq!(
        listing.fora_do_numero,
        [
            "ponte-sync-g0000000003.ponte",
            "ponte-sync-g4294967295.ponte"
        ]
    );
}

#[test]
fn n3b_listing_failure_is_mirror_out_of_reach() {
    let dir = tempfile::tempdir().unwrap();
    // Uma "pasta" que não se lista: um arquivo no lugar dela, e uma ausente.
    let file = dir.path().join("nao-e-pasta");
    std::fs::write(&file, b"x").unwrap();
    for folder in [file, dir.path().join("ausente")] {
        let result = found(&folder, true, floor(3));
        assert!(
            matches!(result, Descoberta::EspelhoFora(_)),
            "{}: {result:?}",
            folder.display()
        );
        assert_eq!(piso_apos(floor(3), &[result]), floor(3));
    }
}

#[test]
fn n3b_new_password_is_told_by_the_guard_alone() {
    let dir = tempfile::tempdir().unwrap();
    let guard = dir.path().join("acervo-guarda.ponte");
    assert!(senha_nova_desde_a_ultima_troca(None, KEY));
    assert!(senha_nova_desde_a_ultima_troca(Some(&guard), KEY));
    write_for_test(&guard, OLD_KEY, &request(LINEAGE, 2), 2, 0, "", "");
    assert!(!senha_nova_desde_a_ultima_troca(Some(&guard), OLD_KEY));
    assert!(senha_nova_desde_a_ultima_troca(Some(&guard), KEY));
    // Uma guarda que nem se lê não prova senha nova.
    std::fs::write(&guard, b"lixo").unwrap();
    assert!(!senha_nova_desde_a_ultima_troca(Some(&guard), KEY));
}

/// A raiz só perde o sufixo de destino com prova de conteúdo (§1.2).
#[test]
fn n3b_root_drops_the_suffix_only_with_proof() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path();
    let plain = at(folder, "ponte-sync.ponte");
    assert_eq!(raiz(&plain, KEY), "ponte-sync");
    // Uma cópia do próprio destino.
    copy_at(folder, 4, KEY);
    assert_eq!(raiz(&at(folder, "ponte-sync-g4.ponte"), KEY), "ponte-sync");
    assert_eq!(
        raiz(&at(folder, "ponte-sync-g4.ponte"), OLD_KEY),
        "ponte-sync-g4"
    );
    // Um nome que só parece: guarda uma cópia de destino 2.
    let class = at(folder, "turma-g3.ponte");
    write_for_test(&class, KEY, &request(LINEAGE, 2), 2, 0, "", "");
    assert_eq!(raiz(&class, KEY), "turma-g3");
    let nine = at(folder, "ponte-sync-formato9.ponte");
    write_for_test(&nine, KEY, &request(LINEAGE, 2), 2, 0, "", "");
    assert_eq!(raiz(&nine, KEY), "ponte-sync");
    // Um marcador autenticado.
    stub_at(folder, "ponte-sync-formato9.ponte", 4, KEY);
    assert_eq!(raiz(&nine, KEY), "ponte-sync");
    // Um que não abre: a pista só vale se a cópia indicada se autenticar.
    stub_at(folder, "ponte-sync-formato9.ponte", 4, OLD_KEY);
    assert_eq!(raiz(&nine, KEY), "ponte-sync");
    stub_at(folder, "ponte-sync-formato9.ponte", 6, OLD_KEY);
    assert_eq!(raiz(&nine, KEY), "ponte-sync-formato9");
}

// ------------------------------------------------------------- classifier --

#[test]
fn n3b_computer_named_like_a_destination_is_still_a_conflict_copy() {
    for name in [
        "ponte-sync-G5PC.ponte",
        "ponte-sync-G3LAPTOP.ponte",
        "ponte-sync-G7_X.ponte",
    ] {
        assert_eq!(
            sibling_kind("ponte-sync.ponte", "ponte-sync-formato9.ponte", name),
            Some(Sibling::ConflictCopy),
            "{name}"
        );
    }
}

#[test]
fn n3b_classifier_knows_destination_names() {
    const REAL: &str = "ponte-sync.ponte";
    const NINE: &str = "ponte-sync-formato9.ponte";
    let kind = |name| sibling_kind(REAL, NINE, name);
    for name in [
        "ponte-sync-g3.ponte",
        "ponte-sync-g12.ponte",
        "PONTE-SYNC-G3.ponte",
        "ponte-sync-g3-guarda.ponte",
        "ponte-sync-g3-pendente.ponte",
    ] {
        assert_eq!(kind(name), None, "{name}");
    }
    for name in [
        "ponte-sync-g3 (1).ponte",
        "ponte-sync-g4 (cópia em conflito de Servidor B).ponte",
        "ponte-sync-g3 (conflicted copy 2026-01-01).ponte",
        "ponte-sync-g3-DESKTOP-ABC.ponte",
        "Cópia de ponte-sync-g3.ponte",
        "Copy of ponte-sync-g12.ponte",
        "ponte-sync (1).ponte",
        "ponte-sync-formato9 (1).ponte",
    ] {
        assert_eq!(kind(name), Some(Sibling::ConflictCopy), "{name}");
    }
    assert_eq!(
        kind("ponte-sync-g3-divergente-a1b2c3d4e5f60789.ponte"),
        Some(Sibling::Divergent)
    );
    assert_eq!(kind("outro-g3 (1).ponte"), None);
    // A espera e o cartão enxergam o mesmo.
    let dir = tempfile::tempdir().unwrap();
    for name in [
        REAL,
        NINE,
        "ponte-sync-g3.ponte",
        "ponte-sync-g3 (1).ponte",
        "ponte-sync-g4.ponte",
    ] {
        std::fs::write(dir.path().join(name), b"x").unwrap();
    }
    assert_eq!(
        crate::folder_health::conflict_copy_names(&dir.path().join(REAL)),
        ["ponte-sync-g3 (1).ponte"]
    );
}

/// m3: o `classify` das versões 0.51 a 0.53, copiado aqui no que importa
/// para um sufixo, toma `-G3` por cópia em conflito do OneDrive e não toma
/// `-g3`, que é o que o Ponte grava.
#[test]
fn n3b_g_suffix_lowercase_not_onedrive_copy_for_0_53() {
    fn onedrive_0_53(rest: &str) -> bool {
        let Some(original) = rest.strip_prefix('-') else {
            return false;
        };
        !original.is_empty()
            && original
                .chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '-' || c == '_')
            && original.chars().any(|c| c.is_ascii_uppercase())
            && !original.starts_with('-')
            && !original.ends_with('-')
    }
    let name = destination_name("ponte-sync", 3);
    assert_eq!(name, "ponte-sync-g3.ponte");
    let rest = |name: &str| {
        name.strip_prefix("ponte-sync")
            .and_then(|r| r.strip_suffix(".ponte"))
            .unwrap()
            .to_owned()
    };
    assert!(!onedrive_0_53(&rest(&name)));
    assert!(onedrive_0_53(&rest("ponte-sync-G3.ponte")));
    // A regra do OneDrive não mudou para o nome da própria pasta.
    assert_eq!(
        classify("ponte-sync.ponte", "ponte-sync-G3.ponte"),
        Some(Sibling::ConflictCopy)
    );
}

// ------------------------------------------------------- nothing written --

/// Desde a N3b2 o 9 é gravado no nível 3, no destino 3, e a Lixeira leva a
/// passagem; nada do que é da F4b e da F4c (marcas, exclusões) nem `subida`
/// fora de uma subida.
#[test]
fn n3b1_writes_nothing_new() {
    assert_eq!(sharedfolder::LEVEL, 3);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ponte-sync-formato9.ponte");
    let payload = sharedfolder::Payload {
        snapshot: nine_snapshot(21),
        applied: Vec::new(),
        journal: Vec::new(),
        refs_since: None,
    };
    let written = sharedfolder::write_nine(
        &path,
        KEY,
        &request(LINEAGE, 2),
        &payload,
        &Default::default(),
    )
    .unwrap();
    let line = String::from_utf8(sharedfolder::header_line(&path).unwrap().unwrap()).unwrap();
    assert!(line.contains("destino") && !line.contains("em_preparo"));
    assert_eq!((written.destino, written.level), (3, 3));
    let mut store = Store::open(&dir.path().join("a.sqlite3")).unwrap();
    let doc = store
        .import_capture(&crate::model::sample_capture())
        .unwrap();
    store
        .trash_item(crate::trash::Target {
            kind: crate::trash::Kind::Document,
            id: doc.document_id,
        })
        .unwrap();
    let json = serde_json::to_value(store.export_snapshot().unwrap()).unwrap();
    for key in ["manual_high", "purged", "subida"] {
        assert!(json.get(key).is_none(), "{key}");
    }
    for key in ["uid", "aliases"] {
        assert!(json["trash"][0].get(key).is_none(), "{key}");
    }
    assert!(json["trash"][0]["passage"]
        .as_str()
        .is_some_and(|p| !p.is_empty()));
    let floors = dir.path().join("formato-minimo.json");
    crate::formatfloor::raise(&floors, LINEAGE, floor(0)).unwrap();
    assert!(!std::fs::read_to_string(floors).unwrap().contains("destino"));
}

// ------------------------------------------------------------- the Lixeira --

fn trash_table(store: &Store) -> Vec<(String, i64, String, String)> {
    store
        .conn
        .prepare("SELECT kind,item_id,passage,aliases FROM trash ORDER BY kind,item_id")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

/// m1: a passagem que um `TrashRow` traz é gravada com ele, inclusive numa
/// cópia sem identidades; sem ela, continua a de legado.
#[test]
fn n3b_trash_row_passage_kept_on_apply() {
    let dir = tempfile::tempdir().unwrap();
    let mut a = Store::open(&dir.path().join("a.sqlite3")).unwrap();
    for number in ["SEFAZ-PRO-2026/00601", "SEFAZ-PRO-2026/00602"] {
        let doc = a
            .import_capture(&crate::n3a_tests::capture(number, "Texto."))
            .unwrap();
        a.trash_item(crate::trash::Target {
            kind: crate::trash::Kind::Document,
            id: doc.document_id,
        })
        .unwrap();
    }
    let mut snapshot = a.export_snapshot().unwrap();
    assert_eq!(snapshot.trash.len(), 2);
    snapshot.trash[0].passage = "passagem-de-teste".into();
    snapshot.trash[0].aliases = vec!["apelido-um".into(), "apelido-dois".into()];
    let carried: TrashRow = snapshot.trash[0].clone();
    let plain = snapshot.trash[1].clone();
    let mut b = Store::open(&dir.path().join("b.sqlite3")).unwrap();
    b.apply_snapshot(&snapshot, |_, _| unreachable!(), |_| unreachable!())
        .unwrap();
    let rows = trash_table(&b);
    let row = |id: i64| rows.iter().find(|r| r.1 == id).unwrap().clone();
    let first = row(carried.item_id);
    assert_eq!(first.2, "passagem-de-teste");
    assert_eq!(first.3, "apelido-um apelido-dois");
    // Desde a N3b2 a passagem da origem vem na linha e é a que fica.
    let second = row(plain.item_id);
    assert!(!plain.passage.is_empty());
    assert_eq!(second.2, plain.passage);
    assert_eq!(second.3, "");
    // Sem passagem (uma cópia de antes dela), é a de legado, daqui.
    let mut old = snapshot.clone();
    old.trash[1].passage.clear();
    let mut c = Store::open(&dir.path().join("c.sqlite3")).unwrap();
    c.apply_snapshot(&old, |_, _| unreachable!(), |_| unreachable!())
        .unwrap();
    let ident = crate::idents::ident_of(&c.conn, &plain.kind, plain.item_id)
        .unwrap()
        .unwrap();
    let rows = trash_table(&c);
    assert_eq!(
        rows.iter().find(|r| r.1 == plain.item_id).unwrap().2,
        crate::storage::legacy_passage(&plain.kind, &ident, &plain.deleted_at)
    );
}

// ----------------------------------------------------------- session gate --

/// Um principal falso diante do banco de um principal de verdade (nível 2):
/// enquanto `refuse` vale, um `Mutate` recebe o 400 que um principal antigo
/// dá a uma variante que não conhece; com `level_three`, o `UpToDate` diz
/// nível 3.
struct Fake {
    url: String,
    mutates: Arc<AtomicUsize>,
    refuse: Arc<AtomicBool>,
    level_three: Arc<AtomicBool>,
    /// Cada `Mutate` recebido, como chegou.
    bodies: Arc<Mutex<Vec<String>>>,
    /// O próximo `Mutate` é aplicado e a resposta se perde.
    drop_reply: Arc<AtomicBool>,
}

fn fake_host(db: PathBuf, token: String) -> Fake {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let mutates = Arc::new(AtomicUsize::new(0));
    let refuse = Arc::new(AtomicBool::new(true));
    let level_three = Arc::new(AtomicBool::new(false));
    let bodies = Arc::new(Mutex::new(Vec::new()));
    let drop_reply = Arc::new(AtomicBool::new(false));
    let fake = Fake {
        url,
        mutates: mutates.clone(),
        refuse: refuse.clone(),
        level_three: level_three.clone(),
        bodies: bodies.clone(),
        drop_reply: drop_reply.clone(),
    };
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut buf = Vec::new();
            let mut chunk = [0_u8; 4096];
            let body = loop {
                let n = stream.read(&mut chunk).unwrap_or(0);
                if n == 0 {
                    break Vec::new();
                }
                buf.extend_from_slice(&chunk[..n]);
                let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") else {
                    continue;
                };
                let head = String::from_utf8_lossy(&buf[..end]).to_lowercase();
                let length: usize = head
                    .lines()
                    .find_map(|l| l.strip_prefix("content-length:"))
                    .and_then(|v| v.trim().parse().ok())
                    .unwrap_or(0);
                if buf.len() >= end + 4 + length {
                    break buf[end + 4..end + 4 + length].to_vec();
                }
            };
            let mutate = String::from_utf8_lossy(&body).contains("\"Mutate\"");
            if mutate {
                mutates.fetch_add(1, Ordering::SeqCst);
                bodies
                    .lock()
                    .unwrap()
                    .push(String::from_utf8_lossy(&body).into_owned());
            }
            let (status, answer) = if mutate && refuse.load(Ordering::SeqCst) {
                (
                    400,
                    RpcResponse::Error {
                        message: "variante desconhecida".into(),
                    },
                )
            } else {
                let (status, mut answer) = crate::intranet::answer_rpc(&db, &token, &body);
                // Sem `level_three`, as respostas são as de um principal de
                // nível 2: `UpToDate` de nível 2 e o retrato do esquema 21.
                let three = level_three.load(Ordering::SeqCst);
                match &mut answer {
                    RpcResponse::UpToDate { level, .. } => *level = if three { 3 } else { 2 },
                    RpcResponse::Snapshot(snapshot) if !three => snapshot.schema_version = 21,
                    _ => {}
                }
                (status, answer)
            };
            if mutate && drop_reply.swap(false, Ordering::SeqCst) {
                continue;
            }
            let text = serde_json::to_string(&answer).unwrap();
            let _ = write!(
                stream,
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
                text.len()
            );
        }
    });
    fake
}

struct Pair {
    _dir: tempfile::TempDir,
    client: Store,
    document: i64,
    fake: Fake,
}

fn pair() -> Pair {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("host.sqlite3");
    let token = crate::intranet::generate_token();
    let mut host = Store::open(&db).unwrap();
    host.save_intranet_config(&IntranetConfig {
        mode: IntranetMode::Host,
        member_name: "Servidor A".into(),
        bind_addr: "127.0.0.1:0".into(),
        host_url: "http://127.0.0.1:7878".into(),
        cabinet_token: token.clone(),
        ..IntranetConfig::default()
    })
    .unwrap();
    host.import_capture(&crate::model::sample_capture())
        .unwrap();
    drop(host);
    let fake = fake_host(db, token.clone());
    let mut client = Store::open(&dir.path().join("client.sqlite3")).unwrap();
    client
        .save_intranet_config(&IntranetConfig {
            mode: IntranetMode::Client,
            member_name: "Servidor B".into(),
            host_url: fake.url.clone(),
            cabinet_token: token,
            ..IntranetConfig::default()
        })
        .unwrap();
    client.sync_from_host(false).unwrap();
    let document = client.list_documents("").unwrap()[0].id;
    Pair {
        _dir: dir,
        client,
        document,
        fake,
    }
}

fn notes_are_new(mutation: &IntranetMutation) -> bool {
    matches!(mutation, IntranetMutation::SaveNote { .. })
}

/// RF2: com um principal de nível 2, a variante nova fica na fila, nunca é
/// enviada, e nenhum 400 acontece.
#[test]
fn n3b_client_never_sends_new_variant_before_level_3_sync() {
    let mut p = pair();
    // F5a: "É a mesma" é variante nova. O principal de nível 2 respondeu um
    // retrato (o primeiro `Sync` do par): nada sai, e a escolha pede o
    // principal atualizado.
    let error = p
        .client
        .confirm_same_mail(
            &crate::model::sample_capture(),
            "chave-de-teste",
            "2026-01-01T00:00:00Z",
            &[],
        )
        .unwrap_err()
        .to_string();
    assert!(error.contains("com o Ponte atualizado"), "{error}");
    assert_eq!(p.fake.mutates.load(Ordering::SeqCst), 0);
    hooks::NEW_VARIANT.with(|h| h.set(Some(notes_are_new)));
    p.client.save_note(p.document, "primeira").unwrap();
    assert_eq!(p.client.list_offline_outbox().unwrap().len(), 1);
    let error = p.client.sync_from_host(false).unwrap_err().to_string();
    assert_eq!(error, crate::intranet::HOST_NOT_LEVEL_3);
    let queued = p.client.list_offline_outbox().unwrap();
    assert_eq!(queued.len(), 1);
    assert!(!queued[0].attempted, "nunca saiu");
    assert!(p.client.list_sync_conflicts().unwrap().is_empty());
    assert_eq!(p.fake.mutates.load(Ordering::SeqCst), 0);
    hooks::NEW_VARIANT.with(|h| h.set(None));
}

/// RF2: depois de um `Sync` desta sessão respondido por um principal de
/// nível 3, a variante nova sai; o que se aprendeu não vale para outro
/// endereço.
#[test]
fn n3b_new_variant_goes_after_a_level_3_answer() {
    let mut p = pair();
    p.fake.level_three.store(true, Ordering::SeqCst);
    p.fake.refuse.store(false, Ordering::SeqCst);
    // Nada mudou: o principal responde `UpToDate`, aqui com nível 3.
    p.client.sync_from_host(false).unwrap();
    hooks::NEW_VARIANT.with(|h| h.set(Some(notes_are_new)));
    p.client.save_note(p.document, "primeira").unwrap();
    assert_eq!(p.fake.mutates.load(Ordering::SeqCst), 1);
    assert!(p.client.list_offline_outbox().unwrap().is_empty());
    // Outro endereço: nada se sabe dele.
    let mut cfg = p.client.load_intranet_config().unwrap();
    cfg.host_url = cfg.host_url.replace("127.0.0.1", "localhost");
    p.client.save_intranet_config(&cfg).unwrap();
    p.client.save_note(p.document, "segunda").unwrap();
    assert_eq!(p.fake.mutates.load(Ordering::SeqCst), 1);
    assert_eq!(p.client.list_offline_outbox().unwrap().len(), 1);
    hooks::NEW_VARIANT.with(|h| h.set(None));
}

/// F4b com o portão de RF2: o número pedido só vai a um principal de nível
/// 3; a um de nível 2 a criação vai sem ele, sem esperar, e a fila o guarda.
/// A mesma mudança, reenviada com ele ao principal já atualizado, é a mesma.
#[test]
fn f4b_claim_leaves_only_for_a_level_3_main_computer() {
    let mut p = pair();
    p.fake.refuse.store(false, Ordering::SeqCst);
    let records = p.client.list_documents("").unwrap().len();
    let url = p.client.load_intranet_config().unwrap().host_url;
    let aim = |store: &mut Store, url: &str| {
        let mut cfg = store.load_intranet_config().unwrap();
        cfg.host_url = url.to_owned();
        store.save_intranet_config(&cfg).unwrap();
    };
    aim(&mut p.client, "http://127.0.0.1:1");
    let year = chrono::Local::now().format("%Y").to_string();
    p.client
        .conn
        .execute(
            "INSERT OR REPLACE INTO manual_number_high(series,high) VALUES(?1,6)",
            [format!("MANUAL-{year}")],
        )
        .unwrap();
    p.client
        .create_manual_document(&crate::manual::ManualFields {
            kind: "ligacao".into(),
            title: "Do cliente".into(),
            origin: "Setor A".into(),
            document_date: String::new(),
            text: "Texto".into(),
        })
        .unwrap();
    aim(&mut p.client, &url);
    p.fake.drop_reply.store(true, Ordering::SeqCst);
    p.client.sync_from_host(false).unwrap_err();
    let queued = p.client.list_offline_outbox().unwrap();
    assert_eq!(queued.len(), 1);
    let claim = format!("MANUAL-{year}/0007");
    let kept = serde_json::to_value(&queued[0].mutation).unwrap();
    assert_eq!(
        kept["ImportCapture"]["claim"],
        claim.as_str(),
        "a fila o guarda"
    );
    p.fake.level_three.store(true, Ordering::SeqCst);
    p.client.sync_from_host(false).unwrap();
    assert!(p.client.list_offline_outbox().unwrap().is_empty());
    assert!(p.client.list_sync_conflicts().unwrap().is_empty());
    let documents = p.client.list_documents("").unwrap();
    assert_eq!(documents.len(), records + 1, "aplicada uma vez");
    let created = documents.iter().find(|d| d.title == "Do cliente").unwrap();
    assert_eq!(created.document_number, format!("MANUAL-{year}/0001"));
    let bodies = p.fake.bodies.lock().unwrap();
    assert!(!bodies[0].contains("\"claim\""), "{}", bodies[0]);
    if let Some(again) = bodies.get(1) {
        assert!(again.contains(&claim), "{again}");
    }
}

/// Um `Sync` de verdade, hoje de nível 2, nunca abre o portão; e uma
/// mudança de sempre continua indo.
#[test]
fn n3b_old_variants_are_not_gated() {
    let mut p = pair();
    p.fake.refuse.store(false, Ordering::SeqCst);
    p.client.save_note(p.document, "de sempre").unwrap();
    assert_eq!(p.fake.mutates.load(Ordering::SeqCst), 1);
}
