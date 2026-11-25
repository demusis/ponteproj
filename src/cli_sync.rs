//! `--sync`: the exchange with the shared folders that **Sincronizar agora**
//! does, without the window, so the phone receives what a script posted.
//!
//! What it keeps, and why:
//!
//! - Only in the shared-folder mode, and only with the password stored on
//!   this computer: the command never asks for anything. In the other
//!   modes there is nothing for it to exchange.
//! - It never runs beside a window of the same library. It takes the
//!   window's own lock (`janela.lock`, see [`crate::single_instance`]) plus
//!   a lock of its own, before the library is opened, and keeps both until
//!   it ends: a Ponte already open makes it stop touching nothing, and a
//!   Ponte opened while it runs waits for it instead of synchronising
//!   beside it (the window recognises the command by its lock).
//! - It never replaces the library (`allow_replace = false`): an exchange
//!   that needs the person's decision (joining a folder with documents of
//!   this computer, a safety copy that is not a good one) stops with
//!   nothing replaced and says that the Ponte must be opened.
//! - The answer is the summary the screen shows, plus the lists behind it:
//!   folders written and out of reach, edit conflicts created, copies kept
//!   aside.
use crate::intranet::IntranetMode;
use crate::single_instance::{self, CommandStart};
use crate::storage::Store;
use anyhow::{anyhow, bail, ensure, Result};
use serde_json::{json, Value};
use std::io::Write;
use std::path::Path;

pub const USAGE: &str = "--sync --saida ARQUIVO.json";

/// What the command says when a window of the library is open.
pub const WINDOW_OPEN: &str = "Feche o Ponte ou use Sincronizar na janela.";

/// Exit code of an exchange that stopped because it needs a decision of the
/// person, which only the window asks.
pub const EXIT_NEEDS_PERSON: i32 = 5;

/// The exchange stopped before replacing anything: the person must decide
/// in the window.
#[derive(Debug)]
pub struct NeedsPerson {
    pub question: String,
}
impl std::fmt::Display for NeedsPerson {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "A sincronização precisa de uma decisão sua; é preciso abrir o Ponte e sincronizar pela janela (Ajustes ▸ Equipe e sincronização). Nada foi substituído. {}",
            self.question
        )
    }
}
impl std::error::Error for NeedsPerson {}

/// What follows `--sync` on the command line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CliOptions {
    pub output: String,
}

pub fn parse_cli(args: &[String]) -> Result<CliOptions> {
    let mut output: Option<String> = None;
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--saida" => {
                ensure!(
                    output.is_none(),
                    "--saida foi informado duas vezes. Uso: {USAGE}"
                );
                match rest.next() {
                    Some(value) if !value.starts_with("--") && !value.trim().is_empty() => {
                        output = Some(value.clone())
                    }
                    _ => bail!("Informe o arquivo depois de --saida. Uso: {USAGE}"),
                }
            }
            other if other.starts_with("--") => {
                bail!("Opção desconhecida: {other}. Uso: {USAGE}")
            }
            other => bail!("Argumento inesperado: {other}. Uso: {USAGE}"),
        }
    }
    let output = output.ok_or_else(|| {
        anyhow!(
            "Informe --saida ARQUIVO.json: o resultado é gravado nesse arquivo novo. Uso: {USAGE}"
        )
    })?;
    Ok(CliOptions { output })
}

/// Whether a refusal of the exchange is a question to the person.
fn question(error: &str) -> Option<&str> {
    // `intranet::CONFIRM_REPLACE` (private there) and `CONFIRM_BAD_COPY`;
    // the tests below hold the first to the real refusal.
    [
        "[confirmar-substituicao]",
        crate::intranet::CONFIRM_BAD_COPY,
    ]
    .iter()
    .find_map(|mark| error.strip_prefix(mark))
    .map(str::trim)
}

