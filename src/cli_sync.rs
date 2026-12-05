//! `--sync`: the exchange with the shared folders that **Sincronizar agora**
//! does, without the window, so the phone receives what a script posted.
//!
//! What it keeps, and why:
//!
//! - Only in the shared-folder mode, and only with the password stored on
//!   this computer: the command never asks for anything. In the other
//!   modes there is nothing for it to exchange.
//! - It never runs beside a window of the same library. Before the library
//!   is opened it takes, without sharing, `janelas.lock` (which every window
//!   holds shared for its whole life, with or without `janela.lock`), the
//!   window's own `janela.lock` and its own lock, in which it writes its
//!   process and deadline (see [`crate::single_instance`]). A Ponte already
//!   open makes it stop touching nothing; a Ponte opened while it runs waits
//!   for it, and names the process and how to end it when it takes long.
//! - It reads the mode and the password without writing, and refuses a
//!   library that is not in the schema of this build: it never migrates.
//! - It never replaces the library (`allow_replace = false`): an exchange
//!   that needs the person's decision stops with nothing replaced and says
//!   that the Ponte must be opened (exit code 5).
//! - It ends within [`DEADLINE`]: past it the process answers and ends,
//!   which leaves the library as an exchange interrupted at that moment
//!   would (every step writes in transactions, the shared files by
//!   replacement; the next exchange goes on).
//! - Every refusal carries a `motivo` a script can read, and some an exit
//!   code of their own (see [`crate::cli_output::Refusal`]).
use crate::cli_output::{refusal, Place, Refusal};
use crate::intranet::IntranetMode;
use crate::single_instance::{self, CommandInfo, CommandStart};
use crate::storage::Store;
use anyhow::{anyhow, bail, ensure, Result};
use serde_json::{json, Value};
use std::io::Write;
use std::path::Path;
use std::time::Duration;

pub const USAGE: &str = "--sync --saida ARQUIVO.json";

/// What the command says when a window of the library is open.
pub const WINDOW_OPEN: &str = "Feche o Ponte ou use Sincronizar na janela.";

/// The longest a command exchange may take.
pub const DEADLINE: Duration = Duration::from_secs(15 * 60);

/// Exit code of an exchange that stopped because it needs a decision of the
/// person, which only the window asks.
pub const EXIT_NEEDS_PERSON: i32 = 5;
/// Exit code of a refusal because the Ponte is open on this library.
pub const EXIT_WINDOW_OPEN: i32 = 6;
/// Exit code of an exchange that passed [`DEADLINE`] and was ended.
pub const EXIT_DEADLINE: i32 = 7;

const NOTHING_SYNCED: &str = "Nada foi sincronizado.";
/// What is known once the exchange itself started: the folder may have been
/// written, the library here was not replaced.
const STOPPED: &str = "O acervo deste computador não foi substituído; o que a sincronização já tinha gravado na pasta compartilhada fica lá, e a próxima sincronização parte dele.";

/// Removes the temporary libraries an exchange builds
/// (`temp\sync-<32 hex>.sqlite3` and its `-wal` and `-shm`) that an exchange
/// ended by its deadline left. Called with the command's locks held: no
/// window lives and no other command runs, so none of them is in use.
fn sweep_temporary_libraries(data_dir: &Path) {
    let Ok(entries) = std::fs::read_dir(data_dir.join("temp")) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let stem = ["", "-wal", "-shm"]
            .iter()
            .find_map(|suffix| name.strip_suffix(&format!(".sqlite3{suffix}")));
        let ours = stem
            .and_then(|stem| stem.strip_prefix("sync-"))
            .is_some_and(|id| id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()));
        if ours && entry.file_type().is_ok_and(|t| t.is_file()) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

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
    // the tests hold the first to the real refusal.
    [
        "[confirmar-substituicao]",
        crate::intranet::CONFIRM_BAD_COPY,
    ]
    .iter()
    .find_map(|mark| crate::replace::shown(error).strip_prefix(mark))
    .map(str::trim)
    // The passwords a change of the folder's password asks for (P4s).
    .or_else(|| {
        [
            crate::rotation::ASK_GUARD,
            crate::rotation::ASK_OLD,
            crate::rotation::ASK_NEW,
            crate::rotation::ASK_TWICE,
        ]
        .iter()
        .any(|ask| error.contains(ask))
        .then_some(error)
    })
}

