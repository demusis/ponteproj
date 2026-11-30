//! Review of F3.4 (atendimentos, lots, examples, and the audit of the kinds
//! addressed by uid): one test per gap found when the draft was checked
//! against `desenho-f3-v2.md` §3.4, `desenho-f3-v3-adendo.md` §12 and the
//! obligations of `plano-frente-f.md` §9. Each test says why it fails on
//! the draft, or that it is a guard.
#![allow(clippy::all)]

use crate::attachments::Owner;
use crate::f31a2_tests::sync;
use crate::f33_review_tests::{with, HostKinds, V52, V53};
use crate::f34_tests::batch;
use crate::f3a2_tests::{two, Team};
use crate::saiop::SaiopAttendance;
use crate::storage::Store;
use crate::work_templates::{Example, Scope, WorkTemplate};
use std::collections::{BTreeMap, BTreeSet};

/// The kinds a build of F3.3 maps (files and attachments too).
const V54: &[&str] = &[
    "document",
    "capture",
    "note",
    "draft",
    "analysis",
    "link",
    "task",
    "file",
    "attachment",
];

// ----------------------------------------------------------- the helpers --

fn manual(store: &mut Store, subject: &str) -> i64 {
    let mut row = SaiopAttendance::new_manual();
    row.subject = subject.into();
    store.save_saiop_attendance(&row, None).unwrap()
}

fn example(store: &mut Store, template: &str, title: &str, file: &str) -> i64 {
    let example = store
        .save_example(
            &Example {
                template_uid: template.into(),
                title: title.into(),
                demand: "Solicitação de teste".into(),
                reply: "Resposta de teste".into(),
                ..Default::default()
            },
            None,
        )
        .unwrap();
    store
        .add_attachment(Owner::Example(example.id), file, "", file.as_bytes())
        .unwrap();
    example.id
}

fn attendance(store: &Store, subject: &str) -> SaiopAttendance {
    let found: Vec<_> = store
        .list_saiop_attendances()
        .unwrap()
        .into_iter()
        .filter(|a| a.subject == subject)
        .collect();
    assert_eq!(found.len(), 1, "um atendimento “{subject}”");
    found.into_iter().next().unwrap()
}

fn observe(store: &mut Store, subject: &str, note: &str) {
    let mut row = attendance(store, subject);
    row.observation = note.into();
    store.save_saiop_attendance(&row, None).unwrap();
}

fn example_of(store: &Store, template: &str, title: &str) -> Example {
    store
        .examples_of(template)
        .unwrap()
        .into_iter()
        .find(|e| e.title == title)
        .unwrap_or_else(|| panic!("exemplo {title}"))
}

/// What a library shows of these kinds, by name: no number.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Out {
    /// Subject → (observation, the lot it came from).
    attendances: BTreeMap<String, (String, String)>,
    batches: BTreeSet<String>,
    /// Example title → the names of its files.
    examples: BTreeMap<String, Vec<String>>,
    cards: usize,
}

fn outcome(store: &Store, template: &str) -> Out {
    let lots: BTreeMap<i64, String> = store
        .list_saiop_batches()
        .unwrap()
        .into_iter()
        .map(|b| (b.id, b.file_name))
        .collect();
    let attendances = store
        .list_saiop_attendances()
        .unwrap()
        .into_iter()
        // The one an import of the sample record made is not in the scenario.
        .filter(|a| a.document_id.is_none())
        .map(|a| {
            let lot = a.batch_id.map(|b| lots[&b].clone()).unwrap_or_default();
            (a.subject, (a.observation, lot))
        })
        .collect();
    let examples = store
        .examples_of(template)
        .unwrap()
        .into_iter()
        .map(|e| {
            let mut names: Vec<String> = store
                .list_attachments(Owner::Example(e.id))
                .unwrap()
                .into_iter()
                .map(|m| m.name)
                .collect();
            names.sort();
            (e.title, names)
        })
        .collect();
    Out {
        attendances,
        batches: lots.into_values().collect(),
        examples,
        cards: store.list_sync_conflicts().unwrap().len(),
    }
}

fn shared_template(store: &mut Store) -> String {
    let mut template = WorkTemplate::new("Resposta de teste", "resposta", "Texto de teste");
    template.scope = Scope::Shared;
    store.save_template(&template, None).unwrap().uid
}

// ----------------------------------------------------------- the matrix --