/// The command on the library of `data_dir`: creates the `--saida` file,
/// takes the library from any window, checks the mode and the password,
/// exchanges and answers. `notice` is why the library in use is not the
/// one chosen for this computer, when that happened.
pub fn execute(
    options: &CliOptions,
    data_dir: &Path,
    notice: Option<&str>,
    stdout: &mut dyn Write,
) -> Result<()> {
    let mut output = crate::cli_output::create(&options.output, "Nada foi sincronizado.")?;
    // Held until the answer is written.
    let mut guard = None;
    let outcome = exchange(data_dir, &mut guard).map(|mut answer| {
        answer["library"] = json!(crate::paths::readable(&crate::paths::db_path_in(data_dir))
            .display()
            .to_string());
        answer["library_notice"] = json!(notice);
        answer["output_private"] = json!(output.private);
        answer
    });
    let result = match outcome {
        Ok(answer) => {
            let text = serde_json::to_string(&answer)?;
            let _ = writeln!(stdout, "{text}");
            match output.write_all(text.as_bytes()) {
                Ok(()) => Ok(()),
                Err(error) => Err(anyhow!(
                    "A sincronização {}, mas o resultado não pôde ser gravado em {}: {error}. O resultado completo está na saída padrão. Pode ter ficado um arquivo incompleto nesse caminho; apague-o antes de reutilizar o nome.",
                    if answer["synced"] == json!(true) { "FOI feita" } else { "não foi feita" },
                    output.path
                )),
            }
        }
        Err(error) => {
            output.write_error(&error);
            Err(error)
        }
    };
    drop(guard);
    result
}

