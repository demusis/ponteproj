//! `--export-state` and `--sync` through the real executable, on a library of
//! its own (`PONTEPROJ_DATA_DIR`): the dispatch, the options, the `--saida`
//! file and the exit codes.
#![cfg(windows)]

use ponteproj::{manual::ManualFields, storage::Store};
use serde_json::Value;
use std::path::Path;
use std::process::{Command, Output};

fn ponte(data: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_ponteproj"))
        .args(args)
        .env("PONTEPROJ_DATA_DIR", data)
        .output()
        .expect("the executable runs")
}

fn library(dir: &Path) -> std::path::PathBuf {
    let data = dir.join("dados");
    let mut store = Store::open(&data.join("acervo.sqlite3")).unwrap();
    store
        .create_manual_document(&ManualFields {
            kind: "reuniao".into(),
            title: "Reunião com o fornecedor".into(),
            origin: String::new(),
            document_date: String::new(),
            text: "Pauta e encaminhamentos.".into(),
        })
        .unwrap();
    data
}

fn json_of(path: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

#[test]
fn export_state_answers_in_the_output_file_and_refuses_unknown_options() {
    let dir = tempfile::tempdir().unwrap();
    let data = library(dir.path());
    let out = dir.path().join("estado.json");
    let run = ponte(
        &data,
        &[
            "--export-state",
            "--busca",
            "fornecedor",
            "--com-texto",
            "--saida",
            out.to_str().unwrap(),
        ],
    );
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let answer = json_of(&out);
    assert_eq!(answer["ok"], true);
    assert_eq!(answer["content_in_clear"], true);
    assert_eq!(answer["documents"][0]["title"], "Reunião com o fornecedor");
    assert_eq!(answer["documents"][0]["text"], "Pauta e encaminhamentos.");
    assert_eq!(answer["documents"][0]["type"], "reuniao");

    let refused = dir.path().join("recusado.json");
    let run = ponte(
        &data,
        &[
            "--export-state",
            "--tudo",
            "--saida",
            refused.to_str().unwrap(),
        ],
    );
    assert_eq!(run.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&run.stderr);
    assert!(stderr.contains("Opção desconhecida: --tudo"), "{stderr}");
    assert!(!refused.exists(), "a refused command line creates nothing");
}

#[test]
fn sync_without_a_shared_folder_says_there_is_nothing_to_sync() {
    let dir = tempfile::tempdir().unwrap();
    let data = library(dir.path());
    let out = dir.path().join("sincronizacao.json");
    let run = ponte(&data, &["--sync", "--saida", out.to_str().unwrap()]);
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let answer = json_of(&out);
    assert_eq!(answer["ok"], true);
    assert_eq!(answer["synced"], false);
    assert_eq!(answer["situacao"], "sem_pasta_compartilhada");
}

#[test]
fn help_names_both_commands() {
    let dir = tempfile::tempdir().unwrap();
    let run = ponte(dir.path(), &["--help"]);
    let text = String::from_utf8_lossy(&run.stdout);
    assert!(
        text.contains("--export-state") && text.contains("--sync --saida"),
        "{text}"
    );
}