/// The command on the library of `place`: creates the `--saida` file, takes
/// the library from any window, checks the schema, the mode and the
/// password, exchanges within `deadline` and answers. The standard output
/// gets one short line (the whole answer only when the file could not
/// take it).
pub fn execute(options: &CliOptions, place: &Place, stdout: &mut dyn Write) -> Result<()> {
    execute_within(options, place, DEADLINE, stdout, exchange)
}

/// [`execute`] with the deadline and the exchange itself given (the tests
/// make it stall).
fn execute_within(
    options: &CliOptions,
    place: &Place,
    deadline: Duration,
    stdout: &mut dyn Write,
    work: impl FnOnce(&Path) -> Result<Value> + Send + 'static,
) -> Result<()> {
    let mut output = crate::cli_output::create(&options.output, &place.refused(), NOTHING_SYNCED)?;
    let data_dir = place.data_dir;
    let db = crate::paths::db_path_in(data_dir);
    let mut guard = None;
    let mut ended_by_deadline = false;
    let outcome = (|| -> Result<Value> {
        if !db.is_file() {
            return Err(refusal(
                "sem_acervo",
                "Ainda não há acervo neste computador (abra o Ponte uma vez); não há o que sincronizar.",
            ));
        }
        guard = Some(take_library(data_dir, deadline)?);
        // What an exchange ended by its deadline left behind; with the
        // locks held no other exchange of this library can be using it.
        sweep_temporary_libraries(data_dir);
        let config = read_config(&db)?;
        if config.mode != IntranetMode::SharedFolder {
            return Ok(json!({
                "ok": true,
                "synced": false,
                "motivo": "sem_pasta_compartilhada",
                "mensagem": "Este computador não usa pasta compartilhada: não há o que sincronizar por comando. (Conectado a um computador principal, o Ponte envia as alterações sozinho; só neste computador, não há com quem sincronizar.)",
                "ponte_version": env!("CARGO_PKG_VERSION"),
            }));
        }
        if config.folder_key.is_empty() {
            return Err(refusal(
                "sem_senha_guardada",
                format!("A senha da pasta compartilhada não está guardada neste computador, e a sincronização por comando não a pede: não há o que sincronizar por comando. Use Sincronizar na janela, ou marque para lembrar a senha em Ajustes ▸ Equipe e sincronização. {NOTHING_SYNCED}"),
            ));
        }
        // The exchange runs on a thread of its own so that the deadline can
        // end the command whatever the exchange waits for.
        let (sender, receiver) = std::sync::mpsc::channel();
        let db_for_work = db.clone();
        std::thread::Builder::new()
            .name("ponte-sync-comando".into())
            .spawn(move || {
                let _ = sender.send(work(&db_for_work));
            })
            .map_err(|e| anyhow!("Não foi possível começar a sincronização: {e}. {NOTHING_SYNCED}"))?;
        match receiver.recv_timeout(deadline) {
            Ok(result) => result,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => Err(refusal(
                "erro_interno",
                format!("A sincronização parou por um erro interno do Ponte. {STOPPED}"),
            )),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                ended_by_deadline = true;
                Err(Refusal {
                    motivo: "prazo_esgotado",
                    exit_code: EXIT_DEADLINE,
                    message: format!(
                        "A sincronização passou de {} e foi encerrada. {STOPPED} Confira a pasta compartilhada e a rede. Uma sincronização que precisa de mais tempo que isso não termina por comando: use Sincronizar na janela, que não tem esse prazo.",
                        match deadline.as_secs().div_ceil(60) {
                            1 => "1 minuto".to_owned(),
                            n => format!("{n} minutos"),
                        }
                    ),
                }
                .into())
            }
        }
    })()
    .map(|mut answer| {
        answer["library"] = json!(crate::paths::readable(&db).display().to_string());
        answer["library_notice"] = json!(place.notice);
        answer["output_private"] = json!(output.private);
        answer
    });
    let result = match outcome {
        Ok(answer) => {
            let text = serde_json::to_string(&answer)?;
            match output.write_all(text.as_bytes()) {
                Ok(()) => {
                    let _ = writeln!(
                        stdout,
                        "{}",
                        json!({"ok": true, "synced": answer["synced"], "saida": output.path})
                    );
                    Ok(())
                }
                Err(error) => {
                    // The only copy of the answer of an exchange that was done.
                    let _ = writeln!(stdout, "{text}");
                    Err(anyhow!(
                        "A sincronização {}, mas o resultado não pôde ser gravado em {}: {error}. O resultado completo está na saída padrão. Pode ter ficado um arquivo incompleto nesse caminho; apague-o antes de reutilizar o nome.",
                        if answer["synced"] == json!(true) { "FOI feita" } else { "não foi feita" },
                        output.path
                    ))
                }
            }
        }
        Err(error) => {
            output.write_error(&error);
            Err(error)
        }
    };
    if ended_by_deadline {
        // The exchange may still be writing: the locks stay with the process,
        // which ends now (the caller exits), never before it.
        std::mem::forget(guard);
    } else {
        drop(guard);
    }
    result
}