/// One cell of the folder matrix: two devices of builds that map the kinds
/// of `a` and of `b`. Each makes an atendimento, a lot with one row and an
/// example with a file, at the same numbers, offline; after the exchange
/// A describes B's atendimento and undoes B's lot, and B describes A's
/// atendimento and attaches a file to A's example.
fn folder_cell(a_kinds: Option<&[&'static str]>, b_kinds: Option<&[&'static str]>) -> (Out, Out) {
    let (_dir, _path, mut a, mut b) = two();
    let template = with(a_kinds, || shared_template(&mut a));
    with(a_kinds, || sync(&mut a));
    with(b_kinds, || sync(&mut b));
    with(a_kinds, || {
        manual(&mut a, "Atendimento de A");
        batch(&mut a, "A.xlsx", 'a', "Linha de A");
        example(&mut a, &template, "Exemplo de A", "ex-A.txt");
    });
    with(b_kinds, || {
        manual(&mut b, "Atendimento de B");
        batch(&mut b, "B.xlsx", 'b', "Linha de B");
        example(&mut b, &template, "Exemplo de B", "ex-B.txt");
    });
    let rounds = |a: &mut Store, b: &mut Store| {
        for _ in 0..3 {
            with(a_kinds, || sync(a));
            with(b_kinds, || sync(b));
        }
    };
    rounds(&mut a, &mut b);
    with(a_kinds, || {
        observe(&mut a, "Atendimento de B", "A viu B");
        let lot = a
            .list_saiop_batches()
            .unwrap()
            .into_iter()
            .find(|l| l.file_name == "B.xlsx")
            .unwrap();
        a.undo_saiop_batch(lot.id).unwrap();
    });
    with(b_kinds, || {
        observe(&mut b, "Atendimento de A", "B viu A");
        let id = example_of(&b, &template, "Exemplo de A").id;
        b.add_attachment(Owner::Example(id), "extra-de-B.txt", "", b"extra")
            .unwrap();
    });
    rounds(&mut a, &mut b);
    (
        with(a_kinds, || outcome(&a, &template)),
        with(b_kinds, || outcome(&b, &template)),
    )
}

fn expected() -> Out {
    let text = |s: &str| s.to_owned();
    Out {
        attendances: BTreeMap::from([
            (text("Atendimento de A"), (text("B viu A"), String::new())),
            (text("Atendimento de B"), (text("A viu B"), String::new())),
            (text("Linha de A"), (String::new(), text("A.xlsx"))),
        ]),
        batches: BTreeSet::from([text("A.xlsx")]),
        examples: BTreeMap::from([
            (
                text("Exemplo de A"),
                vec![text("ex-A.txt"), text("extra-de-B.txt")],
            ),
            (text("Exemplo de B"), vec![text("ex-B.txt")]),
        ]),
        cards: 0,
    }
}

/// Every build that came out with a different set of mapped kinds (0.52.0,
/// 0.53.0, the F3.3 build) against this one, in both roles: identical
/// outcomes on both devices, no card (F3.2 review F2: the gate of every
/// step).
#[test]
fn f34_prefix_matrix_folder() {
    let reference = folder_cell(None, None);
    assert_eq!(reference.0, expected(), "A");
    assert_eq!(reference.1, expected(), "B");
    // A shared folder exchange costs seconds: four cells, each older build
    // in a role, both roles (the team matrix has every cell).
    let cells: [(Option<&[&'static str]>, Option<&[&'static str]>); 4] = [
        (Some(V52), None),
        (None, Some(V53)),
        (Some(V54), None),
        (None, Some(V54)),
    ];
    for (a, b) in cells {
        let cell = folder_cell(a, b);
        let name = |k: Option<&[&str]>| k.map_or("esta".to_owned(), |k| k.len().to_string());
        assert_eq!(cell.0, expected(), "A in cell ({}, {})", name(a), name(b));
        assert_eq!(cell.1, expected(), "B in cell ({}, {})", name(a), name(b));
    }
}

