//! F6c (`desenho-fechamento-v4.md` §6, contrato C6): atendimentos e usos de
//! recurso na Lixeira, a ocupação na restauração, os anexos do atendimento,
//! o vínculo dos usos, o desfazer da planilha e as exclusões antigas desses
//! tipos ainda na fila (RF10). Dois acervos numa pasta, e a equipe.

use crate::intranet::{IntranetConfig, IntranetMode, IntranetMutation, OutboxEntry, SyncConflict};
use crate::resources::{Resource, ResourceUse, UseStatus};
use crate::saiop::SaiopAttendance;
use crate::storage::Store;
use crate::trash::{Kind, Target};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

const KEY: &str = "senha-de-teste-123";

fn folder_config(member: &str, files: Vec<String>) -> IntranetConfig {
    IntranetConfig {
        mode: IntranetMode::SharedFolder,
        member_name: member.into(),
        folder_files: files,
        folder_key: KEY.into(),
        ..IntranetConfig::default()
    }
}

fn sync(store: &mut Store, file: &Path) {
    let mut cfg = store.load_intranet_config().unwrap();
    cfg.folder_files = vec![file.display().to_string()];
    store.save_intranet_config(&cfg).unwrap();
    store
        .sync_with_folders(&cfg, KEY, None, &crate::ai::Reporter::silent())
        .unwrap();
}

/// A e B em dia numa pasta (de nível 3 com `promote`).
struct World {
    _dir: tempfile::TempDir,
    file: PathBuf,
    a: Store,
    b: Store,
}

fn world_of(promote: bool) -> World {
    crate::idents::hooks::PROMOTION.with(|c| c.set(promote));
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("Drive");
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join("ponte-sync.ponte");
    let paths = vec![file.display().to_string()];
    let mut a = Store::open(&dir.path().join("a.sqlite3")).unwrap();
    a.save_intranet_config(&folder_config("Servidor A", paths.clone()))
        .unwrap();
    a.import_capture(&crate::model::sample_capture()).unwrap();
    sync(&mut a, &file);
    let mut b = Store::open(&dir.path().join("b.sqlite3")).unwrap();
    b.save_intranet_config(&folder_config("Servidor B", paths))
        .unwrap();
    sync(&mut b, &file);
    World {
        _dir: dir,
        file,
        a,
        b,
    }
}

fn world() -> World {
    world_of(true)
}

impl World {
    fn sa(&mut self) {
        sync(&mut self.a, &self.file);
    }
    fn sb(&mut self) {
        sync(&mut self.b, &self.file);
    }
    fn both(&mut self) {
        self.sa();
        self.sb();
        self.sa();
    }
}

fn local() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(&dir.path().join("c.sqlite3")).unwrap();
    let mut cfg = store.load_intranet_config().unwrap();
    cfg.member_name = "Servidor A".into();
    store.save_intranet_config(&cfg).unwrap();
    (dir, store)
}

fn cards(store: &Store) -> Vec<SyncConflict> {
    store.list_sync_conflicts().unwrap()
}

fn reasons(store: &Store) -> Vec<String> {
    cards(store).into_iter().map(|c| c.reason).collect()
}

fn in_trash(store: &Store, kind: Kind, id: i64) -> bool {
    crate::trash::contains(&store.conn, kind, id).unwrap()
}

/// Um atendimento manual com a referência `reference`; devolve o número.
fn attendance(store: &mut Store, reference: &str) -> i64 {
    let mut att = SaiopAttendance::new_manual();
    att.reference_raw = reference.into();
    att.reference_norm = crate::saiop::normalize_reference(reference);
    att.subject = format!("Assunto de {reference}");
    store.save_saiop_attendance(&att, None).unwrap()
}

/// O número local do atendimento `reference` (na Lixeira ou não).
fn attendance_id(store: &Store, reference: &str) -> Option<i64> {
    store
        .list_saiop_attendances()
        .unwrap()
        .into_iter()
        .find(|a| a.reference_raw == reference)
        .map(|a| a.id)
}

fn att(id: i64) -> Target {
    Target {
        kind: Kind::Saiop,
        id,
    }
}

fn resource(store: &mut Store, name: &str, quantity: u32) -> String {
    store
        .save_resource(
            &Resource {
                name: name.into(),
                kind: "equipamento".into(),
                quantity,
                ..Default::default()
            },
            None,
        )
        .unwrap()
}

fn booking(resource: &str, who: &str, start: &str, end: &str) -> ResourceUse {
    ResourceUse {
        resource_uid: resource.into(),
        who: who.into(),
        start: start.into(),
        end: end.into(),
        ..Default::default()
    }
}

/// O uso `uid` como gravado (também na Lixeira): lê a linha, não a lista.
fn stored_use(store: &Store, uid: &str) -> Option<ResourceUse> {
    use rusqlite::OptionalExtension;
    let blob: Option<Vec<u8>> = store
        .conn
        .query_row(
            "SELECT payload FROM resource_uses WHERE uid=?1",
            [uid],
            |r| r.get(0),
        )
        .optional()
        .unwrap();
    blob.map(|b| serde_json::from_slice(&crate::protection::unseal(&b).unwrap()).unwrap())
}

fn use_row(store: &Store, uid: &str) -> i64 {
    crate::trash::row_of_uid(&store.conn, Kind::ResourceUse, uid)
        .unwrap()
        .unwrap_or_else(|| panic!("sem o uso {uid}"))
}