/// The library, taken from every window (see [`single_instance`]).
fn take_library(data_dir: &Path, deadline: Duration) -> Result<single_instance::CommandGuard> {
    match single_instance::acquire_for_command(data_dir, &CommandInfo::now(deadline)) {
        CommandStart::Ready(held) => Ok(held),
        CommandStart::WindowOpen => Err(Refusal {
            motivo: "janela_aberta",
            exit_code: EXIT_WINDOW_OPEN,
            message: format!("O Ponte está aberto neste computador. {WINDOW_OPEN} {NOTHING_SYNCED}"),
        }
        .into()),
        CommandStart::CommandRunning => Err(refusal(
            "comando_em_andamento",
            format!("Já há uma sincronização por linha de comando em andamento neste computador; tente de novo quando ela terminar. {NOTHING_SYNCED}"),
        )),
        CommandStart::Unknown(error) => Err(refusal(
            "trava_indisponivel",
            format!("Não foi possível confirmar que o Ponte está fechado ({error}). {WINDOW_OPEN} {NOTHING_SYNCED}"),
        )),
    }
}

/// The configuration, read without writing, from a library in the schema of
/// this build (the command never migrates: the window does).
fn read_config(db: &Path) -> Result<crate::intranet::IntranetConfig> {
    let version: i64 =
        rusqlite::Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .and_then(|conn| {
                conn.busy_timeout(Duration::from_secs(5))?;
                conn.pragma_query_value(None, "user_version", |r| r.get(0))
            })
            .map_err(|e| crate::cli_output::friendly(e.into(), NOTHING_SYNCED))?;
    if version > crate::storage::LIBRARY_SCHEMA {
        return Err(refusal(
            "versao_do_acervo",
            format!("Este acervo foi gravado por uma versão mais nova do Ponte; atualize o Ponte deste computador antes de sincronizar. {NOTHING_SYNCED}"),
        ));
    }
    if version < crate::storage::LIBRARY_SCHEMA {
        return Err(refusal(
            "versao_do_acervo",
            format!("O acervo ainda não foi atualizado para esta versão do Ponte; abra o Ponte uma vez para atualizá-lo antes de sincronizar por comando. {NOTHING_SYNCED}"),
        ));
    }
    Store::open_read_only(db)
        .and_then(|store| store.load_intranet_config())
        .map_err(|e| crate::cli_output::friendly(e, NOTHING_SYNCED))
}