/// One cell of the team matrix: the main computer and a client of builds
/// that map `host` and `client`. Both make an atendimento, a lot and an
/// example at the same numbers (the client offline); then the client
/// describes the main computer's atendimento and undoes its lot, and the
/// main computer describes the client's atendimento and attaches a file to
/// the client's example.
fn team_cell(client: Option<&[&'static str]>, host: Option<&[&'static str]>) -> (Out, Out) {
    let mut t = Team::new();
    let _kinds = HostKinds(t.db.clone());
    crate::mapper::hooks::host_addressed(&t.db, host);
    let sync = |t: &mut Team| with(client, || t.client.sync_from_host(false).unwrap());
    sync(&mut t);
    let template = with(host, || shared_template(&mut t.host));
    sync(&mut t);
    t.offline();
    with(host, || {
        manual(&mut t.host, "Atendimento do principal");
        batch(&mut t.host, "P.xlsx", 'p', "Linha do principal");
        example(&mut t.host, &template, "Exemplo do principal", "ex-P.txt");
    });
    with(client, || {
        manual(&mut t.client, "Atendimento do cliente");
        batch(&mut t.client, "C.xlsx", 'c', "Linha do cliente");
        example(&mut t.client, &template, "Exemplo do cliente", "ex-C.txt");
    });
    t.online();
    sync(&mut t);
    sync(&mut t);
    with(client, || {
        observe(&mut t.client, "Atendimento do principal", "do cliente");
        let lot = t
            .client
            .list_saiop_batches()
            .unwrap()
            .into_iter()
            .find(|l| l.file_name == "P.xlsx")
            .unwrap();
        t.client.undo_saiop_batch(lot.id).unwrap();
    });
    with(host, || {
        observe(&mut t.host, "Atendimento do cliente", "do principal");
        let id = example_of(&t.host, &template, "Exemplo do cliente").id;
        t.host
            .add_attachment(Owner::Example(id), "extra-do-principal.txt", "", b"extra")
            .unwrap();
    });
    sync(&mut t);
    sync(&mut t);
    let out = (
        with(host, || outcome(&t.host, &template)),
        with(client, || outcome(&t.client, &template)),
    );
    out
}

fn team_expected() -> Out {
    let text = |s: &str| s.to_owned();
    Out {
        attendances: BTreeMap::from([
            (
                text("Atendimento do cliente"),
                (text("do principal"), String::new()),
            ),
            (
                text("Atendimento do principal"),
                (text("do cliente"), String::new()),
            ),
            (text("Linha do cliente"), (String::new(), text("C.xlsx"))),
        ]),
        batches: BTreeSet::from([text("C.xlsx")]),
        examples: BTreeMap::from([
            (
                text("Exemplo do cliente"),
                vec![text("ex-C.txt"), text("extra-do-principal.txt")],
            ),
            (text("Exemplo do principal"), vec![text("ex-P.txt")]),
        ]),
        cards: 0,
    }
}