fn use_target(store: &Store, uid: &str) -> Target {
    Target {
        kind: Kind::ResourceUse,
        id: use_row(store, uid),
    }
}

fn use_trashed(store: &Store, uid: &str) -> bool {
    crate::trash::trashed_uids(&store.conn, Kind::ResourceUse)
        .unwrap()
        .contains(uid)
}

fn passage(store: &Store, kind: Kind, id: i64) -> (String, Vec<String>) {
    crate::trash::stay(&store.conn, kind, id)
        .unwrap()
        .expect("na Lixeira")
}

/// Uma exclusão feita antes da atualização, ainda na fila deste aparelho,
/// com as provas que a 0.53 capturava (`proofs` falso: sem nenhuma).
fn queue_old(store: &Store, mutation: IntranetMutation, proofs: bool) -> String {
    let uid = uuid::Uuid::new_v4().simple().to_string();
    let refs = if proofs {
        crate::idrefs::Refs::capture(&store.conn, &mutation, None).unwrap()
    } else {
        None
    };
    let entry = OutboxEntry {
        id: 0,
        created_at: chrono::Utc::now().to_rfc3339(),
        actor: "Servidor B".into(),
        label: "Exclusão antiga".into(),
        mutation,
        base: None,
        uid: uid.clone(),
        created: Vec::new(),
        attempted: false,
        idents: Vec::new(),
        refs,
        leaves: None,
    };
    store
        .conn
        .execute(
            "INSERT INTO offline_outbox(created_at,payload) VALUES(?1,?2)",
            rusqlite::params![
                entry.created_at,
                crate::protection::seal(&serde_json::to_vec(&entry).unwrap()).unwrap()
            ],
        )
        .unwrap();
    uid
}

/// "Excluir" e "Apagar de vez" (o que "Excluir" fazia antes da F6c), para
/// os testes de antes que tratam do atendimento apagado. Numa pasta ainda
/// de formato 8 (sem Lixeira para atendimentos), a exclusão da 0.53.
pub(crate) fn delete_attendance_for_good(store: &mut Store, id: i64) {
    match store.delete_saiop_attendance(id) {
        Ok(()) => {
            store.purge_trash_item(att(id)).unwrap();
        }
        Err(error) => {
            assert_eq!(error.to_string(), crate::intranet::FOLDER_NOT_LEVEL_3);
            crate::f2a_parity::old_delete(store, IntranetMutation::DeleteSaiopAttendance { id });
        }
    }
}

/// A passagem derivada do uid da alteração convertida (§6.2).
fn converted(uid: &str) -> String {
    format!(
        "{:x}",
        Sha256::digest(format!("ponte-passagem-conv\n{uid}").as_bytes())
    )
}

/// Uma planilha de controle com uma linha por referência (sem documentos).
fn spreadsheet(references: &[&str], salt: &str) -> Vec<u8> {
    let workbook = br#"<?xml version="1.0" encoding="UTF-8"?>
        <workbook xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
            <sheets><sheet name="PROCESSOS" sheetId="1" r:id="rId1"/></sheets>
        </workbook>"#;
    let rels = br#"<?xml version="1.0" encoding="UTF-8"?>
        <Relationships><Relationship Id="rId1" Target="worksheets/sheet1.xml"/></Relationships>"#;
    let mut rows = String::from(
        r#"<row r="1"><c r="B1" t="inlineStr"><is><t>Data</t></is></c><c r="C1" t="inlineStr"><is><t>Responsável</t></is></c><c r="D1" t="inlineStr"><is><t>Nº processo SIGADOC</t></is></c></row>"#,
    );
    for (i, reference) in references.iter().enumerate() {
        let n = i + 2;
        rows.push_str(&format!(
            r#"<row r="{n}"><c r="B{n}"><v>46032</v></c><c r="C{n}" t="inlineStr"><is><t>Servidor A</t></is></c><c r="D{n}" t="inlineStr"><is><t>{reference}</t></is></c></row>"#
        ));
    }
    let sheet = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><worksheet><sheetData>{rows}</sheetData></worksheet>"#
    );
    crate::saiop::tests::build_stored_zip(&[
        ("xl/workbook.xml", workbook),
        ("xl/_rels/workbook.xml.rels", rels),
        ("xl/worksheets/sheet1.xml", sheet.as_bytes()),
        ("docProps/app.xml", salt.as_bytes()),
    ])
}

// ------------------------------------------------------- atendimentos --

