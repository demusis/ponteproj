//! `--revise-plan` through the real executable, on a library of its own
//! (`PONTEPROJ_DATA_DIR`): a plan posted by `--import-plan`, read by
//! `--export-state`, revised with `--dry-run` and for real, repeated, and a
//! stale revision refused change by change with exit code 8.
#![cfg(windows)]

use serde_json::{json, Value};
use std::path::Path;
use std::process::{Command, Output};

const PLAN: &str = include_str!("fixtures/import-plan-exemplo.json");
const REQUEST: &str = "47f3f62f-404c-4931-ae04-bc7eb1108c07";

fn ponte(data: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_ponteproj"))
        .args(args)
        .env("PONTEPROJ_DATA_DIR", data)
        .output()
        .expect("the executable runs")
}

fn json_of(path: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

fn path_of(dir: &Path, name: &str) -> String {
    dir.join(name).display().to_string()
}

fn applied(answer: &Value, list: &str) -> Vec<String> {
    answer[list]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["path"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn revise_plan_reads_simulates_applies_repeats_and_refuses_a_stale_reading() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("dados");
    std::fs::write(dir.path().join("plano.json"), PLAN).unwrap();
    let run = ponte(
        &data,
        &[
            "--import-plan",
            &path_of(dir.path(), "plano.json"),
            "--saida",
            &path_of(dir.path(), "plano-resultado.json"),
        ],
    );
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );

    let run = ponte(
        &data,
        &[
            "--export-state",
            "--pedido",
            REQUEST,
            "--saida",
            &path_of(dir.path(), "estado.json"),
        ],
    );
    assert!(run.status.success());
    let state = json_of(&dir.path().join("estado.json"));
    let record = &state["documents"][0];
    let task = |title: &str| {
        record["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["title"] == json!(title))
            .unwrap()
            .clone()
    };
    let (first, second) = (task("Examinar a solicitação"), task("Preparar resposta"));
    let reading = |item: &Value| json!({"version": item["version"], "content_sha256": item["content_sha256"]});
    let revision = |request: &str| {
        let mut document = reading(record);
        document["reference"] = record["reference"].clone();
        document["text"] = json!("Texto revisto pela linha de comando.");
        let mut edit = reading(&first);
        edit["uid"] = first["uid"].clone();
        edit["set"] = json!({"notes": "Nota revista."});
        let mut done = reading(&second);
        done["uid"] = second["uid"].clone();
        done["status"] = json!("concluida");
        json!({"request_id": request, "changes": {"document": document, "tasks": [edit, done]}})
    };
    let file = dir.path().join("revisao.json");
    std::fs::write(
        &file,
        serde_json::to_vec(&revision("9a8b7c6d-5e4f-4a3b-8c2d-1e0f9a8b7c6d")).unwrap(),
    )
    .unwrap();
    let file = file.display().to_string();

    // The simulation: the report, nothing written.
    let run = ponte(
        &data,
        &[
            "--revise-plan",
            &file,
            "--dry-run",
            "--saida",
            &path_of(dir.path(), "simulacao.json"),
        ],
    );
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let simulated = json_of(&dir.path().join("simulacao.json"));
    assert_eq!(simulated["dry_run"], true);
    assert_eq!(
        applied(&simulated, "applied"),
        ["changes.document", "changes.tasks[1]", "changes.tasks[2]"]
    );
    assert!(simulated["applied"][1]["diff"][0]
        .as_str()
        .unwrap()
        .contains("Nota revista."));

    // For real.
    let run = ponte(
        &data,
        &[
            "--revise-plan",
            &file,
            "--saida",
            &path_of(dir.path(), "revisao-resultado.json"),
        ],
    );
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let result = json_of(&dir.path().join("revisao-resultado.json"));
    assert_eq!(result["ok"], true);
    assert_eq!(result["content_in_clear"], true);
    assert_eq!(applied(&result, "applied"), applied(&simulated, "applied"));
    // The standard output carries the same answer.
    let stdout: Value = serde_json::from_slice(run.stdout.trim_ascii()).unwrap();
    assert_eq!(stdout["applied"], result["applied"]);

    // Repeated: the recorded answer, nothing applied.
    let run = ponte(
        &data,
        &[
            "--revise-plan",
            &file,
            "--saida",
            &path_of(dir.path(), "repeticao.json"),
        ],
    );
    assert!(run.status.success());
    let again = json_of(&dir.path().join("repeticao.json"));
    assert_eq!(again["repeated"], true);
    assert_eq!(again["applied"], result["applied"]);

    // A new revision on the old reading: each change on its own; exit code 8.
    let stale = dir.path().join("revisao-velha.json");
    let mut old = revision("b2c3d4e5-f6a7-4b8c-9d0e-1f2a3b4c5d6e");
    old["changes"]["document"]["text"] = json!("Outro texto.");
    old["changes"]["tasks"][0]["set"]["notes"] = json!("Outra nota.");
    std::fs::write(&stale, serde_json::to_vec(&old).unwrap()).unwrap();
    let run = ponte(
        &data,
        &[
            "--revise-plan",
            &stale.display().to_string(),
            "--saida",
            &path_of(dir.path(), "velha.json"),
        ],
    );
    assert_eq!(
        run.status.code(),
        Some(8),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let refused = json_of(&dir.path().join("velha.json"));
    assert_eq!(
        applied(&refused, "refused"),
        ["changes.document", "changes.tasks[1]"]
    );
    assert_eq!(applied(&refused, "unchanged"), ["changes.tasks[2]"]);
    assert!(refused["refused"][0]["reason"]
        .as_str()
        .unwrap()
        .contains("alterado depois da leitura; leia de novo"));

    // An option it does not know: exit code 1, nothing done.
    let run = ponte(&data, &["--revise-plan", &file, "--tudo"]);
    assert_eq!(run.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&run.stderr).contains("Uso: --revise-plan"));
}
