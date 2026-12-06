//! E1 (`desenho-fechamento-v4.md` §7.3, contrato C9): a confirmação de
//! substituir o acervo fica ligada à cópia mostrada na pergunta (ficha
//! `ReplaceToken`); quem entra na pasta com fila leva as criações da fila,
//! e o resto vira cartão.

use crate::intranet::{IntranetConfig, IntranetMode, IntranetMutation, ReplaceToken};
use crate::manual::ManualFields;
use crate::storage::Store;
use std::path::Path;

const KEY: &str = "senha-de-teste-123";

fn folder_config(member: &str, file: &Path) -> IntranetConfig {
    IntranetConfig {
        mode: IntranetMode::SharedFolder,
        member_name: member.into(),
        folder_files: vec![file.display().to_string()],
        folder_key: KEY.into(),
        ..IntranetConfig::default()
    }
}

fn fields(title: &str) -> ManualFields {
    ManualFields {
        kind: "ligacao".into(),
        title: title.into(),
        origin: "Setor A".into(),
        document_date: String::new(),
        text: format!("Texto de {title}"),
    }
}

fn exchange(store: &mut Store, token: Option<&ReplaceToken>) -> anyhow::Result<()> {
    let cfg = store.load_intranet_config().unwrap();
    store
        .sync_with_folders(&cfg, KEY, token, &crate::ai::Reporter::silent())
        .map(|_| ())
}

fn titles(store: &Store) -> Vec<String> {
    let mut all: Vec<String> = store
        .list_documents("")
        .unwrap()
        .into_iter()
        .map(|d| d.title)
        .collect();
    all.sort();
    all
}

fn folder_titles(file: &Path) -> Vec<String> {
    let found = crate::sharedfolder::read_any(file, KEY).unwrap();
    let copy = match found {
        Some(crate::sharedfolder::Found::Copy(copy)) => copy,
        _ => panic!("a pasta não tem cópia"),
    };
    let mut all: Vec<String> = copy
        .payload
        .snapshot
        .captures
        .iter()
        .map(|c| c.capture.title.clone())
        .collect();
    all.sort();
    all
}

/// The file written at the destination of the folder (`-g3`), or the one
/// configured when there is none yet.
fn current_file(configured: &Path) -> std::path::PathBuf {
    let g3 = crate::sharedfolder::g3_path(configured);
    if g3.is_file() {
        g3
    } else {
        configured.to_path_buf()
    }
}

/// A computer A that made the folder with one record, and the folder file.
fn folder_of_a(dir: &Path) -> (Store, std::path::PathBuf) {
    let drive = dir.join("Drive");
    std::fs::create_dir_all(&drive).unwrap();
    let file = drive.join("ponte-sync.ponte");
    let mut a = Store::open(&dir.join("a").join("acervo.sqlite3")).unwrap();
    a.save_intranet_config(&folder_config("Servidor A", &file))
        .unwrap();
    a.create_manual_document(&fields("Registro de A")).unwrap();
    exchange(&mut a, None).unwrap();
    (a, file)
}

/// A computer B that never synchronized, pointed at `file`.
fn newcomer(dir: &Path, file: &Path) -> Store {
    let mut b = Store::open(&dir.join("b").join("acervo.sqlite3")).unwrap();
    b.save_intranet_config(&folder_config("Servidor B", file))
        .unwrap();
    b
}

fn backups(dir: &Path) -> usize {
    std::fs::read_dir(dir.join("b").join("copias-antes-da-substituicao"))
        .map(|entries| entries.count())
        .unwrap_or(0)
}