/// "Excluir" um atendimento o leva à Lixeira com os anexos (escondidos com
/// ele): a fila leva o "mover", nunca a exclusão antiga; a lista não o
/// mostra, a leitura de vínculo sim. B adota a mesma estadia, restaura, e
/// o atendimento volta nos dois com o anexo.
#[test]
fn f6c_attendance_trash_hides_attachments_and_restore() {
    let mut w = world();
    let ta = attendance(&mut w.a, "ORG-ATD-0001");
    w.a.add_attachment(
        crate::attachments::Owner::Attendance(ta),
        "oficio.txt",
        "",
        b"Texto do anexo do atendimento.",
    )
    .unwrap();
    w.sa();
    w.sb();
    w.a.delete_saiop_attendance(ta).unwrap();
    assert!(in_trash(&w.a, Kind::Saiop, ta), "na Lixeira");
    let queued = w.a.list_offline_outbox().unwrap();
    assert!(queued.iter().any(|e| matches!(&e.mutation,
        IntranetMutation::TrashItem { kind, .. } if kind == "saiop")));
    assert!(!queued
        .iter()
        .any(|e| matches!(e.mutation, IntranetMutation::DeleteSaiopAttendance { .. })));
    assert!(!w
        .a
        .list_saiop_attendances_active()
        .unwrap()
        .iter()
        .any(|a| a.id == ta));
    assert!(
        attendance_id(&w.a, "ORG-ATD-0001").is_some(),
        "a linha fica"
    );
    let files = |s: &Store, id: i64| {
        s.list_attachments(crate::attachments::Owner::Attendance(id))
            .unwrap()
            .len()
    };
    assert_eq!(files(&w.a, ta), 1, "o anexo fica, escondido com ele");
    let sent = passage(&w.a, Kind::Saiop, ta).0;
    w.sa();
    w.sb();
    let tb = attendance_id(&w.b, "ORG-ATD-0001").expect("em B");
    assert!(in_trash(&w.b, Kind::Saiop, tb));
    assert_eq!(passage(&w.b, Kind::Saiop, tb).0, sent);
    assert!(!w
        .b
        .list_saiop_attendances_active()
        .unwrap()
        .iter()
        .any(|a| a.id == tb));
    w.b.restore_item(att(tb)).unwrap();
    w.both();
    for store in [&w.a, &w.b] {
        let id = attendance_id(store, "ORG-ATD-0001").unwrap();
        assert!(!in_trash(store, Kind::Saiop, id), "restaurado");
        assert!(store
            .list_saiop_attendances_active()
            .unwrap()
            .iter()
            .any(|a| a.id == id));
        assert_eq!(files(store, id), 1, "o anexo volta com ele");
        assert!(cards(store).is_empty(), "{:?}", reasons(store));
    }
}

/// Um atendimento na Lixeira não é editado (nem ganha tarefa): a edição é
/// recusada e nunca restaura sozinha (§6.4).
#[test]
fn f6c_trashed_attendance_is_not_edited() {
    let (_dir, mut c) = local();
    let id = attendance(&mut c, "ORG-ATD-0002");
    c.delete_saiop_attendance(id).unwrap();
    let mut edit = c
        .list_saiop_attendances()
        .unwrap()
        .into_iter()
        .find(|a| a.id == id)
        .unwrap();
    edit.observation = "Editado com o atendimento na Lixeira".into();
    let error = c.save_saiop_attendance(&edit, None).unwrap_err();
    assert!(error.to_string().contains("Lixeira"), "{error}");
    assert!(c
        .create_task_for_saiop(id, "Retorno", "normal", "", "")
        .is_err());
    assert!(in_trash(&c, Kind::Saiop, id), "continua na Lixeira");
}

/// U ligado a T: A manda T para a Lixeira, B edita o horário de U, os dois
/// sincronizam e A restaura T. U→T intacto em todo passo; a exportação
/// diz "(na Lixeira)" enquanto T está lá. Depois A apaga T de vez: o
/// vínculo de U sai nos dois acervos.
#[test]
fn f6c_use_keeps_link_to_trashed_attendance() {
    let mut w = world();
    let r = resource(&mut w.a, "Projetor", 1);
    let ta = attendance(&mut w.a, "ORG-ATD-0003");
    let mut item = booking(&r, "Servidor A", "2099-01-05T09:00", "2099-01-05T10:00");
    item.saiop_id = Some(ta);
    let u = w.a.save_resource_use(&item, None).unwrap();
    w.sa();
    w.sb();
    let linked = |s: &Store| {
        let t = attendance_id(s, "ORG-ATD-0003");
        (stored_use(s, &u).unwrap().saiop_id, t)
    };
    w.a.delete_saiop_attendance(ta).unwrap();
    let refs = w.a.attendance_references().unwrap();
    assert_eq!(
        refs.get(&ta).map(String::as_str),
        Some("ORG-ATD-0003 (na Lixeira)")
    );
    let (now, t) = linked(&w.a);
    assert_eq!(now, t, "A: o vínculo fica");
    // B edita U sem saber de nada.
    let mut edit = stored_use(&w.b, &u).unwrap();
    edit.uid = u.clone();
    edit.start = "2099-01-05T11:00".into();
    edit.end = "2099-01-05T12:00".into();
    let version = w.b.resource_use_version(&u).unwrap();
    w.b.save_resource_use(&edit, Some(version)).unwrap();
    w.both();
    for store in [&w.a, &w.b] {
        let (now, t) = linked(store);
        assert!(t.is_some() && now == t, "U→T intacto: {now:?} {t:?}");
        assert_eq!(stored_use(store, &u).unwrap().start, "2099-01-05T11:00");
        assert!(in_trash(store, Kind::Saiop, t.unwrap()));
    }
    w.a.restore_item(att(ta)).unwrap();
    w.both();
    for store in [&w.a, &w.b] {
        let (now, t) = linked(store);
        assert!(
            t.is_some() && now == t,
            "depois de restaurar: {now:?} {t:?}"
        );
    }
    w.a.delete_saiop_attendance(ta).unwrap();
    w.a.purge_trash_item(att(ta)).unwrap();
    w.both();
    for store in [&w.a, &w.b] {
        assert!(attendance_id(store, "ORG-ATD-0003").is_none(), "apagado");
        assert_eq!(stored_use(store, &u).unwrap().saiop_id, None, "sem vínculo");
        assert!(cards(store).is_empty(), "{:?}", reasons(store));
    }
}

