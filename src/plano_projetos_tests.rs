//! `--import-plan` with `projects`, `categories` and `without_document`
//! (item 2 of `PROPOSTA_LINHA_DE_COMANDO_PLANOS.md`, §4.3): a plan creates
//! the projects and categories it names when they are missing and leaves
//! the existing ones alone (same name key as the screens: accents and case
//! ignored), an archived one with the same name is an error, and a plan may
//! post tasks without a record, linked to a project. Tests only.
//!
//! The plans and the answers are handled as JSON, as the command reads and
//! writes them. Written before the code: on `8aeccd6` every plan here is
//! refused with "campo desconhecido".
#![allow(clippy::all)]

use crate::categories::Category;
use crate::f3a2_tests::{fsync, two};
use crate::intranet::{IntranetConfig, IntranetMode, IntranetMutation};
use crate::plan_import::{parse_plan, Plan};
use crate::projects::{Project, ProjectStatus};
use crate::storage::Store;
use serde_json::{json, Value};

const REQUEST: &str = "5d1c0b7e-2f43-4c1a-9a51-0b6f2a7d9e10";
const PROJECT: &str = "Reunião com fornecedor X";

fn library() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("acervo.sqlite3")).unwrap();
    (dir, store)
}
fn shared_folder(store: &mut Store) {
    let config = IntranetConfig {
        mode: IntranetMode::SharedFolder,
        member_name: "Membro de teste".into(),
        folder_files: vec!["ponte-sync-teste.ponte".into()],
        folder_writer: uuid::Uuid::new_v4().simple().to_string(),
        ..store.load_intranet_config().unwrap()
    };
    store.save_intranet_config(&config).unwrap();
}

/// A plan as the file would bring it.
fn plan_of(value: &Value) -> Plan {
    parse_plan(&serde_json::to_vec(value).unwrap()).unwrap()
}
/// The refusal of a plan, at parsing or at running, as the command says it.
fn refusal(store: &mut Store, value: &Value) -> String {
    match parse_plan(&serde_json::to_vec(value).unwrap()) {
        Err(error) => format!("{error:#}"),
        Ok(plan) => format!(
            "{:#}",
            store
                .import_plan(&plan, false)
                .err()
                .expect("the plan must be refused")
        ),
    }
}
fn run(store: &mut Store, value: &Value, dry_run: bool) -> Value {
    let result = store.import_plan(&plan_of(value), dry_run).unwrap();
    serde_json::to_value(&result).unwrap()
}

/// A record, a project, a category and two tasks in the project.
fn full_plan() -> Value {
    json!({
        "request_id": REQUEST,
        "projects": [{
            "name": PROJECT,
            "objective": "Fechar o contrato com o fornecedor.",
            "assignee": "Equipe",
            "status": "ativo",
            "start_date": "2026-11-25",
            "target_date": "2026-12-10"
        }],
        "categories": [{"name": "Fornecedores"}],
        "document": {
            "title": "Reunião com o fornecedor X",
            "text": "Pauta e encaminhamentos da reunião.",
            "type": "reuniao",
            "categories": ["Fornecedores"]
        },
        "tasks": [
            {"title": "Examinar a proposta", "action": "examinar",
             "project": PROJECT, "categories": ["fornecedores"]},
            {"title": "Responder ao fornecedor", "action": "responder",
             "project": "REUNIAO COM FORNECEDOR X"}
        ]
    })
}
/// Only a project and its tasks, no record.
fn project_only_plan() -> Value {
    json!({
        "request_id": REQUEST,
        "without_document": true,
        "projects": [{"name": PROJECT}],
        "tasks": [
            {"title": "Ligar para o fornecedor", "action": "acompanhar", "project": PROJECT},
            {"title": "Conferir a proposta", "action": "examinar", "project": PROJECT}
        ]
    })
}