/// The folder changes between the question and the "sim": the exchange asks
/// again, bound to the copy read now, and replaces nothing.
#[test]
fn e1_confirmation_bound_to_shown_copy() {
    let dir = tempfile::tempdir().unwrap();
    let (mut a, file) = folder_of_a(dir.path());
    let mut b = newcomer(dir.path(), &file);
    b.create_manual_document(&fields("Registro de B")).unwrap();

    // The question says what comes in and carries its token.
    let error = exchange(&mut b, None).unwrap_err().to_string();
    let (text, shown) = crate::replace::question(&error).expect("a pergunta com a ficha");
    let revision = shown.revision();
    assert!(revision > 0, "{shown:?}");
    assert!(
        text.contains(&format!(
            "Pasta “Drive”, revisão {revision}, 1 documento, gravada em "
        )),
        "{text}"
    );
    assert!(!text.contains("[ficha:"), "{text}");
    assert!(
        !crate::replace::shown(&error).contains("[ficha:"),
        "{error}"
    );

    // A writes again before the "sim".
    a.create_manual_document(&fields("Outro registro de A"))
        .unwrap();
    exchange(&mut a, None).unwrap();
    let error = exchange(&mut b, Some(&shown)).unwrap_err().to_string();
    let (again, now) = crate::replace::question(&error).expect("pergunta de novo");
    assert!(now.revision() > revision, "{now:?}");
    assert!(
        again.starts_with(&format!(
            "A cópia da pasta mudou desde a pergunta (era a revisão {revision}, agora é a {}). Confirme de novo para continuar.",
            now.revision()
        )),
        "{again}"
    );
    // Nothing replaced, nothing kept yet, the queue whole.
    assert_eq!(titles(&b), ["Registro de B"]);
    assert_eq!(b.list_offline_outbox().unwrap().len(), 1);
    assert_eq!(backups(dir.path()), 0);

    // The "sim" to the copy shown now goes on.
    exchange(&mut b, Some(&now)).unwrap();
    assert!(titles(&b).contains(&"Outro registro de A".to_owned()));
    assert_eq!(backups(dir.path()), 1);
}

/// A queue of a computer that never synchronized: the creations go in, with
/// what was done to them (a note, a task, the exclusion of one); the edit of
/// an item the folder already has (and its import) and a project become
/// cards.
#[test]
fn e1_queue_edit_of_folder_item_becomes_card() {
    let dir = tempfile::tempdir().unwrap();
    let (mut a, file) = folder_of_a(dir.path());
    let shared = crate::model::sample_capture();
    a.import_capture(&shared).unwrap();
    exchange(&mut a, None).unwrap();

    let mut b = newcomer(dir.path(), &file);
    // The same record the folder has, imported here too, and a note on it.
    let theirs = b.import_capture(&shared).unwrap().document_id;
    b.save_note(theirs, "Nota de B no registro da pasta")
        .unwrap();
    // A record made here, with a note and a task.
    let mine = b
        .create_manual_document(&fields("Registro de B"))
        .unwrap()
        .document_id;
    b.save_note(mine, "Nota de B").unwrap();
    let mut task = crate::tasks::Task::new(mine);
    task.title = "Tarefa de B".into();
    b.save_task(&task).unwrap();
    // A project, and a record made and excluded here.
    b.save_project(&crate::projects::Project::new("Projeto de B"))
        .unwrap();
    let gone = b
        .create_manual_document(&fields("Registro apagado"))
        .unwrap()
        .document_id;
    b.delete_document(gone).unwrap();

    let error = exchange(&mut b, None).unwrap_err().to_string();
    let shown = crate::replace::token_of(&error);
    exchange(&mut b, Some(&shown)).unwrap();

    // The creation came in, with its note and task, and went to the folder.
    let folder = folder_titles(&current_file(&file));
    assert!(folder.contains(&"Registro de B".to_owned()), "{folder:?}");
    // The record made and excluded here stays excluded (in the Lixeira).
    assert!(b
        .list_documents("")
        .unwrap()
        .iter()
        .all(|d| d.title != "Registro apagado"));
    let doc = b
        .list_documents("")
        .unwrap()
        .into_iter()
        .find(|d| d.title == "Registro de B")
        .expect("o registro de B");
    assert_eq!(b.load_document(doc.id).unwrap().note, "Nota de B");
    assert!(b
        .list_tasks()
        .unwrap()
        .iter()
        .any(|t| t.title == "Tarefa de B"));
    // The folder's record keeps its note; the edit is a card.
    let there = b
        .list_documents("")
        .unwrap()
        .into_iter()
        .find(|d| d.document_number == shared.document_number)
        .expect("o registro da pasta");
    assert_ne!(
        b.load_document(there.id).unwrap().note,
        "Nota de B no registro da pasta"
    );
    let cards = b.list_sync_conflicts().unwrap();
    let carded = |pick: &dyn Fn(&IntranetMutation) -> bool| cards.iter().any(|c| pick(&c.mutation));
    assert!(
        carded(
            &|m| matches!(m, IntranetMutation::SaveNote { note, .. } if note == "Nota de B no registro da pasta")
        ),
        "{cards:?}"
    );
    assert!(
        carded(
            &|m| matches!(m, IntranetMutation::ImportCapture { capture, .. } if capture.document_number == shared.document_number)
        ),
        "{cards:?}"
    );
    assert!(b
        .list_projects()
        .unwrap()
        .iter()
        .all(|p| p.name != "Projeto de B"));
    assert!(!cards.is_empty());
    assert!(b.list_offline_outbox().unwrap().is_empty());
    assert_eq!(backups(dir.path()), 1);
}