/// Atendimento na Lixeira com um uso ligado e um uso na Lixeira: a
/// expiração apaga os dois e solta o vínculo.
#[test]
fn f6c_expiry_purges_attendance_and_use() {
    let (_dir, mut c) = local();
    let r = resource(&mut c, "Sala de reunião", 1);
    let t = attendance(&mut c, "ORG-ATD-0004");
    let mut linked = booking(&r, "Servidor A", "2099-02-01T09:00", "2099-02-01T10:00");
    linked.saiop_id = Some(t);
    let linked = c.save_resource_use(&linked, None).unwrap();
    let gone = c
        .save_resource_use(
            &booking(&r, "Servidor B", "2099-02-02T09:00", "2099-02-02T10:00"),
            None,
        )
        .unwrap();
    c.delete_saiop_attendance(t).unwrap();
    c.delete_resource_use(&gone, None).unwrap();
    let old = (chrono::Utc::now() - chrono::Duration::days(40)).to_rfc3339();
    c.conn
        .execute("UPDATE trash SET deleted_at=?1", [old])
        .unwrap();
    assert_eq!(c.purge_expired_trash(30).unwrap(), 2);
    assert!(attendance_id(&c, "ORG-ATD-0004").is_none());
    assert!(stored_use(&c, &gone).is_none());
    assert_eq!(stored_use(&c, &linked).unwrap().saiop_id, None);
}

// --------------------------------------------------------------- usos --

/// Um uso na Lixeira não ocupa o horário; restaurá-lo num horário que outro
/// uso tomou é recusado na transação e ele continua na Lixeira.
#[test]
fn f6c_use_restore_into_occupied_slot_refused() {
    let (_dir, mut c) = local();
    let r = resource(&mut c, "Projetor", 1);
    let u = c
        .save_resource_use(
            &booking(&r, "Servidor A", "2099-03-05T09:00", "2099-03-05T10:00"),
            None,
        )
        .unwrap();
    c.delete_resource_use(&u, None).unwrap();
    assert!(use_trashed(&c, &u), "na Lixeira");
    assert!(stored_use(&c, &u).is_some(), "a linha fica");
    assert!(
        !c.list_resource_uses().unwrap().iter().any(|x| x.uid == u),
        "fora da agenda"
    );
    let v = c
        .save_resource_use(
            &booking(&r, "Servidor B", "2099-03-05T09:30", "2099-03-05T10:30"),
            None,
        )
        .expect("o horário está livre");
    let error = c.restore_item(use_target(&c, &u)).unwrap_err();
    assert_eq!(
        error.to_string(),
        "Esse horário já foi reservado por outro uso; a reserva continua na Lixeira."
    );
    assert!(use_trashed(&c, &u), "continua na Lixeira");
    // Livre de novo, ela volta.
    let mut cancel = stored_use(&c, &v).unwrap();
    cancel.uid = v.clone();
    cancel.status = UseStatus::Cancelled;
    c.save_resource_use(&cancel, None).unwrap();
    c.restore_item(use_target(&c, &u)).unwrap();
    assert!(c.list_resource_uses().unwrap().iter().any(|x| x.uid == u));
}

/// Um uso na Lixeira não é editado, e o recurso dele continua sem poder ser
/// apagado, com palavras que dizem onde estão os usos.
#[test]
fn f6c_trashed_use_edit_refused_and_resource_kept() {
    let (_dir, mut c) = local();
    let r = resource(&mut c, "Notebook", 1);
    let u = c
        .save_resource_use(
            &booking(&r, "Servidor A", "2099-04-05T09:00", "2099-04-05T10:00"),
            None,
        )
        .unwrap();
    c.delete_resource_use(&u, None).unwrap();
    let mut edit = stored_use(&c, &u).unwrap();
    edit.uid = u.clone();
    edit.notes = "Editado na Lixeira".into();
    let error = c.save_resource_use(&edit, None).unwrap_err();
    assert!(error.to_string().contains("Lixeira"), "{error}");
    let error = c.delete_resource(&r, None).unwrap_err();
    assert_eq!(
        error.to_string(),
        "Este recurso tem usos registrados (alguns na Lixeira). Marque-o como Fora de uso ou esvazie a Lixeira primeiro."
    );
    c.purge_trash_item(use_target(&c, &u)).unwrap();
    c.delete_resource(&r, None).unwrap();
}

// ------------------------------------------------------------ planilha --

/// Decisão 8: a linha de planilha que corresponde a um atendimento na
/// Lixeira cria um novo.
#[test]
fn f6c_spreadsheet_row_of_trashed_attendance_creates_new() {
    let (_dir, mut c) = local();
    let first = c
        .preview_saiop_xlsx_bytes(
            "controle.xlsx",
            &spreadsheet(&["ORG-PRO-2026/00011"], "1"),
            true,
        )
        .unwrap();
    c.commit_saiop_import(&first).unwrap();
    let id = attendance_id(&c, "ORG-PRO-2026/00011").unwrap();
    c.delete_saiop_attendance(id).unwrap();
    let again = c
        .preview_saiop_xlsx_bytes(
            "controle-2.xlsx",
            &spreadsheet(&["ORG-PRO-2026/00011"], "2"),
            true,
        )
        .unwrap();
    assert_eq!(again.already_registered, vec![None], "um novo");
    c.commit_saiop_import(&again).unwrap();
    let active = c.list_saiop_attendances_active().unwrap();
    assert_eq!(
        active
            .iter()
            .filter(|a| a.reference_raw == "ORG-PRO-2026/00011")
            .count(),
        1
    );
    assert!(in_trash(&c, Kind::Saiop, id), "o da Lixeira fica lá");
}