/// The exchange itself, on the library at `db` (already checked).
fn exchange(db: &Path) -> Result<Value> {
    let mut store =
        Store::open_service(db).map_err(|e| crate::cli_output::friendly(e, NOTHING_SYNCED))?;
    store
        .refuse_in_consult()
        .map_err(|e| crate::cli_output::friendly(e, NOTHING_SYNCED))?;
    let config = store.load_intranet_config()?;
    let key = config.folder_key.clone();
    let reporter = crate::ai::Reporter::silent();
    let report = store.sync_with_folders(&config, &key, None, &reporter);
    let replacement_notes = store.take_replacement_notes();
    let report = match report {
        Ok(report) => report,
        Err(error) => {
            let text = error.to_string();
            return Err(match question(&text) {
                Some(question) => Refusal {
                    motivo: "precisa_de_decisao",
                    exit_code: EXIT_NEEDS_PERSON,
                    message: format!(
                        "A sincronização precisa de uma decisão sua; é preciso abrir o Ponte e sincronizar pela janela (Ajustes ▸ Equipe e sincronização). Nada foi substituído. {question}"
                    ),
                }
                .into(),
                None => {
                    let error = crate::cli_output::friendly(error, STOPPED);
                    if error.downcast_ref::<Refusal>().is_some() {
                        error
                    } else {
                        anyhow!("A sincronização parou antes de terminar: {error:#}. {STOPPED}")
                    }
                }
            });
        }
    };
    let mut notes = report.notes.clone();
    notes.extend(replacement_notes);
    // The exchange is done: what is only counted afterwards never makes it
    // look failed (`null` when it could not be counted).
    let conflicts_pending = store.list_sync_conflicts().ok().map(|v| v.len());
    let outbox_pending = store.list_offline_outbox().ok().map(|v| v.len());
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
        "conflicts_pending": conflicts_pending,
        "outbox_pending": outbox_pending,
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
        &Place {
            data_dir: &resolution.data_dir,
            home: resolution.home.as_deref(),
            notice: resolution.notice.as_deref(),
        },
        &mut std::io::stdout(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli_output::motivo_of;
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
    fn options(out: &Path) -> CliOptions {
        CliOptions {
            output: out.display().to_string(),
        }
    }
    fn run(data: &Path, out: &Path) -> Result<Value> {
        execute(&options(out), &Place::folder(data), &mut Vec::new())?;
        Ok(written(out))
    }
    fn written(out: &Path) -> Value {
        serde_json::from_slice(&std::fs::read(out).unwrap()).unwrap()
    }
    fn exit_code(error: &anyhow::Error) -> i32 {
        error.downcast_ref::<Refusal>().map_or(1, |r| r.exit_code)
    }

    /// P4s, conserto 7: os pedidos de senha da troca de senha da pasta são
    /// decisões da pessoa, não falhas.
    #[test]
    fn p4s_password_questions_need_a_person() {
        for ask in [
            crate::rotation::ASK_GUARD,
            crate::rotation::ASK_OLD,
            crate::rotation::ASK_NEW,
        ] {
            assert!(question(ask).is_some(), "{ask}");
        }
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
        let mut stdout = Vec::new();
        execute(&options(&out), &Place::folder(&data), &mut stdout).unwrap();
        let answer = written(&out);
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
        // The standard output gets one short line, never the answer.
        let line: Value = serde_json::from_slice(stdout.trim_ascii()).unwrap();
        assert_eq!(
            line,
            json!({"ok": true, "synced": true, "saida": out.display().to_string()})
        );
        // The locks are given back when the command ends.
        assert!(matches!(
            single_instance::hold_presence(&data),
            single_instance::PresenceStart::Held(_)
        ));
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
    fn any_window_or_another_command_makes_it_stop_touching_nothing() {
        let (dir, data, file) = library(KEY);
        // A window with its lock.
        let window = single_instance::acquire(&data);
        let presence = single_instance::hold_presence(&data);
        assert!(matches!(window, single_instance::Window::Mine(_)));
        let out = dir.path().join("s.json");
        let error = run(&data, &out).unwrap_err();
        assert_eq!(motivo_of(&error), "janela_aberta");
        assert_eq!(exit_code(&error), EXIT_WINDOW_OPEN);
        assert!(error.to_string().contains(WINDOW_OPEN), "{error}");
        assert_eq!(written(&out)["motivo"], json!("janela_aberta"));
        assert_eq!(written(&out)["ok"], json!(false));
        drop(window);
        // A window that opened without `janela.lock` (an unanswered
        // hand-over, a lock it could not use): still seen.
        let out = dir.path().join("s-sem-trava.json");
        let error = run(&data, &out).unwrap_err();
        assert_eq!(motivo_of(&error), "janela_aberta", "{error}");
        drop(presence);
        assert!(!file.exists(), "nothing was synchronised");

        // While a command holds the library, a window cannot be present
        // (it waits), reads who the command is, and a second command stops.
        let info = CommandInfo::now(DEADLINE);
        let CommandStart::Ready(held) = single_instance::acquire_for_command(&data, &info) else {
            panic!("the library is free");
        };
        assert!(matches!(
            single_instance::hold_presence(&data),
            single_instance::PresenceStart::Command
        ));
        assert_eq!(single_instance::command_info(&data), Some(info.clone()));
        let message = single_instance::command_message(&data);
        assert!(
            message.contains(&format!("taskkill /PID {}", info.pid)),
            "{message}"
        );
        let error = run(&data, &dir.path().join("s2.json")).unwrap_err();
        assert_eq!(motivo_of(&error), "comando_em_andamento", "{error}");
        assert!(matches!(
            single_instance::wait_for_presence(&data, Duration::from_millis(300)),
            single_instance::PresenceStart::Command
        ));
        drop(held);
        // Released (its own lock last): the window comes in and holds both.
        assert!(matches!(
            single_instance::wait_for_presence(&data, Duration::from_millis(300)),
            single_instance::PresenceStart::Held(_)
        ));
        assert!(matches!(
            single_instance::acquire(&data),
            single_instance::Window::Mine(_)
        ));
        assert!(!file.exists());
    }

    #[cfg(windows)]
    #[test]
    fn a_lock_only_looked_at_does_not_refuse_the_command() {
        // Another process opens the lock for an instant (as a probe does):
        // the command tries again instead of answering "Ponte aberto".
        let (dir, data, _file) = library(KEY);
        let held = single_instance::acquire(&data);
        assert!(matches!(held, single_instance::Window::Mine(_)));
        let releaser = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(120));
            drop(held);
        });
        let answer = run(&data, &dir.path().join("s.json")).unwrap();
        releaser.join().unwrap();
        assert_eq!(answer["synced"], json!(true));
    }

    #[test]
    fn an_exchange_past_the_deadline_is_ended_and_says_so() {
        let (dir, data, file) = library(KEY);
        let out = dir.path().join("s.json");
        let error = execute_within(
            &options(&out),
            &Place::folder(&data),
            Duration::from_millis(200),
            &mut Vec::new(),
            |_| {
                std::thread::sleep(Duration::from_secs(3));
                Ok(json!({"ok": true, "synced": true}))
            },
        )
        .unwrap_err();
        assert_eq!(motivo_of(&error), "prazo_esgotado");
        assert_eq!(exit_code(&error), EXIT_DEADLINE);
        assert!(error.to_string().contains("foi encerrada"), "{error}");
        assert_eq!(written(&out)["motivo"], json!("prazo_esgotado"));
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
        assert_eq!(answer["motivo"], json!("sem_pasta_compartilhada"));
        // The folder without the password kept here: refused, nothing written.
        let (dir, data, file) = library("");
        let error = run(&data, &dir.path().join("s.json")).unwrap_err();
        assert_eq!(motivo_of(&error), "sem_senha_guardada");
        assert!(
            error
                .to_string()
                .contains("não há o que sincronizar por comando"),
            "{error}"
        );
        assert!(!file.exists());
        // No library at all: nothing is created.
        let empty = tempfile::tempdir().unwrap();
        let error = run(&empty.path().join("dados"), &empty.path().join("s.json")).unwrap_err();
        assert_eq!(motivo_of(&error), "sem_acervo");
        assert!(!empty.path().join("dados").exists());
        // The output never goes into the folder of the library.
        let (_dir, data, _file) = library(KEY);
        let error = run(&data, &data.join("s.json")).unwrap_err();
        assert_eq!(motivo_of(&error), "saida_invalida");
    }

    #[test]
    fn a_library_not_in_this_schema_is_refused_and_never_migrated() {
        for (version, expected) in [(21, "abra o Ponte uma vez"), (99, "atualize o Ponte")] {
            let (dir, data, file) = library(KEY);
            let db = crate::paths::db_path_in(&data);
            rusqlite::Connection::open(&db)
                .unwrap()
                .pragma_update(None, "user_version", version)
                .unwrap();
            let error = run(&data, &dir.path().join("s.json")).unwrap_err();
            assert_eq!(motivo_of(&error), "versao_do_acervo");
            assert!(error.to_string().contains(expected), "{error}");
            let now: i64 = rusqlite::Connection::open(&db)
                .unwrap()
                .pragma_query_value(None, "user_version", |r| r.get(0))
                .unwrap();
            assert_eq!(now, version, "not migrated");
            assert!(!file.exists());
        }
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
        assert_eq!(motivo_of(&error), "precisa_de_decisao", "{error:#}");
        assert_eq!(exit_code(&error), EXIT_NEEDS_PERSON);
        let text = error.to_string();
        assert!(
            text.contains("abrir o Ponte") && text.contains("Nada foi substituído"),
            "{text}"
        );
        assert!(!text.contains("[confirmar-"), "{text}");
        assert_eq!(written(&out)["motivo"], json!("precisa_de_decisao"));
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

    #[test]
    fn a_panic_in_the_exchange_is_an_internal_error_not_the_deadline() {
        let (dir, data, _file) = library(KEY);
        let out = dir.path().join("p.json");
        let started = std::time::Instant::now();
        let error = execute_within(
            &options(&out),
            &Place::folder(&data),
            Duration::from_secs(60),
            &mut Vec::new(),
            |_| panic!("sonda"),
        )
        .unwrap_err();
        assert!(started.elapsed() < Duration::from_secs(30));
        assert_eq!(motivo_of(&error), "erro_interno", "{error}");
        assert_eq!(exit_code(&error), 1);
        assert_eq!(written(&out)["motivo"], json!("erro_interno"));
        // The locks were given back.
        assert!(matches!(
            single_instance::hold_presence(&data),
            single_instance::PresenceStart::Held(_)
        ));
    }

    #[test]
    fn the_temporary_libraries_of_an_ended_exchange_are_swept() {
        let (dir, data, _file) = library(KEY);
        let temp = data.join("temp");
        std::fs::create_dir_all(&temp).unwrap();
        let left = format!("sync-{}", "ab12".repeat(8));
        for suffix in ["", "-wal", "-shm"] {
            std::fs::write(temp.join(format!("{left}.sqlite3{suffix}")), b"x").unwrap();
        }
        // Other names there are not the exchange's.
        std::fs::write(temp.join("sync-curto.sqlite3"), b"x").unwrap();
        std::fs::write(temp.join("12-anexo.pdf"), b"x").unwrap();
        run(&data, &dir.path().join("s.json")).unwrap();
        for suffix in ["", "-wal", "-shm"] {
            assert!(!temp.join(format!("{left}.sqlite3{suffix}")).exists());
        }
        assert!(temp.join("sync-curto.sqlite3").exists());
        assert!(temp.join("12-anexo.pdf").exists());
    }

    #[cfg(windows)]
    #[test]
    fn only_a_command_that_holds_its_lock_keeps_a_window_out_and_is_named() {
        let (_dir, data, _file) = library(KEY);
        // Something else holds `janelas.lock` (a cloud client): the window
        // opens without presence, as with `janela.lock`; no process is named.
        let foreign = {
            use std::os::windows::fs::OpenOptionsExt;
            std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(false)
                .share_mode(0)
                .open(data.join(crate::recovery::PRESENCE_LOCK))
                .unwrap()
        };
        assert!(matches!(
            single_instance::hold_presence(&data),
            single_instance::PresenceStart::Unknown
        ));
        // A command that did not get the library left no name behind.
        assert!(matches!(
            single_instance::acquire_for_command(&data, &CommandInfo::now(DEADLINE)),
            CommandStart::WindowOpen
        ));
        assert_eq!(single_instance::command_info(&data), None);
        assert!(!single_instance::command_message(&data).contains("taskkill"));
        drop(foreign);
        // A finished command is never named either.
        let CommandStart::Ready(held) =
            single_instance::acquire_for_command(&data, &CommandInfo::now(DEADLINE))
        else {
            panic!("free");
        };
        assert!(single_instance::command_info(&data).is_some());
        drop(held);
        assert_eq!(single_instance::command_info(&data), None);
    }

    #[test]
    fn an_exchange_that_stops_never_claims_that_nothing_was_synchronised() {
        let (dir, data, _file) = library(KEY);
        run(&data, &dir.path().join("primeira.json")).unwrap();
        // The password stored here no longer opens the folder's file.
        let db = crate::paths::db_path_in(&data);
        let mut store = Store::open(&db).unwrap();
        let mut config = store.load_intranet_config().unwrap();
        config.folder_key = "outra-senha-999".into();
        store.save_intranet_config(&config).unwrap();
        drop(store);
        let error = run(&data, &dir.path().join("s.json")).unwrap_err();
        let text = error.to_string();
        assert!(text.contains("não foi substituído"), "{text}");
        assert!(!text.contains("Nada foi sincronizado"), "{text}");
    }
}