/// The main computer is replaced by another library between the question
/// and the "sim": the exchange asks again, bound to what it serves now.
#[test]
fn e1_team_generation_changed_after_question() {
    use crate::intranet::{generate_token, HostServer};
    let dir = tempfile::tempdir().unwrap();
    let host_path = dir.path().join("host.sqlite3");
    let token = generate_token();
    let host_config = |member: &str| IntranetConfig {
        mode: IntranetMode::Host,
        member_name: member.into(),
        bind_addr: "127.0.0.1:0".into(),
        cabinet_token: token.clone(),
        ..IntranetConfig::default()
    };
    let mut host = Store::open(&host_path).unwrap();
    host.save_intranet_config(&host_config("Servidor A"))
        .unwrap();
    host.create_manual_document(&fields("Registro do principal"))
        .unwrap();
    // Another library, made apart, that will take the main computer's place.
    let other_path = dir.path().join("outro.sqlite3");
    let mut other = Store::open(&other_path).unwrap();
    other
        .save_intranet_config(&host_config("Servidor A"))
        .unwrap();
    other
        .create_manual_document(&fields("Registro do outro acervo"))
        .unwrap();
    let mut server = HostServer::start(host_path.clone(), "127.0.0.1:0").unwrap();
    let mut client = Store::open(&dir.path().join("c").join("acervo.sqlite3")).unwrap();
    client
        .save_intranet_config(&IntranetConfig {
            mode: IntranetMode::Client,
            member_name: "Servidor B".into(),
            host_url: format!("http://{}", server.local_addr()),
            cabinet_token: token.clone(),
            ..IntranetConfig::default()
        })
        .unwrap();
    client.sync_from_host(false).unwrap();
    // The main computer serves another library: the question.
    server.stop();
    drop(host);
    let swap = |from: &Path| {
        for suffix in ["-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", host_path.display()));
        }
        std::fs::copy(from, &host_path).unwrap();
    };
    let first_copy = dir.path().join("primeiro.sqlite3");
    {
        let moved = Store::open(&other_path).unwrap();
        moved.backup(&first_copy).unwrap();
    }
    swap(&first_copy);
    let restart = |server: &mut HostServer, client: &mut Store| {
        *server = HostServer::start(host_path.clone(), "127.0.0.1:0").unwrap();
        let mut cfg = client.load_intranet_config().unwrap();
        cfg.host_url = format!("http://{}", server.local_addr());
        client.save_intranet_config(&cfg).unwrap();
    };
    restart(&mut server, &mut client);
    let error = client.sync_from_host(false).unwrap_err().to_string();
    let shown = crate::replace::token_of(&error);
    assert!(matches!(shown, ReplaceToken::Team { .. }), "{shown:?}");

    // Before the "sim", the main computer is swapped again: another history.
    server.stop();
    let mut third = Store::open(&dir.path().join("terceiro.sqlite3")).unwrap();
    third
        .save_intranet_config(&host_config("Servidor A"))
        .unwrap();
    third
        .create_manual_document(&fields("Registro do terceiro acervo"))
        .unwrap();
    let third_copy = dir.path().join("terceiro-copia.sqlite3");
    third.backup(&third_copy).unwrap();
    drop(third);
    swap(&third_copy);
    restart(&mut server, &mut client);
    let before = titles(&client);
    let error = client
        .sync_from_host_confirmed(false, Some(&shown))
        .unwrap_err()
        .to_string();
    let (again, now) = crate::replace::question(&error).expect("pergunta de novo");
    assert_ne!(now, shown);
    assert!(
        again.starts_with("O acervo do computador principal mudou desde a pergunta (")
            && again.contains("Confirme de novo para continuar."),
        "{again}"
    );
    assert_eq!(titles(&client), before, "nada substituído");

    // The "sim" to what it serves now goes on.
    client.sync_from_host_confirmed(false, Some(&now)).unwrap();
    assert_eq!(titles(&client), ["Registro do terceiro acervo"]);
    server.stop();
}