/// Desfazer a planilha apaga de vez os atendimentos não editados, solta o
/// vínculo dos usos ligados a eles no mesmo commit e diz quantos; o
/// atendimento na Lixeira não é tocado e fica lá sem lote.
#[test]
fn f6c_undo_batch_clears_use_links() {
    let (_dir, mut c) = local();
    let preview = c
        .preview_saiop_xlsx_bytes(
            "controle.xlsx",
            &spreadsheet(&["ORG-PRO-2026/00021", "ORG-PRO-2026/00022"], "1"),
            true,
        )
        .unwrap();
    let batch = c.commit_saiop_import(&preview).unwrap();
    let gone = attendance_id(&c, "ORG-PRO-2026/00021").unwrap();
    let trashed = attendance_id(&c, "ORG-PRO-2026/00022").unwrap();
    let r = resource(&mut c, "Auditório", 3);
    let mut uses = Vec::new();
    for (start, end, link) in [
        ("2099-05-05T09:00", "2099-05-05T10:00", gone),
        ("2099-05-06T09:00", "2099-05-06T10:00", gone),
        ("2099-05-07T09:00", "2099-05-07T10:00", trashed),
    ] {
        let mut item = booking(&r, "Servidor A", start, end);
        item.saiop_id = Some(link);
        uses.push(c.save_resource_use(&item, None).unwrap());
    }
    c.delete_saiop_attendance(trashed).unwrap();
    let before = c.resource_use_version(&uses[0]).unwrap();
    let (removed, kept, trashed_n, unlinked) = c.undo_saiop_batch_with_links(batch.id).unwrap();
    // O da Lixeira é contado à parte, não entre os mantidos.
    assert_eq!((removed, kept, trashed_n, unlinked), (1, 0, 1, 2));
    assert_eq!(
        crate::saiop::in_trash_sentence(1),
        "1 atendimento ficou na Lixeira."
    );
    assert_eq!(
        crate::saiop::in_trash_sentence(2),
        "2 atendimentos ficaram na Lixeira."
    );
    assert_eq!(crate::saiop::in_trash_sentence(0), "");
    assert_eq!(
        crate::saiop::unlinked_sentence(unlinked),
        "2 reservas perderam o vínculo com o atendimento"
    );
    assert_eq!(crate::saiop::unlinked_sentence(0), "");
    assert!(attendance_id(&c, "ORG-PRO-2026/00021").is_none());
    for uid in &uses[..2] {
        assert_eq!(stored_use(&c, uid).unwrap().saiop_id, None);
    }
    assert!(c.resource_use_version(&uses[0]).unwrap() > before);
    assert_eq!(stored_use(&c, &uses[2]).unwrap().saiop_id, Some(trashed));
    assert!(in_trash(&c, Kind::Saiop, trashed), "fica na Lixeira");
    let batch_of: Option<i64> = c
        .conn
        .query_row(
            "SELECT batch_id FROM saiop_attendances WHERE id=?1",
            [trashed],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(batch_of, None, "sem lote");
}

// ------------------------------------------------- exclusões antigas --

/// RF10: uma exclusão de atendimento e uma de uso, feitas antes da
/// atualização e ainda na fila de B, viram "mover para a Lixeira", com a
/// passagem derivada do uid da alteração, igual nos dois acervos.
#[test]
fn f6c_old_queue_deletes_become_trash() {
    let mut w = world();
    let r = resource(&mut w.a, "Projetor", 1);
    attendance(&mut w.a, "ORG-ATD-0005");
    let u =
        w.a.save_resource_use(
            &booking(&r, "Servidor A", "2099-06-05T09:00", "2099-06-05T10:00"),
            None,
        )
        .unwrap();
    w.sa();
    w.sb();
    let tb = attendance_id(&w.b, "ORG-ATD-0005").unwrap();
    let ut = queue_old(
        &w.b,
        IntranetMutation::DeleteSaiopAttendance { id: tb },
        true,
    );
    let version = w.b.resource_use_version(&u).unwrap();
    let uu = queue_old(
        &w.b,
        IntranetMutation::DeleteResourceUse {
            uid: u.clone(),
            expected_version: Some(version),
        },
        true,
    );
    w.sb();
    w.sa();
    for store in [&w.a, &w.b] {
        let t = attendance_id(store, "ORG-ATD-0005").expect("não apagado");
        assert!(in_trash(store, Kind::Saiop, t), "na Lixeira");
        assert_eq!(passage(store, Kind::Saiop, t).0, converted(&ut));
        assert!(use_trashed(store, &u));
        assert_eq!(
            passage(store, Kind::ResourceUse, use_row(store, &u)).0,
            converted(&uu)
        );
        assert!(cards(store).is_empty(), "{:?}", reasons(store));
    }
}

/// RF10, passo 3: a versão esperada da exclusão antiga do uso é conferida
/// antes da conversão. Diferente: cartão com o envelope original.
#[test]
fn f6c_old_queue_delete_use_with_another_version_is_a_card() {
    let mut w = world();
    let r = resource(&mut w.a, "Projetor", 1);
    let u =
        w.a.save_resource_use(
            &booking(&r, "Servidor A", "2099-07-05T09:00", "2099-07-05T10:00"),
            None,
        )
        .unwrap();
    w.sa();
    w.sb();
    let version = w.b.resource_use_version(&u).unwrap();
    queue_old(
        &w.b,
        IntranetMutation::DeleteResourceUse {
            uid: u.clone(),
            expected_version: Some(version),
        },
        true,
    );
    let mut edit = stored_use(&w.a, &u).unwrap();
    edit.uid = u.clone();
    edit.notes = "Nota nova".into();
    w.a.save_resource_use(&edit, Some(version)).unwrap();
    w.sa();
    w.sb();
    for store in [&w.a, &w.b] {
        assert!(stored_use(store, &u).is_some());
        assert!(!use_trashed(store, &u), "nada movido");
    }
    let card = cards(&w.b)
        .into_iter()
        .find(|c| matches!(c.mutation, IntranetMutation::DeleteResourceUse { .. }))
        .unwrap_or_else(|| panic!("cartão com o original: {:?}", reasons(&w.b)));
    assert!(
        card.reason.contains(crate::intranet::EDIT_CONFLICT),
        "{}",
        card.reason
    );
}

/// RF10: atendimento já apagado de vez: confirmado, nada recriado. Uso já
/// na Lixeira: confirmado sem efeito, a passagem derivada vira apelido.
#[test]
fn f6c_old_queue_delete_of_purged_or_trashed_items() {
    let mut w = world();
    let r = resource(&mut w.a, "Projetor", 1);
    let ta = attendance(&mut w.a, "ORG-ATD-0006");
    let u =
        w.a.save_resource_use(
            &booking(&r, "Servidor A", "2099-08-05T09:00", "2099-08-05T10:00"),
            None,
        )
        .unwrap();
    w.sa();
    w.sb();
    let tb = attendance_id(&w.b, "ORG-ATD-0006").unwrap();
    queue_old(
        &w.b,
        IntranetMutation::DeleteSaiopAttendance { id: tb },
        true,
    );
    let version = w.b.resource_use_version(&u).unwrap();
    let uu = queue_old(
        &w.b,
        IntranetMutation::DeleteResourceUse {
            uid: u.clone(),
            expected_version: Some(version),
        },
        true,
    );
    w.a.delete_saiop_attendance(ta).unwrap();
    w.a.purge_trash_item(att(ta)).unwrap();
    w.a.delete_resource_use(&u, None).unwrap();
    w.sa();
    let first = passage(&w.a, Kind::ResourceUse, use_row(&w.a, &u)).0;
    w.sb();
    w.sa();
    for store in [&w.a, &w.b] {
        assert!(
            attendance_id(store, "ORG-ATD-0006").is_none(),
            "não recriado"
        );
        let (kept, aliases) = passage(store, Kind::ResourceUse, use_row(store, &u));
        assert_eq!(kept, first, "fica a passagem presente");
        assert!(aliases.contains(&converted(&uu)), "{aliases:?}");
        assert!(cards(store).is_empty(), "{:?}", reasons(store));
    }
}

/// RF10, passo 2: uma exclusão de atendimento por número sem prova numa
/// época de identidades vira cartão; nenhum atendimento é tocado.
#[test]
fn f6c_old_queue_delete_attendance_without_proof_is_a_card() {
    let mut w = world();
    attendance(&mut w.a, "ORG-ATD-0007");
    attendance(&mut w.a, "ORG-ATD-0008");
    w.sa();
    w.sb();
    let tb = attendance_id(&w.b, "ORG-ATD-0007").unwrap();
    queue_old(
        &w.b,
        IntranetMutation::DeleteSaiopAttendance { id: tb },
        false,
    );
    w.sb();
    w.sa();
    for store in [&w.a, &w.b] {
        for reference in ["ORG-ATD-0007", "ORG-ATD-0008"] {
            let id = attendance_id(store, reference).unwrap();
            assert!(!in_trash(store, Kind::Saiop, id), "{reference} intocado");
        }
    }
    assert!(
        cards(&w.b)
            .iter()
            .any(|c| matches!(c.mutation, IntranetMutation::DeleteSaiopAttendance { .. })),
        "{:?}",
        reasons(&w.b)
    );
}

/// Numa pasta ainda de formato 8 (sem Lixeira para esses tipos), "Excluir"
/// é recusado com as palavras de sempre, e a exclusão antiga, como a 0.53 a
/// fazia, continua apagando de vez.
#[test]
fn f6c_format_8_folder_keeps_the_old_delete() {
    let mut w = world_of(false);
    let r = resource(&mut w.a, "Projetor", 1);
    let ta = attendance(&mut w.a, "ORG-ATD-0009");
    let u =
        w.a.save_resource_use(
            &booking(&r, "Servidor A", "2099-09-05T09:00", "2099-09-05T10:00"),
            None,
        )
        .unwrap();
    let error = w.a.delete_saiop_attendance(ta).unwrap_err();
    assert_eq!(error.to_string(), crate::intranet::FOLDER_NOT_LEVEL_3);
    crate::f2a_parity::old_delete(&mut w.a, IntranetMutation::DeleteSaiopAttendance { id: ta });
    crate::f2a_parity::old_delete(
        &mut w.a,
        IntranetMutation::DeleteResourceUse {
            uid: u.clone(),
            expected_version: None,
        },
    );
    assert!(
        attendance_id(&w.a, "ORG-ATD-0009").is_none(),
        "apagado de vez"
    );
    assert!(stored_use(&w.a, &u).is_none());
    w.sa();
    w.sb();
    assert!(attendance_id(&w.b, "ORG-ATD-0009").is_none());
    assert!(stored_use(&w.b, &u).is_none());
}

/// Um acervo com um atendimento na Lixeira que grava uma cópia de formato
/// 8 recebe palavras próprias: o que fazer com esses itens.
#[test]
fn f6c_format_8_copy_with_attendance_in_the_lixeira_says_what_to_do() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ponte-sync.ponte");
    let payload = crate::sharedfolder::Payload {
        snapshot: crate::intranet::CabinetSnapshot {
            trash: vec![crate::intranet::TrashRow {
                kind: "saiop".into(),
                item_id: 7,
                document_id: None,
                deleted_at: "2026-12-01T10:00:00+00:00".into(),
                uid: None,
                passage: "b".repeat(32),
                aliases: Vec::new(),
                from_version: Some(1),
            }],
            ..Default::default()
        },
        applied: Vec::new(),
        journal: Vec::new(),
        refs_since: None,
    };
    let request = crate::sharedfolder::WriteRequest {
        lineage: "linhagem-de-teste",
        revision: 1,
        writer: "escritor-de-teste",
        writer_name: "Servidor A",
        schema_version: crate::storage::FOLDER_CONTENT_SCHEMA,
    };
    let error = crate::sharedfolder::write_checked(
        &path,
        KEY,
        &request,
        &payload,
        &crate::sharedfolder::Blobs::default(),
        (crate::sharedfolder::FORMAT, 0),
        None,
        None,
    )
    .unwrap_err()
    .to_string();
    assert!(error.contains("atendimentos ou reservas"), "{error}");
    assert!(error.contains("Lixeira"), "{error}");
    // Abaixo do nível 3 não se restaura nem se apaga de vez: só atualizar.
    assert!(!error.contains("Restaure"), "{error}");
    assert!(
        error.contains("Atualize o Ponte nos outros computadores"),
        "{error}"
    );
    assert!(!path.exists(), "nada gravado");
}