/// Everything a refused plan or a dry run must not touch.
fn traces(store: &Store) -> (usize, usize, usize, usize, usize, bool) {
    (
        store.list_projects().unwrap().len(),
        store.list_categories().unwrap().len(),
        store.list_documents("").unwrap().len(),
        store.list_tasks().unwrap().len(),
        store.list_offline_outbox().unwrap().len(),
        store
            .conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='plan_import_log')",
                [],
                |r| r.get(0),
            )
            .unwrap(),
    )
}
fn project_named(store: &Store, name: &str) -> Option<Project> {
    store
        .list_projects()
        .unwrap()
        .into_iter()
        .find(|p| p.name == name)
}
fn category_named(store: &Store, name: &str) -> Option<Category> {
    store
        .list_categories()
        .unwrap()
        .into_iter()
        .find(|c| c.name == name)
}
fn plan_tasks(store: &Store) -> Vec<crate::tasks::Task> {
    let uids: Vec<String> = (0..2)
        .map(|i| crate::plan_import::uid(REQUEST, i))
        .collect();
    store
        .list_tasks()
        .unwrap()
        .into_iter()
        .filter(|t| uids.contains(&t.uid))
        .collect()
}
fn entry<'a>(result: &'a Value, list: &str, index: usize) -> &'a Value {
    &result[list][index]
}
fn uid_of(result: &Value, list: &str, index: usize) -> String {
    entry(result, list, index)["uid"]
        .as_str()
        .unwrap_or_else(|| panic!("{list}[{index}] has no uid: {result}"))
        .to_owned()
}

// ---------------------------------------------------- create or existing --

/// A project and a category that are not in the library are created, with
/// the fields of the plan; the record and the tasks get them, and the
/// answer says `created`, with the uid.
#[test]
fn what_is_missing_is_created_and_the_record_and_tasks_get_it() {
    let (_dir, mut store) = library();
    let result = run(&mut store, &full_plan(), false);
    assert_eq!(result["ok"], true, "{result}");
    let project = entry(&result, "project_results", 0);
    assert_eq!(project["outcome"], "created", "{result}");
    assert_eq!(project["state"], "present", "{result}");
    assert_eq!(project["created_now"], true, "{result}");
    let category = entry(&result, "category_results", 0);
    assert_eq!(category["outcome"], "created", "{result}");
    assert_eq!(category["created_now"], true, "{result}");

    let stored = project_named(&store, PROJECT).expect("the project was created");
    assert_eq!(stored.uid, uid_of(&result, "project_results", 0));
    assert_eq!(stored.objective, "Fechar o contrato com o fornecedor.");
    assert_eq!(stored.assignee, "Equipe");
    assert_eq!(stored.status, ProjectStatus::Ativo);
    assert_eq!(
        (stored.start_date.as_str(), stored.target_date.as_str()),
        ("2026-11-25", "2026-12-10")
    );
    let fornecedores = category_named(&store, "Fornecedores").expect("the category was created");
    assert_eq!(fornecedores.uid, uid_of(&result, "category_results", 0));
    assert!(!fornecedores.archived);

    let document = result["document"]["id"].as_i64().unwrap();
    assert_eq!(
        store.document_categories(document).unwrap(),
        vec![fornecedores.uid.clone()]
    );
    let tasks = plan_tasks(&store);
    assert_eq!(tasks.len(), 2);
    assert!(
        tasks.iter().all(|t| t.project_uid == stored.uid),
        "{tasks:?}"
    );
    assert!(tasks.iter().all(|t| t.document_id == Some(document)));
    assert!(tasks
        .iter()
        .any(|t| t.categories == vec![fornecedores.uid.clone()]));
}

/// The same names with other accents and case find the project and the
/// category that exist: they are reported `existing`, with their uids, and
/// nothing of them is changed.
#[test]
fn existing_ones_are_found_by_the_name_key_and_left_alone() {
    let (_dir, mut store) = library();
    let mut mine = Project::new("Reuniao com Fornecedor x");
    mine.objective = "O objetivo da pessoa.".into();
    let mine = store.save_project(&mine).unwrap();
    let ours = store
        .save_category(&Category::new("FORNECEDORÊS", 7))
        .unwrap();
    let mut plan = full_plan();
    plan["categories"] = json!([{"name": "fornecedores"}]);
    plan["projects"][0]["name"] = json!("REUNIÃO COM FORNECEDOR X");
    plan["document"]["categories"] = json!(["Fornecedôres"]);
    let before = (
        store.project_version(&mine.uid).unwrap(),
        store.category_version(&ours.uid).unwrap(),
    );
    let result = run(&mut store, &plan, false);

    let project = entry(&result, "project_results", 0);
    assert_eq!(project["outcome"], "existing", "{result}");
    assert_eq!(project["uid"], mine.uid.as_str(), "{result}");
    assert_eq!(project["created_now"], false, "{result}");
    let category = entry(&result, "category_results", 0);
    assert_eq!(category["outcome"], "existing", "{result}");
    assert_eq!(category["uid"], ours.uid.as_str(), "{result}");

    assert_eq!(store.list_projects().unwrap(), vec![mine.clone()]);
    assert_eq!(store.list_categories().unwrap(), vec![ours.clone()]);
    assert_eq!(
        (
            store.project_version(&mine.uid).unwrap(),
            store.category_version(&ours.uid).unwrap(),
        ),
        before
    );
    let tasks = plan_tasks(&store);
    assert!(tasks.iter().all(|t| t.project_uid == mine.uid), "{tasks:?}");
    let document = result["document"]["id"].as_i64().unwrap();
    assert_eq!(store.document_categories(document).unwrap(), vec![ours.uid]);
}