/// A library with its own work, entering a team for the first time: the
/// first "sim" contacts no one (`recovery`); then the main computer is read
/// and a second question says what comes in, bound to it. A folder's token
/// or an old one replaces nothing; the main computer changing before the
/// "sim" asks again.
#[test]
fn e1_team_first_entry_in_two_steps() {
    use crate::intranet::{generate_token, HostServer};
    let dir = tempfile::tempdir().unwrap();
    let host_path = dir.path().join("host.sqlite3");
    let token = generate_token();
    let mut host = Store::open(&host_path).unwrap();
    host.save_intranet_config(&IntranetConfig {
        mode: IntranetMode::Host,
        member_name: "Servidor A".into(),
        bind_addr: "127.0.0.1:0".into(),
        cabinet_token: token.clone(),
        ..IntranetConfig::default()
    })
    .unwrap();
    host.create_manual_document(&fields("Registro do principal"))
        .unwrap();
    let mut server = HostServer::start(host_path.clone(), "127.0.0.1:0").unwrap();
    let client_dir = dir.path().join("c");
    let mut client = Store::open(&client_dir.join("acervo.sqlite3")).unwrap();
    client
        .create_manual_document(&fields("Registro de B"))
        .unwrap();
    client
        .save_intranet_config(&IntranetConfig {
            mode: IntranetMode::Client,
            member_name: "Servidor B".into(),
            host_url: format!("http://{}", server.local_addr()),
            cabinet_token: token.clone(),
            ..IntranetConfig::default()
        })
        .unwrap();
    let kept = || {
        std::fs::read_dir(client_dir.join("copias-antes-da-substituicao"))
            .map(|entries| entries.count())
            .unwrap_or(0)
    };
    let mine = || vec!["Registro de B".to_owned()];

    // 1. Asked before anything is read from the main computer.
    let error = client.sync_from_host(false).unwrap_err().to_string();
    let first = crate::replace::token_of(&error);

    // A folder's token is no "sim" to it: the first question again, without
    // contacting the main computer (none answers at this address).
    let folder = ReplaceToken::Folder {
        lineage: "ORG-0001".into(),
        destination: 3,
        revision: 1,
        content: "abc".into(),
    };
    let mut cfg = client.load_intranet_config().unwrap();
    let address = cfg.host_url.clone();
    cfg.host_url = "http://127.0.0.1:9".into();
    client.save_intranet_config(&cfg).unwrap();
    let error = client
        .sync_from_host_confirmed(false, Some(&folder))
        .unwrap_err()
        .to_string();
    assert_eq!(
        crate::replace::token_of(&error),
        crate::replace::first_entry(),
        "{error}"
    );
    cfg.host_url = address;
    client.save_intranet_config(&cfg).unwrap();
    assert_eq!(titles(&client), mine());
    assert_eq!(kept(), 0);

    // 2. The first "sim": the main computer is read, and the second
    // question says what comes in, bound to it.
    let error = client
        .sync_from_host_confirmed(false, Some(&first))
        .unwrap_err()
        .to_string();
    let (text, shown) = crate::replace::question(&error).expect("a segunda pergunta");
    let revision = shown.revision();
    assert!(revision > 0, "{shown:?}");
    assert_ne!(shown, first);
    assert!(!text.contains("mudou desde a pergunta"), "{text}");
    assert!(
        text.contains(&format!("revisão {revision}, 1 documento")),
        "{text}"
    );
    assert_eq!(titles(&client), mine());
    assert_eq!(kept(), 0);
    // The first "sim" again is no answer to the second question either.
    let error = client
        .sync_from_host_confirmed(false, Some(&first))
        .unwrap_err()
        .to_string();
    assert_eq!(crate::replace::token_of(&error), shown);
    assert_eq!(titles(&client), mine());

    // 3. The main computer changes before the "sim": asked again.
    server.stop();
    host.create_manual_document(&fields("Outro registro do principal"))
        .unwrap();
    server = HostServer::start(host_path.clone(), "127.0.0.1:0").unwrap();
    let mut cfg = client.load_intranet_config().unwrap();
    cfg.host_url = format!("http://{}", server.local_addr());
    client.save_intranet_config(&cfg).unwrap();
    let error = client
        .sync_from_host_confirmed(false, Some(&shown))
        .unwrap_err()
        .to_string();
    let (again, now) = crate::replace::question(&error).expect("pergunta de novo");
    assert!(now.revision() > revision, "{now:?}");
    assert!(
        again.starts_with("O acervo do computador principal mudou desde a pergunta ("),
        "{again}"
    );
    assert!(again.contains("2 documentos"), "{again}");
    assert_eq!(titles(&client), mine());
    assert_eq!(kept(), 0);

    // The "sim" to what it serves now goes on.
    client.sync_from_host_confirmed(false, Some(&now)).unwrap();
    assert_eq!(
        titles(&client),
        ["Outro registro do principal", "Registro do principal"]
    );
    assert_eq!(kept(), 1);
    server.stop();
}