// -------------------------------------------------------------- equipe --

/// Pela equipe, "Excluir" um atendimento e um uso é o "mover"; a exclusão
/// antiga da fila do cliente é convertida pelo principal.
#[test]
fn f6c_team_deletes_move_to_the_lixeira() {
    let mut t = crate::f3a2_tests::Team::new();
    let r = resource(&mut t.host, "Projetor", 2);
    attendance(&mut t.host, "ORG-ATD-0010");
    let u = t
        .host
        .save_resource_use(
            &booking(&r, "Servidor A", "2099-10-05T09:00", "2099-10-05T10:00"),
            None,
        )
        .unwrap();
    let v = t
        .host
        .save_resource_use(
            &booking(&r, "Servidor B", "2099-10-06T09:00", "2099-10-06T10:00"),
            None,
        )
        .unwrap();
    t.client.sync_from_host(false).unwrap();
    let tc = attendance_id(&t.client, "ORG-ATD-0010").unwrap();
    t.client.delete_saiop_attendance(tc).unwrap();
    t.client.delete_resource_use(&u, None).unwrap();
    let th = attendance_id(&t.host, "ORG-ATD-0010").unwrap();
    assert!(in_trash(&t.host, Kind::Saiop, th));
    assert!(use_trashed(&t.host, &u));
    let version = t.client.resource_use_version(&v).unwrap();
    let uv = queue_old(
        &t.client,
        IntranetMutation::DeleteResourceUse {
            uid: v.clone(),
            expected_version: Some(version),
        },
        true,
    );
    t.client.sync_from_host(false).unwrap();
    assert!(use_trashed(&t.host, &v), "na Lixeira do principal");
    assert_eq!(
        passage(&t.host, Kind::ResourceUse, use_row(&t.host, &v)).0,
        converted(&uv)
    );
    assert!(use_trashed(&t.client, &v));
    assert!(cards(&t.client).is_empty(), "{:?}", reasons(&t.client));
}