fn exchange(data_dir: &Path, guard: &mut Option<single_instance::CommandGuard>) -> Result<Value> {
    let db = crate::paths::db_path_in(data_dir);
    ensure!(
        db.is_file(),
        "Ainda não há acervo neste computador (abra o Ponte uma vez); não há o que sincronizar."
    );
    *guard = Some(match single_instance::acquire_for_command(data_dir) {
        CommandStart::Ready(held) => held,
        CommandStart::WindowOpen => bail!("O Ponte está aberto neste computador. {WINDOW_OPEN} Nada foi sincronizado."),
        CommandStart::CommandRunning => bail!(
            "Já há uma sincronização por linha de comando em andamento neste computador; tente de novo quando ela terminar. Nada foi sincronizado."
        ),
        CommandStart::Unknown(error) => bail!(
            "Não foi possível confirmar que o Ponte está fechado ({error}). {WINDOW_OPEN} Nada foi sincronizado."
        ),
    });
    // The mode and the password are read without changing anything: a
    // library that does not synchronise by command is not even opened for
    // writing.
    let config = {
        let version: i64 =
            rusqlite::Connection::open_with_flags(&db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .and_then(|conn| conn.pragma_query_value(None, "user_version", |r| r.get(0)))
                .map_err(|e| {
                    anyhow!("Não foi possível ler o acervo: {e}. Nada foi sincronizado.")
                })?;
        ensure!(
            version >= crate::storage::SCHEMA_VERSION,
            "O acervo é de uma versão mais antiga do Ponte; abra o Ponte uma vez para atualizá-lo antes de sincronizar por comando. Nada foi sincronizado."
        );
        Store::open_read_only(&db)?.load_intranet_config()?
    };
    if config.mode != IntranetMode::SharedFolder {
        return Ok(json!({
            "ok": true,
            "synced": false,
            "situacao": "sem_pasta_compartilhada",
            "motivo": "Este computador não usa pasta compartilhada: não há o que sincronizar por comando. (Conectado a um computador principal, o Ponte envia as alterações sozinho; só neste computador, não há com quem sincronizar.)",
            "ponte_version": env!("CARGO_PKG_VERSION"),
        }));
    }
    ensure!(
        !config.folder_key.is_empty(),
        "A senha da pasta compartilhada não está guardada neste computador, e a sincronização por comando não a pede: não há o que sincronizar por comando. Use Sincronizar na janela, ou marque para lembrar a senha em Ajustes ▸ Equipe e sincronização. Nada foi sincronizado."
    );
    let mut store = Store::open_service(&db)?;
    let config = store.load_intranet_config()?;
    let key = config.folder_key.clone();
    let reporter = crate::ai::Reporter::silent();
    let report = store.sync_with_folders(&config, &key, false, &reporter);
    let replacement_notes = store.take_replacement_notes();
    let report = match report {
        Ok(report) => report,
        Err(error) => {
            let text = error.to_string();
            return Err(match question(&text) {
                Some(question) => NeedsPerson {
                    question: question.to_owned(),
                }
                .into(),
                None => error,
            });
        }
    };
    let mut notes = report.notes.clone();
    notes.extend(replacement_notes);
    Ok(json!({
        "ok": true,
        "synced": true,
        "ponte_version": env!("CARGO_PKG_VERSION"),
        "finished_at": chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        "summary": report.summary(),
        "changed": report.changed,
        "created": report.created,
        "revision": report.revision,
        "pushed": report.pushed,
        "merged_foreign": report.merged_foreign,
        "imported_new": report.imported_new,
        "imported_changed": report.imported_changed,
        "written_to": report.written_to,
        "unreachable": report.unreachable,
        "unwritten": report.unwritten,
        "conflicts_created": report.conflicts,
        "conflicts_pending": store.list_sync_conflicts()?.len(),
        "outbox_pending": store.list_offline_outbox()?.len(),
        "notes": notes,
        "preserve_failed": report.preserve_failed,
        "unsettled": report.unsettled,
        "renumbered": report.renumbered.iter().map(|n| json!({
            "title": n.title, "from": n.from, "to": n.to,
        })).collect::<Vec<_>>(),
        "promotion_wait": report.promotion_wait,
        "promoted": report.promoted,
    }))
}

/// `ponteproj.exe --sync ...` (the arguments after the command).
pub fn run_cli(args: &[String]) -> Result<()> {
    let options = parse_cli(args)?;
    let resolution = crate::paths::resolution()?;
    crate::paths::ensure_openable(&resolution.data_dir)?;
    execute(
        &options,
        &resolution.data_dir,
        resolution.notice.as_deref(),
        &mut std::io::stdout(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::intranet::IntranetConfig;

    const KEY: &str = "senha-de-teste-123";

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }
    fn folder_config(file: &Path, key: &str) -> IntranetConfig {
        IntranetConfig {
            mode: IntranetMode::SharedFolder,
            member_name: "Casa".into(),
            folder_files: vec![file.display().to_string()],
            folder_key: key.into(),
            remember_folder_key: !key.is_empty(),
            ..IntranetConfig::default()
        }
    }
    /// A library folder with one document, in the shared-folder mode with
    /// `key` stored, and the folder file it uses.
    fn library(key: &str) -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("dados");
        let drive = dir.path().join("Drive");
        std::fs::create_dir_all(&drive).unwrap();
        let file = drive.join("ponte-sync.ponte");
        let mut store = Store::open(&crate::paths::db_path_in(&data)).unwrap();
        store
            .save_intranet_config(&folder_config(&file, key))
            .unwrap();
        store
            .import_capture(&crate::model::sample_capture())
            .unwrap();
        (dir, data, file)
    }
    fn run(data: &Path, out: &Path) -> Result<Value> {
        let options = CliOptions {
            output: out.display().to_string(),
        };
        execute(&options, data, None, &mut Vec::new())?;
        Ok(written(out))
    }
    fn written(out: &Path) -> Value {
        serde_json::from_slice(&std::fs::read(out).unwrap()).unwrap()
    }

    #[test]
    fn the_options_are_checked_and_named() {
        assert_eq!(
            parse_cli(&args(&["--saida", "s.json"])).unwrap().output,
            "s.json"
        );
        let cases: [(&[&str], &str); 5] = [
            (&[], "Informe --saida"),
            (
                &["--saida", "s.json", "--forcar"],
                "Opção desconhecida: --forcar",
            ),
            (&["--saida"], "Informe o arquivo depois de --saida"),
            (
                &["--saida", "a.json", "--saida", "b.json"],
                "--saida foi informado duas vezes",
            ),
            (
                &["pasta", "--saida", "s.json"],
                "Argumento inesperado: pasta",
            ),
        ];
        for (list, expected) in cases {
            let error = parse_cli(&args(list)).unwrap_err().to_string();
            assert!(
                error.contains(expected) && error.contains("Uso: --sync"),
                "{list:?}: {error}"
            );
        }
    }

    #[test]
    fn the_command_writes_the_folder_and_answers_what_the_screen_shows() {
        let (dir, data, file) = library(KEY);
        let out = dir.path().join("sincronizacao.json");
        let answer = run(&data, &out).unwrap();
        assert_eq!(answer["ok"], json!(true), "{answer}");
        assert_eq!(answer["synced"], json!(true));
        assert_eq!(answer["created"], json!(true));
        assert_eq!(
            answer["written_to"].as_array().unwrap().len(),
            1,
            "{answer}"
        );
        assert_eq!(answer["unreachable"], json!([]));
        assert_eq!(answer["conflicts_created"], json!(0));
        assert_eq!(answer["outbox_pending"], json!(0));
        assert_eq!(answer["output_private"], json!(true));
        assert!(
            answer["summary"]
                .as_str()
                .unwrap()
                .contains("gravado em 1 pasta"),
            "{answer}"
        );
        assert!(file.exists(), "the folder file was written");
        // The locks are given back when the command ends.
        assert!(!single_instance::command_running(&data));
        assert!(matches!(
            single_instance::acquire(&data),
            single_instance::Window::Mine(_)
        ));
        // A second exchange has nothing new.
        let again = run(&data, &dir.path().join("de-novo.json")).unwrap();
        assert_eq!(again["synced"], json!(true));
        assert_eq!(again["created"], json!(false));
    }

    #[cfg(windows)]
    #[test]
    fn an_open_window_or_another_command_makes_it_stop_touching_nothing() {
        let (dir, data, file) = library(KEY);
        let window = single_instance::acquire(&data);
        assert!(matches!(window, single_instance::Window::Mine(_)));
        let out = dir.path().join("s.json");
        let error = run(&data, &out).unwrap_err().to_string();
        assert!(error.contains(WINDOW_OPEN), "{error}");
        assert_eq!(written(&out)["ok"], json!(false));
        assert!(!file.exists(), "nothing was synchronised");
        // The window is not taken for a command.
        assert!(!single_instance::command_running(&data));
        drop(window);
        // While a command holds the library, a window sees that it is a
        // command (it waits), and a second command stops.
        let CommandStart::Ready(held) = single_instance::acquire_for_command(&data) else {
            panic!("the library is free");
        };
        assert!(single_instance::command_running(&data));
        assert!(matches!(
            single_instance::acquire(&data),
            single_instance::Window::Other
        ));
        let error = run(&data, &dir.path().join("s2.json"))
            .unwrap_err()
            .to_string();
        assert!(error.contains("Já há uma sincronização"), "{error}");
        assert!(
            single_instance::wait_for_command(&data, std::time::Duration::from_millis(300))
                .is_none()
        );
        drop(held);
        assert!(!single_instance::command_running(&data));
        assert!(
            single_instance::wait_for_command(&data, std::time::Duration::from_millis(300))
                .is_some()
        );
        assert!(!file.exists());
    }

    #[test]
    fn without_a_shared_folder_or_its_stored_password_there_is_nothing_to_sync() {
        // Only this computer: an answer, not a failure, and nothing written.
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("dados");
        drop(Store::open(&crate::paths::db_path_in(&data)).unwrap());
        let answer = run(&data, &dir.path().join("s.json")).unwrap();
        assert_eq!(answer["ok"], json!(true));
        assert_eq!(answer["synced"], json!(false));
        assert_eq!(answer["situacao"], json!("sem_pasta_compartilhada"));
        // The folder without the password kept here: refused, nothing written.
        let (dir, data, file) = library("");
        let error = run(&data, &dir.path().join("s.json"))
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("não há o que sincronizar por comando"),
            "{error}"
        );
        assert!(!file.exists());
        // No library at all: nothing is created.
        let empty = tempfile::tempdir().unwrap();
        let error = run(&empty.path().join("dados"), &empty.path().join("s.json"))
            .unwrap_err()
            .to_string();
        assert!(error.contains("Ainda não há acervo"), "{error}");
        assert!(!empty.path().join("dados").exists());
    }

    #[test]
    fn a_question_to_the_person_stops_the_command_with_nothing_replaced() {
        // The folder already holds a library; this computer has its own
        // document and never exchanged: joining would replace it.
        let (dir, data, file) = library(KEY);
        run(&data, &dir.path().join("primeira.json")).unwrap();
        let other = dir.path().join("outro");
        let mut store = Store::open(&crate::paths::db_path_in(&other)).unwrap();
        store
            .save_intranet_config(&folder_config(&file, KEY))
            .unwrap();
        let mut own = crate::model::sample_capture();
        own.request_id = uuid::Uuid::new_v4().to_string();
        own.document_number = "SEFAZ-PRO-2026/00777".into();
        own.source_url = own.source_url.replace("00001", "00777");
        store.import_capture(&own).unwrap();
        drop(store);
        let before = std::fs::read(&file).unwrap();
        let out = dir.path().join("segunda.json");
        let error = run(&other, &out).unwrap_err();
        assert!(error.downcast_ref::<NeedsPerson>().is_some(), "{error:#}");
        let text = error.to_string();
        assert!(
            text.contains("abrir o Ponte") && text.contains("Nada foi substituído"),
            "{text}"
        );
        assert!(!text.contains("[confirmar-"), "{text}");
        assert_eq!(written(&out)["ok"], json!(false));
        assert_eq!(
            std::fs::read(&file).unwrap(),
            before,
            "the folder is untouched"
        );
        let store = Store::open(&crate::paths::db_path_in(&other)).unwrap();
        let numbers: Vec<String> = store
            .list_documents("")
            .unwrap()
            .into_iter()
            .map(|d| d.document_number)
            .collect();
        assert_eq!(numbers, ["SEFAZ-PRO-2026/00777"], "nothing replaced here");
    }
}