/// A task of the queue names a project and a category the same queue made
/// (they are cards): it goes in without them, in the folder's copy and in
/// what its journal says.
#[test]
fn e1_queue_task_without_project_and_category_of_cards() {
    let dir = tempfile::tempdir().unwrap();
    let (_a, file) = folder_of_a(dir.path());
    let mut b = newcomer(dir.path(), &file);
    let project = b
        .save_project(&crate::projects::Project::new("Projeto de B"))
        .unwrap();
    let category = b
        .save_category(&crate::categories::Category::new("Categoria de B", 1))
        .unwrap();
    let mine = b
        .create_manual_document(&fields("Registro de B"))
        .unwrap()
        .document_id;
    let mut task = crate::tasks::Task::new(mine);
    task.title = "Tarefa de B".into();
    task.project_uid = project.uid.clone();
    task.categories = vec![category.uid.clone()];
    b.save_task(&task).unwrap();

    let error = exchange(&mut b, None).unwrap_err().to_string();
    let shown = crate::replace::token_of(&error);
    exchange(&mut b, Some(&shown)).unwrap();

    let found = crate::sharedfolder::read_any(&current_file(&file), KEY).unwrap();
    let Some(crate::sharedfolder::Found::Copy(copy)) = found else {
        panic!("a pasta não tem cópia");
    };
    let there = copy
        .payload
        .snapshot
        .tasks
        .iter()
        .find(|t| t.title == "Tarefa de B")
        .expect("a tarefa de B na pasta");
    assert!(there.project_uid.is_empty(), "{there:?}");
    assert!(there.categories.is_empty(), "{there:?}");
    let said: Vec<&crate::tasks::Task> = copy
        .payload
        .journal
        .iter()
        .filter_map(|e| match &e.mutation {
            IntranetMutation::SaveTask { task, .. } if task.title == "Tarefa de B" => Some(task),
            _ => None,
        })
        .collect();
    assert!(!said.is_empty(), "a tarefa no diário da pasta");
    for task in said {
        assert!(task.project_uid.is_empty(), "{task:?}");
        assert!(task.categories.is_empty(), "{task:?}");
    }
    assert!(b
        .list_projects()
        .unwrap()
        .iter()
        .all(|p| p.name != "Projeto de B"));
}