// ------------------------------------------------------------ revisão --

/// A ficha de B, aberta com a versão do uso, salva depois que A o pôs na
/// Lixeira e o apagou de vez: nada é recriado. Sem versão, o uso apagado de
/// vez também não volta, e as palavras dizem por quê.
#[test]
fn f6c_purged_use_is_not_created_again() {
    let mut w = world();
    let r = resource(&mut w.a, "Projetor", 1);
    let u =
        w.a.save_resource_use(
            &booking(&r, "Servidor A", "2099-09-05T09:00", "2099-09-05T10:00"),
            None,
        )
        .unwrap();
    w.sa();
    w.sb();
    let mut ficha = stored_use(&w.b, &u).unwrap();
    ficha.uid = u.clone();
    let version = w.b.resource_use_version(&u).unwrap();
    w.a.delete_resource_use(&u, None).unwrap();
    w.a.purge_trash_item(use_target(&w.a, &u)).unwrap();
    w.sa();
    w.sb();
    assert!(stored_use(&w.b, &u).is_none(), "apagado em B");
    ficha.notes = "Editado na ficha antiga".into();
    assert!(w.b.save_resource_use(&ficha, Some(version)).is_err());
    let error = w.b.save_resource_use(&ficha, None).unwrap_err().to_string();
    assert!(error.starts_with("Este uso foi apagado de vez"), "{error}");
    assert!(stored_use(&w.b, &u).is_none(), "nada recriado");
    w.sb();
    w.sa();
    assert!(stored_use(&w.a, &u).is_none(), "nada recriado em A");
}