/// An archived project or category with the same name is an error that
/// names the field and the position, and nothing is written.
#[test]
fn an_archived_one_with_the_same_name_is_refused_and_nothing_is_written() {
    let (_dir, mut store) = library();
    let mut old = Project::new("Reunião com fornecedor X");
    old.status = ProjectStatus::Arquivado;
    store.save_project(&old).unwrap();
    let before = traces(&store);
    let said = refusal(&mut store, &full_plan());
    assert!(said.contains("projects[1].name"), "{said}");
    assert!(said.contains("arquivad"), "{said}");
    assert_eq!(traces(&store), before);

    let (_dir, mut store) = library();
    let mut category = store
        .save_category(&Category::new("Fornecedores", 2))
        .unwrap();
    category.archived = true;
    store.save_category(&category).unwrap();
    let before = traces(&store);
    let said = refusal(&mut store, &full_plan());
    assert!(said.contains("categories[1].name"), "{said}");
    assert!(said.contains("arquivad"), "{said}");
    assert_eq!(traces(&store), before);
}

// ------------------------------------------------------- without_document --

/// `without_document: true` posts the tasks without a record, in the
/// project; the answer has no document.
#[test]
fn without_document_creates_tasks_without_a_record_in_the_project() {
    let (_dir, mut store) = library();
    let result = run(&mut store, &project_only_plan(), false);
    assert!(result["document"].is_null(), "{result}");
    assert_eq!(store.list_documents("").unwrap().len(), 0);
    let project = project_named(&store, PROJECT).unwrap();
    assert_eq!(uid_of(&result, "project_results", 0), project.uid);
    let tasks = plan_tasks(&store);
    assert_eq!(tasks.len(), 2, "{result}");
    assert!(tasks
        .iter()
        .all(|t| t.document_id.is_none() && t.project_uid == project.uid));
    assert!(result["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .all(|t| t["state"] == "present" && t["created_now"] == true));
    // Repeated: nothing new, the same answer.
    let again = run(&mut store, &project_only_plan(), false);
    assert_eq!(again["created"], false, "{again}");
    assert_eq!(again["project_results"], {
        let mut first = result["project_results"].clone();
        first[0]["created_now"] = json!(false);
        first
    });
    assert_eq!(plan_tasks(&store).len(), 2);
    assert_eq!(store.list_projects().unwrap().len(), 1);
}

/// `without_document` together with a record, a document number or the
/// triage of a record is ambiguous and refused, before anything is read.
#[test]
fn without_document_with_a_record_is_ambiguous_and_refused() {
    let (_dir, mut store) = library();
    let before = traces(&store);
    let mut with_record = project_only_plan();
    with_record["document"] = full_plan()["document"].clone();
    let mut with_number = project_only_plan();
    with_number["document_number"] = json!("MANUAL-2026/0001");
    let mut with_triage = project_only_plan();
    with_triage["complete_triage"] = json!(true);
    for plan in [with_record, with_number, with_triage] {
        let said = refusal(&mut store, &plan);
        assert!(said.contains("without_document"), "{said}");
    }
    let mut neither = project_only_plan();
    neither.as_object_mut().unwrap().remove("without_document");
    let said = refusal(&mut store, &neither);
    assert!(said.contains("without_document"), "{said}");
    let mut wrong = project_only_plan();
    wrong["without_document"] = json!("sim");
    let said = refusal(&mut store, &wrong);
    assert!(said.contains("without_document"), "{said}");
    assert_eq!(traces(&store), before);
}

// ------------------------------------------------------------ the dry run --

/// A dry run writes nothing and says, for each one, whether it would be
/// created or exists already (with its uid). The uid of a new one is drawn
/// when it is created, as the screens draw it, so the simulation has none.
#[test]
fn a_dry_run_writes_nothing_and_says_what_would_be_created_or_existing() {
    let (_dir, mut store) = library();
    let ours = store
        .save_category(&Category::new("Fornecedores", 1))
        .unwrap();
    let mut plan = full_plan();
    plan["categories"] = json!([{"name": "fornecedores"}, {"name": "Contratos"}]);
    let before = traces(&store);
    let dry = run(&mut store, &plan, true);
    assert_eq!(traces(&store), before);
    assert_eq!(dry["dry_run"], true);
    assert_eq!(dry["created"], false);
    let project = entry(&dry, "project_results", 0);
    assert_eq!(project["outcome"], "created", "{dry}");
    assert_eq!(project["state"], "to_create", "{dry}");
    assert_eq!(project["created_now"], false, "{dry}");
    assert!(project["uid"].is_null(), "{dry}");
    let existing = entry(&dry, "category_results", 0);
    assert_eq!(existing["outcome"], "existing", "{dry}");
    assert_eq!(existing["state"], "present", "{dry}");
    assert_eq!(existing["uid"], ours.uid.as_str());
    let new = entry(&dry, "category_results", 1);
    assert_eq!(new["outcome"], "created", "{dry}");
    assert_eq!(new["state"], "to_create", "{dry}");

    assert!(new["uid"].is_null(), "{dry}");

    // The real run does what the simulation said.
    let real = run(&mut store, &plan, false);
    for list in ["project_results", "category_results"] {
        for (said, done) in dry[list]
            .as_array()
            .unwrap()
            .iter()
            .zip(real[list].as_array().unwrap())
        {
            assert_eq!(said["outcome"], done["outcome"], "{list}");
            assert_eq!(said["state"] == "to_create", done["created_now"] == true);
        }
    }
    assert_eq!(uid_of(&real, "category_results", 0), ours.uid);
    let contratos = category_named(&store, "Contratos").unwrap();
    assert_eq!(uid_of(&real, "category_results", 1), contratos.uid);
}

// -------------------------------------------------------------- repeating --

/// The same plan again answers with the recorded result and creates
/// nothing; the same request id with another content is refused.
#[test]
fn repeating_the_plan_gives_the_recorded_result_and_creates_nothing() {
    let (_dir, mut store) = library();
    let existing = store
        .save_category(&Category::new("Fornecedores", 1))
        .unwrap();
    let mut plan = full_plan();
    plan["categories"] = json!([{"name": "Fornecedores"}, {"name": "Contratos"}]);
    let first = run(&mut store, &plan, false);
    let counts = traces(&store);
    // The person renames the project the plan created: it is still the
    // plan's, and the plan does not look for it by name again.
    let mut renamed = project_named(&store, PROJECT).unwrap();
    renamed.name = "Fornecedor X (renomeado)".into();
    store.save_project(&renamed).unwrap();

    let again = run(&mut store, &plan, false);
    assert_eq!(again["created"], false, "{again}");
    assert_eq!(traces(&store).0, counts.0);
    assert_eq!(traces(&store).1, counts.1);
    assert_eq!(traces(&store).3, counts.3);
    let project = entry(&again, "project_results", 0);
    assert_eq!(project["outcome"], "created", "{again}");
    assert_eq!(project["created_now"], false, "{again}");
    assert_eq!(project["uid"], first["project_results"][0]["uid"]);
    assert_eq!(project["state"], "present");
    let category = entry(&again, "category_results", 0);
    assert_eq!(category["outcome"], "existing", "{again}");
    assert_eq!(category["uid"], existing.uid.as_str());
    assert_eq!(
        entry(&again, "category_results", 1)["outcome"],
        "created",
        "{again}"
    );

    let mut other = plan.clone();
    other["projects"][0]["objective"] = json!("Outro objetivo.");
    let said = refusal(&mut store, &other);
    assert!(said.contains("request_id"), "{said}");
    assert!(said.contains("plano diferente"), "{said}");
    assert_eq!(traces(&store).0, counts.0);
}

/// A plan of before this version (no projects, no categories) keeps the
/// receipt it had: its digest does not change, so repeating it is still the
/// same plan.
#[test]
fn a_plan_without_the_new_sections_keeps_its_digest() {
    let plain = json!({
        "request_id": REQUEST,
        "document": {"title": "Registro simples", "text": "Texto.", "type": "outro"},
        "tasks": [{"title": "Examinar", "action": "examinar"}]
    });
    let digest = crate::plan_import::check_plan(&plan_of(&plain))
        .unwrap()
        .digest;
    let mut explicit = plain.clone();
    explicit["without_document"] = json!(false);
    explicit["projects"] = json!([]);
    explicit["categories"] = json!([]);
    assert_eq!(
        crate::plan_import::check_plan(&plan_of(&explicit))
            .unwrap()
            .digest,
        digest
    );
    // The digest of 0.53 before this change, for this exact plan.
    let mut hasher = <sha2::Sha256 as sha2::Digest>::new();
    sha2::Digest::update(&mut hasher, b"ponte-plan-digest-v2\n");
    sha2::Digest::update(
        &mut hasher,
        br#"{"request_id":"5d1c0b7e-2f43-4c1a-9a51-0b6f2a7d9e10","document":{"title":"Registro simples","text":"Texto.","type":"outro","date":"","origin":"","note":"","categories":[]},"document_number":null,"tasks":[{"title":"Examinar","action":"examinar","notes":"","due_date":"","priority":"normal","assignee":"","checklist":[],"scheduled_start":"","scheduled_end":"","estimate_minutes":0,"categories":[],"project":""}],"complete_triage":false}"#,
    );
    assert_eq!(digest, format!("{:x}", sha2::Digest::finalize(hasher)));
}

// ------------------------------------------------------------ refusals ----

/// One bad field in one project refuses the whole plan, naming the field
/// and the position: not even the good project before it is created.
#[test]
fn a_bad_project_field_refuses_the_whole_plan_naming_field_and_position() {
    let (_dir, mut store) = library();
    let before = traces(&store);
    let with_second = |edit: &dyn Fn(&mut Value)| {
        let mut plan = full_plan();
        let mut second = json!({"name": "Segundo projeto"});
        edit(&mut second);
        plan["projects"].as_array_mut().unwrap().push(second);
        plan
    };
    let cases: Vec<(Value, &str, &str)> = vec![
        (
            with_second(&|p| p["start_date"] = json!("2026-13-01")),
            "projects[2].start_date",
            "AAAA-MM-DD",
        ),
        (
            with_second(&|p| p["target_date"] = json!("01/12/2026")),
            "projects[2].target_date",
            "AAAA-MM-DD",
        ),
        (
            with_second(&|p| {
                p["start_date"] = json!("2026-12-10");
                p["target_date"] = json!("2026-12-01");
            }),
            "projects[2].target_date",
            "start_date",
        ),
        (
            with_second(&|p| p["status"] = json!("parado")),
            "projects[2].status",
            "ativo",
        ),
        (
            with_second(&|p| p["status"] = json!("arquivado")),
            "projects[2].status",
            "arquivado",
        ),
        (
            with_second(&|p| p["name"] = json!("   ")),
            "projects[2].name",
            "obrigatório",
        ),
        (
            with_second(&|p| p["name"] = json!("reuniao com FORNECEDOR x")),
            "projects[2].name",
            "mais de uma vez",
        ),
        (
            with_second(&|p| p["nome"] = json!("x")),
            "projects[2]",
            "campo desconhecido \"nome\"",
        ),
        (
            with_second(&|p| p["objective"] = json!(12)),
            "projects[2].objective",
            "texto",
        ),
        (
            with_second(&|p| {
                p.as_object_mut().unwrap().remove("name");
            }),
            "projects[2].name",
            "obrigatório",
        ),
    ];
    for (plan, field, detail) in cases {
        let said = refusal(&mut store, &plan);
        assert!(said.contains(field), "{field}: {said}");
        assert!(said.contains(detail), "{field}/{detail}: {said}");
        assert!(said.contains("a contagem começa em 1"), "{said}");
        assert_eq!(traces(&store), before, "{field}");
    }
    let mut long = full_plan();
    long["categories"] = json!([{"name": "Fornecedores"}, {"name": "x".repeat(41)}]);
    let said = refusal(&mut store, &long);
    assert!(said.contains("categories[2].name"), "{said}");
    // A task that names a project neither in the library nor in the plan.
    let mut unknown = full_plan();
    unknown["tasks"][1]["project"] = json!("Projeto que não existe");
    let said = refusal(&mut store, &unknown);
    assert!(said.contains("tasks[2].project"), "{said}");
    assert_eq!(traces(&store), before);
}

// --------------------------------------------------------- shared folder --

/// In shared-folder mode the new project and category are ordinary queued
/// changes (as the screens make them) and reach the other library through
/// the folder, with the tasks in the project.
#[test]
fn in_a_shared_folder_the_project_category_and_tasks_reach_the_other_library() {
    let (_dir, _path, mut a, mut b) = two();
    let result = run(&mut a, &full_plan(), false);
    assert_eq!(result["ids_provisional"], true);
    let project = uid_of(&result, "project_results", 0);
    let category = uid_of(&result, "category_results", 0);
    let queued = a.list_offline_outbox().unwrap();
    assert!(queued.iter().any(|e| matches!(
        &e.mutation,
        IntranetMutation::SaveProject { project: p, .. } if p.uid == project
    )));
    assert!(queued.iter().any(|e| matches!(
        &e.mutation,
        IntranetMutation::SaveCategory { category: c, .. } if c.uid == category
    )));
    fsync(&mut a);
    fsync(&mut b);
    let there = b
        .list_projects()
        .unwrap()
        .into_iter()
        .find(|p| p.uid == project)
        .expect("the project reached the other library");
    assert_eq!(there.name, PROJECT);
    assert!(b
        .list_categories()
        .unwrap()
        .iter()
        .any(|c| c.uid == category));
    let tasks = plan_tasks(&b);
    assert_eq!(tasks.len(), 2);
    assert!(tasks.iter().all(|t| t.project_uid == project), "{tasks:?}");
    assert!(tasks.iter().any(|t| t.categories == vec![category.clone()]));
    // The other computer, holding no receipt, sees the plan applied
    // elsewhere and writes nothing.
    let elsewhere = run(&mut b, &full_plan(), false);
    assert_eq!(elsewhere["applied_elsewhere"], true, "{elsewhere}");
    assert_eq!(elsewhere["created"], false);
    // There the project is one that exists: found by its name.
    assert_eq!(elsewhere["project_results"][0]["uid"], project.as_str());
    assert_eq!(elsewhere["project_results"][0]["outcome"], "existing");
}

/// The same with an existing project in shared-folder mode: it is used, not
/// queued again.
#[test]
fn in_a_shared_folder_an_existing_project_is_not_saved_again() {
    let (_dir, mut store) = library();
    shared_folder(&mut store);
    let mine = store.save_project(&Project::new(PROJECT)).unwrap();
    let queued = store.list_offline_outbox().unwrap().len();
    let result = run(&mut store, &project_only_plan(), false);
    assert_eq!(result["project_results"][0]["outcome"], "existing");
    assert_eq!(result["project_results"][0]["uid"], mine.uid.as_str());
    let now = store.list_offline_outbox().unwrap();
    let new = &now[queued..];
    assert!(!new
        .iter()
        .any(|e| matches!(e.mutation, IntranetMutation::SaveProject { .. })));
    let tasks: Vec<_> = new
        .iter()
        .filter_map(|e| match &e.mutation {
            IntranetMutation::SaveTask { task, .. } => Some(task.project_uid.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(tasks, vec![mine.uid.clone(), mine.uid.clone()]);
}

// ------------------------------------------------- review of a45b513 ----

/// The uids of what a plan creates are drawn, never derived from the
/// request id: two runs of a plan never write the same new project.
#[test]
fn the_uid_of_a_new_project_or_category_is_drawn_not_derived() {
    let (_dir, mut one) = library();
    let (_dir2, mut other) = library();
    let first = run(&mut one, &full_plan(), false);
    let second = run(&mut other, &full_plan(), false);
    for list in ["project_results", "category_results"] {
        assert_ne!(uid_of(&first, list, 0), uid_of(&second, list, 0), "{list}");
    }
}

/// Finding 1: A and B run the same plan before they sync; then A renames,
/// archives and writes the objective of its project. After the exchange
/// the edit of A is intact on both computers (the creation of B is another
/// project, a visible duplicate, never written over the one of A).
#[test]
fn two_computers_running_the_same_plan_never_overwrite_an_edit() {
    let (_dir, _path, mut a, mut b) = two();
    let on_a = run(&mut a, &project_only_plan(), false);
    let on_b = run(&mut b, &project_only_plan(), false);
    let mine = uid_of(&on_a, "project_results", 0);
    let theirs = uid_of(&on_b, "project_results", 0);
    assert_ne!(mine, theirs);
    let mut edited = a
        .list_projects()
        .unwrap()
        .into_iter()
        .find(|p| p.uid == mine)
        .unwrap();
    edited.name = "Fornecedor X, renomeado em A".into();
    edited.status = ProjectStatus::Arquivado;
    edited.objective = "Objetivo escrito em A.".into();
    a.save_project(&edited).unwrap();
    fsync(&mut a);
    fsync(&mut b);
    fsync(&mut a);
    fsync(&mut b);
    for store in [&a, &b] {
        let projects = store.list_projects().unwrap();
        let kept = projects
            .iter()
            .find(|p| p.uid == mine)
            .expect("the project of A is on both");
        assert_eq!(kept.name, "Fornecedor X, renomeado em A");
        assert_eq!(kept.status, ProjectStatus::Arquivado);
        assert_eq!(kept.objective, "Objetivo escrito em A.");
        assert!(projects.iter().any(|p| p.uid == theirs), "{projects:?}");
    }
}

/// A trigger that refuses the second row of `table`.
fn fail_second(store: &Store, table: &str) {
    store
        .conn
        .execute_batch(&format!(
            "CREATE TRIGGER falha_simulada BEFORE INSERT ON {table} WHEN (SELECT count(*) FROM {table}) >= 1 BEGIN SELECT RAISE(ABORT,'falha simulada'); END;"
        ))
        .unwrap();
}
fn stop_failing(store: &Store) {
    store
        .conn
        .execute_batch("DROP TRIGGER falha_simulada")
        .unwrap();
}

/// Findings 3 and 7, projects: the second project fails to be created (a
/// failure of the library, not of the plan: it is not told as one), the
/// person deletes the first; the simulation and the run agree that it is
/// gone and is not created again, and the second is created.
#[test]
fn an_interrupted_section_whose_project_was_deleted_is_missing_in_the_dry_run_and_the_run() {
    let (_dir, mut store) = library();
    let mut plan = project_only_plan();
    plan["projects"] = json!([{"name": PROJECT}, {"name": "Segundo projeto"}]);
    plan["tasks"] = json!([{"title": "Solta", "action": "examinar"}]);
    fail_second(&store, "projects");
    let said = refusal(&mut store, &plan);
    assert!(said.contains("falha simulada"), "{said}");
    assert!(
        !said.contains("a contagem começa em 1"),
        "not a plan error: {said}"
    );
    stop_failing(&store);
    let first = project_named(&store, PROJECT).expect("the first was created");
    crate::f6b_tests::delete_for_good(&mut store, crate::trash::Kind::Project, &first.uid);

    let dry = run(&mut store, &plan, true);
    assert_eq!(dry["project_results"][0]["state"], "missing", "{dry}");
    assert_eq!(dry["project_results"][0]["uid"], first.uid.as_str());
    assert_eq!(dry["project_results"][1]["state"], "to_create", "{dry}");
    let real = run(&mut store, &plan, false);
    assert_eq!(real["project_results"][0]["state"], "missing", "{real}");
    assert_eq!(real["project_results"][0]["created_now"], false);
    assert_eq!(real["project_results"][1]["state"], "present", "{real}");
    assert_eq!(real["project_results"][1]["created_now"], true);
    assert!(
        project_named(&store, PROJECT).is_none(),
        "not created again"
    );
    assert!(project_named(&store, "Segundo projeto").is_some());
}

/// Findings 3 and 2, categories: the same interruption and deletion; the
/// pending record names the deleted category, so the simulation and the
/// run refuse alike, naming the field, and nothing is written.
#[test]
fn an_interrupted_section_whose_category_was_deleted_is_refused_alike_by_the_dry_run_and_the_run() {
    let (_dir, mut store) = library();
    let mut plan = full_plan();
    plan["categories"] = json!([{"name": "Fornecedores"}, {"name": "Contratos"}]);
    fail_second(&store, "categories");
    let said = refusal(&mut store, &plan);
    assert!(said.contains("falha simulada"), "{said}");
    stop_failing(&store);
    let first = category_named(&store, "Fornecedores").expect("the first was created");
    crate::f6b_tests::delete_for_good(&mut store, crate::trash::Kind::Category, &first.uid);
    let before = traces(&store);

    let dry = store
        .import_plan(&plan_of(&plan), true)
        .map(|_| String::new())
        .unwrap_or_else(|e| format!("{e:#}"));
    let real = refusal(&mut store, &plan);
    assert_eq!(dry, real);
    assert!(real.contains("document.categories[1]"), "{real}");
    assert!(real.contains("não existe mais"), "{real}");
    assert_eq!(traces(&store), before);
    assert!(category_named(&store, "Fornecedores").is_none());
}

/// Finding 2: a task left to create names the project of the plan, deleted
/// since: the rerun refuses, naming the task, instead of creating it loose.
#[test]
fn a_pending_task_in_a_deleted_project_of_the_plan_is_refused() {
    let (_dir, mut store) = library();
    shared_folder(&mut store);
    fail_second(&store, "tasks");
    let said = refusal(&mut store, &project_only_plan());
    assert!(said.contains("falha simulada"), "{said}");
    stop_failing(&store);
    let project = project_named(&store, PROJECT).unwrap();
    crate::f6b_tests::delete_for_good(&mut store, crate::trash::Kind::Project, &project.uid);
    let before = traces(&store);
    let said = refusal(&mut store, &project_only_plan());
    assert!(said.contains("tasks[2].project"), "{said}");
    assert!(said.contains("não existe mais"), "{said}");
    assert_eq!(traces(&store), before);
    assert_eq!(plan_tasks(&store).len(), 1);
}

/// Finding 5: the same with the project archived since: refused, not put
/// in an archived project without a word.
#[test]
fn a_pending_task_in_an_archived_project_of_the_plan_is_refused() {
    let (_dir, mut store) = library();
    shared_folder(&mut store);
    fail_second(&store, "tasks");
    let said = refusal(&mut store, &project_only_plan());
    assert!(said.contains("falha simulada"), "{said}");
    stop_failing(&store);
    let mut project = project_named(&store, PROJECT).unwrap();
    project.status = ProjectStatus::Arquivado;
    project.name = "Arquivado depois".into();
    store.save_project(&project).unwrap();
    let before = traces(&store);
    let said = refusal(&mut store, &project_only_plan());
    assert!(said.contains("tasks[2].project"), "{said}");
    assert!(said.contains("arquivado"), "{said}");
    assert_eq!(traces(&store), before);
    // Brought back, the same command finishes the plan in it.
    project.status = ProjectStatus::Ativo;
    store.save_project(&project).unwrap();
    run(&mut store, &project_only_plan(), false);
    let tasks = plan_tasks(&store);
    assert_eq!(tasks.len(), 2);
    assert!(tasks.iter().all(|t| t.project_uid == project.uid));
}

/// Finding 6: only the documented spellings of `status`.
#[test]
fn status_takes_only_the_documented_words() {
    let (_dir, mut store) = library();
    for word in ["ativo", "pausado", "concluido"] {
        let mut plan = project_only_plan();
        plan["projects"][0]["status"] = json!(word);
        assert!(
            crate::plan_import::check_plan(&plan_of(&plan)).is_ok(),
            "{word}"
        );
    }
    for word in ["Concluído", "ATIVO", "concluído"] {
        let mut plan = project_only_plan();
        plan["projects"][0]["status"] = json!(word);
        let said = refusal(&mut store, &plan);
        assert!(said.contains("projects[1].status"), "{word}: {said}");
    }
}

/// The example of a plan with the new sections is a valid plan.
#[test]
fn the_example_with_projects_is_a_valid_plan() {
    let plan = parse_plan(include_bytes!(
        "../tests/fixtures/import-plan-projeto-exemplo.json"
    ))
    .unwrap();
    let checked = crate::plan_import::check_plan(&plan).unwrap();
    assert!(plan.without_document);
    assert!(!checked.projects.is_empty() && !checked.categories.is_empty());
    let (_dir, mut store) = library();
    let result = store.import_plan(&plan, false).unwrap();
    assert!(result.created);
}

// ------------------------------------------------------------ Lixeira --

/// F6b (§6.1): o plano não usa um projeto nem uma categoria que estão na
/// Lixeira, nem pelo nome nem pelo uid, e não cria outro com o mesmo nome;
/// a recusa diz onde estão.
#[test]
fn f6_a_plan_refuses_names_in_the_lixeira() {
    let (_dir, mut store) = library();
    let project = store.save_project(&Project::new(PROJECT)).unwrap().uid;
    let category = store
        .save_category(&Category {
            name: "Fornecedores".into(),
            ..Category::default()
        })
        .unwrap()
        .uid;
    store.delete_project(&project).unwrap();
    store.delete_category(&category).unwrap();
    let before = traces(&store);
    let task_project = json!({
        "request_id": REQUEST,
        "without_document": true,
        "tasks": [{"title": "Ligar", "action": "acompanhar", "project": PROJECT}]
    });
    let task_project_uid = json!({
        "request_id": REQUEST,
        "without_document": true,
        "tasks": [{"title": "Ligar", "action": "acompanhar", "project": project}]
    });
    let task_category = json!({
        "request_id": REQUEST,
        "without_document": true,
        "tasks": [{"title": "Ligar", "action": "acompanhar", "categories": ["fornecedores"]}]
    });
    let section = project_only_plan();
    let category_section = json!({
        "request_id": REQUEST,
        "without_document": true,
        "categories": [{"name": "Fornecedores"}],
        "tasks": [{"title": "Ligar", "action": "acompanhar", "categories": ["Fornecedores"]}]
    });
    for plan in [
        task_project,
        task_project_uid,
        task_category,
        section,
        category_section,
    ] {
        let error = refusal(&mut store, &plan);
        assert!(error.contains("está na Lixeira"), "{plan}: {error}");
        assert_eq!(traces(&store), before, "{plan}: nada gravado");
    }
}