/// See [`f34_prefix_matrix_folder`], for a team.
#[test]
fn f34_prefix_matrix_team() {
    let reference = team_cell(None, None);
    assert_eq!(reference.0, team_expected(), "host");
    assert_eq!(reference.1, team_expected(), "client");
    let old: [Option<&[&'static str]>; 3] = [Some(V52), Some(V53), Some(V54)];
    for older in old {
        for (client, host) in [(older, None), (None, older)] {
            let cell = team_cell(client, host);
            let name = |k: Option<&[&str]>| k.map_or("esta".to_owned(), |k| k.len().to_string());
            assert_eq!(
                cell.0,
                team_expected(),
                "host in cell ({}, {})",
                name(client),
                name(host)
            );
            assert_eq!(
                cell.1,
                team_expected(),
                "client in cell ({}, {})",
                name(client),
                name(host)
            );
        }
    }
}

// ------------------------------------------------------------- coverage --

/// An atendimento outside a lot is found in the result by its identity,
/// never by its number and creation time (`plano-frente-f.md` §9,
/// `revisao-f3-0b-ii.md` #3): in a mapped library its number is its own.
/// Another atendimento of the result with the same number and the same
/// creation time is another atendimento, and this one is not found by it (a
/// false match would lose it without a copy of the library kept aside); the
/// same one at another number of the result is found (no false alarm).
///
/// Red on the draft: the key `atendimento#número|momento` of the library is
/// matched against the numbers of the result as it was before.
#[test]
fn f34_coverage_finds_an_attendance_here_by_identity_not_by_number_and_time() {
    let (_dir, _path, mut a, _b) = two();
    let id = manual(&mut a, "Meu atendimento");
    let lost = |result: &crate::intranet::CabinetSnapshot| {
        let index = crate::coverage::ResultIndex::of(result);
        crate::coverage::dropped(
            &crate::coverage::LibraryHolder::new(&a.conn).unwrap(),
            &crate::coverage::Check {
                result: &index,
                explained: &[],
                same_numbering: true,
                replayed: None,
            },
        )
        .unwrap()
    };
    let epoch = crate::idents::origin(&a.conn)
        .unwrap()
        .2
        .unwrap_or_default();
    // The result has, at this number and with this creation time, an
    // atendimento of another identity.
    let mut result = a.export_with_idents(&epoch).unwrap();
    for row in result
        .idents
        .iter_mut()
        .filter(|r| r.0 == "saiop" && r.1 == id)
    {
        row.2 = crate::f3b2_tests::fresh_ident();
    }
    assert_eq!(
        lost(&result),
        vec!["atendimento Meu atendimento".to_owned()]
    );
    // The result has this atendimento, by its identity, at another number.
    let mut result = a.export_with_idents(&epoch).unwrap();
    let other = result
        .saiop_attendances
        .iter()
        .map(|r| r.attendance.id)
        .max()
        .unwrap()
        + 10;
    for row in result
        .saiop_attendances
        .iter_mut()
        .filter(|r| r.attendance.id == id)
    {
        row.attendance.id = other;
    }
    for row in result
        .idents
        .iter_mut()
        .filter(|r| r.0 == "saiop" && r.1 == id)
    {
        row.1 = other;
    }
    assert!(lost(&result).is_empty(), "{:?}", lost(&result));
}

// ---------------------------------------------------------- uid kinds --

/// The kinds addressed by uid (projects, categories, resources and their
/// uses, templates, blocks, examples) never name an item by a row number
/// after an exchange that renumbers (audit of `desenho-f3-v2.md` §3.4): two
/// devices make one of each at the same time, exchange, and each edits the
/// other's by its uid; a use of a resource that names an atendimento, a
/// document and a task keeps naming them. Guard: it holds on the draft too.
#[test]
fn f34_uid_kinds_follow_their_uid_through_a_renumbering_exchange() {
    use crate::categories::Category;
    use crate::projects::Project;
    use crate::resources::{Resource, ResourceUse};
    let (_dir, _path, mut a, mut b) = two();
    let make = |store: &mut Store, who: &str| {
        let category = store
            .save_category(&Category {
                name: format!("Categoria {who}"),
                ..Category::default()
            })
            .unwrap();
        let project = store
            .save_project(&Project {
                name: format!("Projeto {who}"),
                ..Project::default()
            })
            .unwrap();
        let resource = store
            .save_resource(
                &Resource {
                    name: format!("Recurso {who}"),
                    kind: "equipamento".into(),
                    quantity: 1,
                    ..Resource::default()
                },
                None,
            )
            .unwrap();
        let attendance = manual(store, &format!("Atendimento {who}"));
        store
            .save_resource_use(
                &ResourceUse {
                    resource_uid: resource,
                    quantity: 1,
                    who: format!("Pessoa {who}"),
                    start: "2099-01-05T09:00".into(),
                    end: "2099-01-05T10:00".into(),
                    saiop_id: Some(attendance),
                    ..ResourceUse::default()
                },
                None,
            )
            .unwrap();
        (category.uid, project.uid)
    };
    let (cat_a, proj_a) = make(&mut a, "A");
    let (cat_b, proj_b) = make(&mut b, "B");
    for _ in 0..3 {
        sync(&mut a);
        sync(&mut b);
    }
    let edit = |store: &mut Store, category: &str, project: &str, who: &str| {
        let mut c = store
            .list_categories()
            .unwrap()
            .into_iter()
            .find(|c| c.uid == category)
            .unwrap();
        c.name = format!("{} (visto por {who})", c.name);
        store.save_category(&c).unwrap();
        let mut p = store.get_project(project).unwrap().unwrap();
        p.name = format!("{} (visto por {who})", p.name);
        store.save_project(&p).unwrap();
        let mut u = store
            .list_resource_uses()
            .unwrap()
            .into_iter()
            .find(|u| u.who == format!("Pessoa {}", if who == "A" { "B" } else { "A" }))
            .unwrap();
        u.notes = format!("visto por {who}");
        store.save_resource_use(&u, None).unwrap();
    };
    edit(&mut a, &cat_b, &proj_b, "A");
    edit(&mut b, &cat_a, &proj_a, "B");
    for _ in 0..3 {
        sync(&mut a);
        sync(&mut b);
    }
    for store in [&a, &b] {
        let names: BTreeSet<String> = store
            .list_categories()
            .unwrap()
            .into_iter()
            .map(|c| c.name)
            .collect();
        assert_eq!(
            names,
            BTreeSet::from([
                "Categoria A (visto por B)".to_owned(),
                "Categoria B (visto por A)".to_owned()
            ])
        );
        let projects: BTreeSet<String> = store
            .list_projects()
            .unwrap()
            .into_iter()
            .map(|p| p.name)
            .collect();
        assert_eq!(
            projects,
            BTreeSet::from([
                "Projeto A (visto por B)".to_owned(),
                "Projeto B (visto por A)".to_owned()
            ])
        );
        for (who, seen) in [("A", "B"), ("B", "A")] {
            let uses: Vec<_> = store
                .list_resource_uses()
                .unwrap()
                .into_iter()
                .filter(|u| u.who == format!("Pessoa {who}"))
                .collect();
            assert_eq!(uses.len(), 1);
            assert_eq!(uses[0].notes, format!("visto por {seen}"));
            let linked = store
                .list_saiop_attendances()
                .unwrap()
                .into_iter()
                .find(|a| Some(a.id) == uses[0].saiop_id)
                .unwrap_or_else(|| panic!("the use of {who} lost its atendimento"));
            assert_eq!(linked.subject, format!("Atendimento {who}"));
        }
        assert!(store.list_sync_conflicts().unwrap().is_empty());
    }
}

/// What the wire says of a kind addressed by uid: its changes name no row
/// (the walk finds no site, so no proof and nothing to resolve by number)
/// and its answers carry no number. A use of a resource names only the
/// items it links to, which are sites of their own kinds. Guard: it holds on
/// the draft too, and it pins the contract (the example's own number in a
/// `SaveExample` is never read by the executor, so it is no site: a site
/// there would make an older receiver refuse the change as damaged).
#[test]
fn f34_uid_kinds_never_travel_by_row() {
    use crate::categories::Category;
    use crate::idmap::IdKind;
    use crate::idrefs::{reply_sites, sites};
    use crate::intranet::{IntranetMutation as M, MutationReply};
    use crate::projects::Project;
    use crate::resources::{Resource, ResourceUse};
    let uid = "a".repeat(32);
    let example = Example {
        id: 7,
        uid: uid.clone(),
        template_uid: uid.clone(),
        ..Default::default()
    };
    let changes = [
        M::SaveProject {
            project: Project::default(),
            expected_version: None,
        },
        M::DeleteProject {
            uid: uid.clone(),
            expected_version: None,
        },
        M::SaveCategory {
            category: Category::default(),
            expected_version: None,
        },
        M::DeleteCategory {
            uid: uid.clone(),
            expected_version: None,
        },
        M::SaveResource {
            resource: Resource::default(),
            expected_version: None,
        },
        M::DeleteResource {
            uid: uid.clone(),
            expected_version: None,
        },
        M::DeleteResourceUse {
            uid: uid.clone(),
            expected_version: None,
        },
        M::SaveResourceUse {
            item: ResourceUse::default(),
            expected_version: None,
        },
        M::SaveExample {
            example: example.clone(),
            expected_version: None,
        },
        M::DeleteExample { uid: uid.clone() },
        M::DeleteTemplate { uid: uid.clone() },
        M::DeleteBlock { uid },
    ];
    for change in &changes {
        assert!(sites(change).is_empty(), "{change:?} names a row");
        assert!(reply_sites(change, &MutationReply::Unit).is_empty());
    }
    // The answer to a saved example is its number there: a site of its own
    // kind, translated through its proof (never given as it came).
    assert_eq!(
        reply_sites(&changes[8], &MutationReply::Id(9)),
        vec![(IdKind::Example, 9)]
    );
    // A use names its links, and only them.
    let linked = M::SaveResourceUse {
        item: ResourceUse {
            document_id: Some(1),
            saiop_id: Some(2),
            task_id: Some(3),
            ..ResourceUse::default()
        },
        expected_version: None,
    };
    assert_eq!(
        sites(&linked),
        vec![(IdKind::Document, 1), (IdKind::Saiop, 2), (IdKind::Task, 3)]
    );
}