/// Uma importação do SIGADOC não liga o documento a um atendimento avulso
/// que está na Lixeira com a mesma referência: cria outro, e a importação
/// não falha.
#[test]
fn f6c_import_skips_unlinked_attendance_in_the_lixeira() {
    let (_dir, mut c) = local();
    let capture = crate::model::sample_capture();
    let id = attendance(&mut c, &capture.document_number);
    c.delete_saiop_attendance(id).unwrap();
    let document = c.import_capture(&capture).unwrap().document_id;
    let active = c.list_saiop_attendances_active().unwrap();
    assert_eq!(active.len(), 1, "{active:?}");
    assert_eq!(active[0].document_id, Some(document));
    assert_ne!(active[0].id, id);
    let trashed = c
        .list_saiop_attendances()
        .unwrap()
        .into_iter()
        .find(|a| a.id == id)
        .unwrap();
    assert_eq!(trashed.document_id, None, "o da Lixeira não é tocado");
    assert!(in_trash(&c, Kind::Saiop, id));
}

/// Restaurar um uso confere o recurso como quem grava: a quantidade de hoje
/// e o recurso Fora de uso recusam, e o uso continua na Lixeira.
#[test]
fn f6c_use_restore_checks_the_resource_as_a_save() {
    let (_dir, mut c) = local();
    let r = resource(&mut c, "Cadeiras", 2);
    let mut item = booking(&r, "Servidor A", "2099-10-05T09:00", "2099-10-05T10:00");
    item.quantity = 2;
    let u = c.save_resource_use(&item, None).unwrap();
    c.delete_resource_use(&u, None).unwrap();
    let mut res = c
        .list_resources()
        .unwrap()
        .into_iter()
        .find(|x| x.uid == r)
        .unwrap();
    res.quantity = 1;
    c.save_resource(&res, None).unwrap();
    let error = c.restore_item(use_target(&c, &u)).unwrap_err().to_string();
    assert!(error.contains("quantidade"), "{error}");
    assert!(use_trashed(&c, &u));
    res.quantity = 2;
    res.status = crate::resources::ResourceStatus::Inactive;
    c.save_resource(&res, None).unwrap();
    let error = c.restore_item(use_target(&c, &u)).unwrap_err().to_string();
    assert!(error.contains("Fora de uso"), "{error}");
    assert!(use_trashed(&c, &u));
}

/// Os anexos de um atendimento na Lixeira não são acrescentados, renomeados
/// nem excluídos.
#[test]
fn f6c_attachments_of_a_trashed_attendance_stay_as_they_are() {
    let (_dir, mut c) = local();
    let id = attendance(&mut c, "ORG-ATD-0031");
    let owner = crate::attachments::Owner::Attendance(id);
    let file = c
        .add_attachment(owner, "oficio.txt", "", b"Texto do anexo.")
        .unwrap();
    c.delete_saiop_attendance(id).unwrap();
    let words = |e: anyhow::Error| e.to_string();
    let error = words(
        c.add_attachment(owner, "outro.txt", "", b"Outro texto.")
            .unwrap_err(),
    );
    assert!(error.contains("Lixeira"), "{error}");
    let error = words(c.update_attachment_description(file, "Nova").unwrap_err());
    assert!(error.contains("Lixeira"), "{error}");
    let error = words(c.delete_attachment(file).unwrap_err());
    assert!(error.contains("Lixeira"), "{error}");
    assert_eq!(c.list_attachments(owner).unwrap().len(), 1);
}

/// F6d (revisão da F6c): a descrição de um anexo de atendimento na Lixeira
/// não muda, nem registra alteração; restaurado, volta a mudar.
#[test]
fn f6d_attachment_description_of_trashed_attendance_is_refused() {
    let (_dir, mut c) = local();
    let id = attendance(&mut c, "ORG-ATD-0032");
    let owner = crate::attachments::Owner::Attendance(id);
    let file = c
        .add_attachment(owner, "oficio.txt", "Antes", b"Texto do anexo.")
        .unwrap();
    c.delete_saiop_attendance(id).unwrap();
    let before = c.item_version("attachment", file).unwrap().version;
    let error = c
        .update_attachment_description(file, "Depois")
        .unwrap_err()
        .to_string();
    assert_eq!(
        error,
        "Atendimento na Lixeira. Restaure-o antes de mexer nos anexos."
    );
    assert_eq!(c.item_version("attachment", file).unwrap().version, before);
    let description = |c: &Store| c.list_attachments(owner).unwrap()[0].description.clone();
    assert_eq!(description(&c), "Antes");
    c.restore_item(att(id)).unwrap();
    c.update_attachment_description(file, "Depois").unwrap();
    assert_eq!(description(&c), "Depois");
}