/// A creation of the queue waits while the folder is of format 8, and the
/// library, now the folder's, gets a note on the folder's record of the same
/// number. Once the folder rises, the note lands on the folder's record and
/// the creation comes in with a number of its own: the two numberings never
/// mix.
#[test]
fn e1_waiting_creation_and_note_on_folder_record_of_same_number() {
    let dir = tempfile::tempdir().unwrap();
    let (mut a, file) = folder_of_a(dir.path());
    let theirs = a.list_documents("").unwrap()[0].id;
    let mut b = newcomer(dir.path(), &file);
    let mine = b
        .create_manual_document(&fields("Registro de B"))
        .unwrap()
        .document_id;
    assert_eq!(mine, theirs, "o mesmo número nos dois acervos");
    crate::idents::hooks::PROMOTION.with(|c| c.set(true));

    // B joins the folder only read: the creation waits.
    let error = exchange(&mut b, None).unwrap_err().to_string();
    // Said in the question (checked at the end).
    let said = error.contains("não aparecem aqui até lá");
    let shown = crate::replace::token_of(&error);
    exchange(&mut b, Some(&shown)).unwrap();
    assert_eq!(titles(&b), ["Registro de A"]);
    assert!(!b.list_offline_outbox().unwrap().is_empty());
    // A note on the folder's record, of the same number.
    b.save_note(theirs, "Nota de B no registro de A").unwrap();

    // A raises the folder; B exchanges again.
    exchange(&mut a, None).unwrap();
    assert!(crate::sharedfolder::g3_path(&file).is_file());
    let mut cfg = b.load_intranet_config().unwrap();
    cfg.folder_files = vec![current_file(&file).display().to_string()];
    b.save_intranet_config(&cfg).unwrap();
    exchange(&mut b, None).unwrap();
    assert!(b.list_offline_outbox().unwrap().is_empty());
    assert!(b.list_sync_conflicts().unwrap().is_empty());
    let by_title = |title: &str| {
        b.list_documents("")
            .unwrap()
            .into_iter()
            .find(|d| d.title == title)
            .unwrap_or_else(|| panic!("{title}"))
    };
    let folder_record = by_title("Registro de A");
    assert_eq!(
        b.load_document(folder_record.id).unwrap().note,
        "Nota de B no registro de A"
    );
    let created = by_title("Registro de B");
    assert_ne!(created.id, folder_record.id);
    assert_ne!(
        b.load_document(created.id).unwrap().note,
        "Nota de B no registro de A"
    );
    assert!(folder_titles(&current_file(&file)).contains(&"Registro de B".to_owned()));
    assert!(
        said,
        "a pergunta diz que as criações não aparecem aqui até lá"
    );
}

/// The same as above with an edit of the folder's manual record (its
/// number, the same local number as the waiting creation). An edit without
/// proofs across the rise is a card with its text, as without any waiting
/// queue (F4a: it goes by its number only on the copy it was made on): never
/// on the creation, which comes in with its own title and number.
#[test]
fn e1_waiting_creation_and_edit_of_folder_manual_record_of_same_number() {
    let dir = tempfile::tempdir().unwrap();
    let (mut a, file) = folder_of_a(dir.path());
    let theirs = a.list_documents("").unwrap()[0].id;
    let mut b = newcomer(dir.path(), &file);
    let mine = b
        .create_manual_document(&fields("Registro de B"))
        .unwrap()
        .document_id;
    assert_eq!(mine, theirs, "o mesmo número nos dois acervos");
    crate::idents::hooks::PROMOTION.with(|c| c.set(true));

    let error = exchange(&mut b, None).unwrap_err().to_string();
    let shown = crate::replace::token_of(&error);
    exchange(&mut b, Some(&shown)).unwrap();
    assert_eq!(titles(&b), ["Registro de A"]);
    // An edit of the folder's manual record, of the same number.
    b.update_manual_document(theirs, &fields("Registro de A editado por B"))
        .unwrap();

    exchange(&mut a, None).unwrap();
    assert!(crate::sharedfolder::g3_path(&file).is_file());
    let mut cfg = b.load_intranet_config().unwrap();
    cfg.folder_files = vec![current_file(&file).display().to_string()];
    b.save_intranet_config(&cfg).unwrap();
    exchange(&mut b, None).unwrap();
    assert!(b.list_offline_outbox().unwrap().is_empty());
    assert_eq!(
        titles(&b),
        ["Registro de A", "Registro de B"],
        "a criação com o seu título, o registro da pasta intacto"
    );
    let numbers: Vec<String> = b
        .list_documents("")
        .unwrap()
        .into_iter()
        .map(|d| d.document_number)
        .collect();
    assert_ne!(numbers[0], numbers[1], "{numbers:?}");
    assert_eq!(
        folder_titles(&current_file(&file)),
        ["Registro de A", "Registro de B"]
    );
    let cards = b.list_sync_conflicts().unwrap();
    assert_eq!(cards.len(), 1, "{cards:#?}");
    assert!(
        matches!(&cards[0].mutation, IntranetMutation::ImportCapture { capture, .. } if capture.title == "Registro de A editado por B"),
        "{cards:#?}"
    );
}
