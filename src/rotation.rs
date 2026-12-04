//! A troca de senha da pasta compartilhada, no computador, até o ponto sem
//! volta (etapa P4p1 do desenho do fechamento, §7.2; RF11, RF17, RF18).
//!
//! A senha nova grava um destino novo `<raiz>-g<M>.ponte`, nunca por cima do
//! destino atual N: um escritor com a senha antiga grava no nome que conhece
//! e não alcança o novo. O plano, gravado no acervo (selado) antes de tocar a
//! pasta, é retomado a cada sincronização:
//! 1. o número M, acima de todo `-g<k>` de qualquer espelho (RF17);
//! 2. em cada espelho, o `-g<M>` em preparo (`em_preparo` = o plano),
//!    selado com a senha nova, num nome livre, relido autenticado.
//!
//! Antes do ponto sem volta (P4p2), um `-g<k>` com k ≥ M que não é do plano,
//! uma cópia em conflito de um deles ou um piso que subiu desfazem o plano.
//! O desfazer é retomável e só apaga cópias que provam ser do plano.
//!
//! Com "Guardar a senha neste computador" desligado, nenhuma senha vai para
//! o plano: a senha nova vive na sessão, e a retomada a pede de novo.
use crate::ai::Reporter;
use crate::folder_health::{conflict_destination, destination_name, destination_of, NomeDeDestino};
use crate::intranet::{IntranetConfig, IntranetMode};
use crate::sharedfolder::{self, Found, PRIMEIRO_DESTINO};
use crate::storage::Store;
use anyhow::{anyhow, bail, ensure, Context, Result};
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// A tabela do plano: uma linha só, selada como o resto do acervo.
pub(crate) const ROTATION_PLAN_SQL: &str = "CREATE TABLE IF NOT EXISTS rotation_plan(id INTEGER PRIMARY KEY CHECK(id=1), payload BLOB NOT NULL);";

const SAME: &str = "A senha nova é igual à atual. Escolha uma senha que esta pasta nunca usou.";
const MIRRORS: &str = "Conecte todos os espelhos da pasta para trocar a senha.";
const UNDONE: &str = "Outro aparelho começou a trocar a senha da pasta ao mesmo tempo. Esta troca foi desfeita e a senha continua a anterior; nada se perdeu. Se a troca do outro aparelho terminar, digite aqui a senha nova definida lá; senão, peça a troca de novo em alguns minutos.";
const MOVED: &str = "As pastas configuradas mudaram depois que a troca de senha começou. A troca foi desfeita e a senha continua a anterior; peça a troca de novo se ainda quiser.";
const DAMAGED: &str = "O plano da troca de senha da pasta não pôde ser lido e foi descartado; a senha continua a anterior. Uma cópia em preparo que ele tenha gravado fica na pasta e não é usada.";
const RETRY: &str = "não pôde ser lido agora; a próxima sincronização tenta de novo.";
const ASK_NEW: &str =
    "Uma troca de senha da pasta ficou pela metade. Digite a senha nova escolhida para ela.";

/// Acima do destino do piso mais isto, um `-g<k>` fica fora da conta e do
/// abandono, abrindo ou não (V7): um arquivo plantado não leva o número.
const CEILING: u32 = 1000;
/// O maior número de destino (nove algarismos).
const LAST_DESTINATION: u32 = 999_999_999;

/// Até onde a troca de senha chegou.
pub enum RotationOutcome {
    /// O destino novo está em preparo, conferido em todos os espelhos: falta
    /// o ponto sem volta. `notes`: o que ficou fora da conta do número.
    Preparada { destino: u32, notes: Vec<String> },
    /// O plano foi desfeito (outra troca ao mesmo tempo).
    Desfeita { message: String },
    /// A troca terminou: o destino novo finalizado e os marcadores postos.
    Concluida { destino: u32, notes: Vec<String> },
}

/// O texto da tela de troca de senha (P4p2): ainda não feito.
pub const SCREEN_TEXT: &[&str] = &[];

/// A retomada precisa da senha nova, que não está guardada nem na sessão.
#[derive(Debug)]
pub struct AsksNewPassword;

impl std::fmt::Display for AsksNewPassword {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(ASK_NEW)
    }
}

impl std::error::Error for AsksNewPassword {}

/// O plano gravado não se abre (selo ou conteúdo danificado).
#[derive(Debug)]
struct DamagedPlan;

impl std::fmt::Display for DamagedPlan {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(DAMAGED)
    }
}

impl std::error::Error for DamagedPlan {}

/// O plano gravado. Sem `Debug`: as senhas nunca vão para um registro.
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Plan {
    id: String,
    lineage: String,
    /// O destino N, de partida, e o M, novo.
    from: u32,
    to: u32,
    /// As senhas, só com "Guardar a senha" ligado.
    new_key: Option<String>,
    old_key: Option<String>,
    revision: i64,
    mirrors: Vec<PlanMirror>,
    undoing: bool,
}

#[derive(Clone, Serialize, Deserialize)]
struct PlanMirror {
    folder: PathBuf,
    raiz: String,
    written: bool,
}

/// O que o nome do destino M de um espelho guarda, para o plano.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Own {
    /// A cópia em preparo deste plano.
    Ours,
    Absent,
    /// Outra coisa, autenticada ou não.
    Other,
    /// Não pôde ser lido agora (preso, ainda chegando): não prova nada.
    Unreadable,
}

impl Plan {
    fn target(&self, mirror: &PlanMirror) -> PathBuf {
        mirror.folder.join(destination_name(&mirror.raiz, self.to))
    }

    /// Se o arquivo em `path` é a cópia em preparo deste plano: abre com a
    /// senha nova, é do destino M e tem `em_preparo` igual ao plano.
    fn own(&self, path: &Path, new_key: &str) -> Own {
        match sharedfolder::read_any(path, new_key) {
            Ok(Some(Found::Copy(copy)))
                if copy.header.em_preparo == self.id
                    && copy.header.destino == self.to
                    && copy.header.lineage == self.lineage =>
            {
                Own::Ours
            }
            Ok(None) => Own::Absent,
            Ok(Some(_)) => Own::Other,
            // Abrir, travar ou ler que falhou não prova nada; um arquivo curto
            // demais para ter cabeçalho é outro arquivo.
            Err(error)
                if error.chain().any(|c| {
                    c.downcast_ref::<std::io::Error>()
                        .is_some_and(|e| e.kind() != std::io::ErrorKind::UnexpectedEof)
                }) =>
            {
                Own::Unreadable
            }
            Err(_) => Own::Other,
        }
    }

    /// Se as pastas de `cfg` são as do plano (a ordem não conta).
    fn same_folders(&self, cfg: &IntranetConfig) -> bool {
        let mut planned: Vec<PathBuf> = self.mirrors.iter().map(|m| m.folder.clone()).collect();
        let mut now: Vec<PathBuf> = cfg
            .folder_paths()
            .iter()
            .filter_map(|p| p.parent().map(Path::to_path_buf))
            .collect();
        planned.sort();
        planned.dedup();
        now.sort();
        now.dedup();
        planned == now
    }
}

#[cfg(test)]
use hooks::hit;
#[cfg(not(test))]
fn hit(_: &str) -> Result<()> {
    Ok(())
}

impl Store {
    /// Troca a senha da pasta para `nova`, até o ponto sem volta: uma troca
    /// normal primeiro, depois o plano (passo 1) e as cópias em preparo
    /// (passo 2).
    pub fn rotate_folder_password(
        &mut self,
        cfg: &IntranetConfig,
        key: &str,
        nova: &str,
        reporter: &Reporter,
    ) -> Result<RotationOutcome> {
        let (_, notes) = self.begin_folder_rotation(cfg, key, nova, reporter)?;
        let cfg = self.load_intranet_config()?;
        match self.resume_folder_rotation(&cfg, key, None, reporter)? {
            Some(RotationOutcome::Preparada { destino, .. }) => {
                Ok(RotationOutcome::Preparada { destino, notes })
            }
            Some(undone) => Ok(undone),
            None => bail!("A troca de senha da pasta foi interrompida; peça de novo."),
        }
    }

    /// O passo 1: confere o que a troca exige, escolhe o número do destino
    /// novo (RF17) e grava o plano. Devolve o número e as notas do cartão.
    pub(crate) fn begin_folder_rotation(
        &mut self,
        cfg: &IntranetConfig,
        key: &str,
        nova: &str,
        reporter: &Reporter,
    ) -> Result<(u32, Vec<String>)> {
        self.refuse_in_consult()?;
        ensure!(
            self.folder_role != crate::formatfloor::FolderRole::Phone,
            "A senha da pasta só pode ser trocada num computador."
        );
        ensure!(nova != key, SAME);
        sharedfolder::validate_password(nova)?;
        let report = self.sync_with_folders(cfg, key, false, reporter)?;
        ensure!(
            self.read_plan()?.is_none(),
            "Uma troca de senha da pasta já está em andamento neste computador; sincronize para que ela continue."
        );
        ensure!(
            report.unreachable.is_empty() && report.unwritten.is_empty(),
            MIRRORS
        );
        let cfg = self.load_intranet_config()?;
        let from = self.floor(&cfg.folder_lineage)?.destino;
        ensure!(
            from >= PRIMEIRO_DESTINO,
            "A pasta ainda não foi atualizada para esta versão do Ponte; sincronize de novo antes de trocar a senha."
        );
        let mut highest = from;
        let mut notes = Vec::new();
        let mut mirrors = Vec::new();
        for path in cfg.folder_paths() {
            let folder = path.parent().context(MIRRORS)?.to_path_buf();
            let raiz = sharedfolder::raiz(&path, key);
            let conflicts =
                crate::folder_health::conflict_copy_names(&folder.join(format!("{raiz}.ponte")));
            ensure!(
                conflicts.is_empty(),
                "A pasta tem cópias em conflito da nuvem ({}); junte o que for preciso e apague-as antes de trocar a senha.",
                conflicts.join(", ")
            );
            for name in names_in(&folder)? {
                match destination_of(&raiz, &name) {
                    NomeDeDestino::ForaDoNumero => notes.push(format!(
                        "O arquivo {name} não é um arquivo que o Ponte use nesta pasta e não foi usado nem contado na troca de senha."
                    )),
                    NomeDeDestino::Destino(k) if k > from.saturating_add(CEILING) => {
                        notes.push(format!(
                            "O arquivo {name} diz ser de um destino muito acima do atual e não foi usado; ele ficou fora da troca de senha."
                        ))
                    }
                    NomeDeDestino::Destino(k) => highest = highest.max(k),
                    NomeDeDestino::Outro => {}
                }
            }
            // O passo 2 parte da cópia do destino atual: sem ela, nada começa.
            let source = folder.join(destination_name(&raiz, from));
            ensure!(
                matches!(sharedfolder::read(&source, key), Ok(Some(c))
                    if c.header.lineage == cfg.folder_lineage
                        && c.header.destino == from
                        && c.header.em_preparo.is_empty()),
                "{} não pôde ser lido; sincronize de novo antes de trocar a senha.",
                source.display()
            );
            // A mesma pasta e raiz duas vezes na lista: um espelho só.
            let mirror = PlanMirror {
                folder,
                raiz,
                written: false,
            };
            if !mirrors.iter().any(|m: &PlanMirror| {
                m.folder == mirror.folder && m.raiz.eq_ignore_ascii_case(&mirror.raiz)
            }) {
                mirrors.push(mirror);
            }
        }
        let to = highest + 1;
        ensure!(
            to <= LAST_DESTINATION,
            "A pasta chegou ao maior número de arquivo possível; a senha não pode ser trocada."
        );
        let remember = cfg.remember_folder_key;
        let plan = Plan {
            id: uuid::Uuid::new_v4().simple().to_string(),
            lineage: cfg.folder_lineage.clone(),
            from,
            to,
            new_key: remember.then(|| nova.to_owned()),
            old_key: remember.then(|| key.to_owned()),
            revision: cfg.synced_revision,
            mirrors,
            undoing: false,
        };
        self.write_plan(&plan)?;
        self.rotation_key = Some(nova.to_owned());
        hit("plano")?;
        Ok((to, notes))
    }

    /// Retoma o plano gravado (`None` quando não há plano): confere os
    /// espelhos, grava as cópias em preparo que faltam, ou termina o
    /// desfazer. `typed`: a senha nova digitada de novo, que só vale se abrir
    /// toda cópia que diz ser deste plano.
    pub fn resume_folder_rotation(
        &mut self,
        cfg: &IntranetConfig,
        key: &str,
        typed: Option<&str>,
        reporter: &Reporter,
    ) -> Result<Option<RotationOutcome>> {
        self.refuse_in_consult()?;
        let mut plan = match self.read_plan() {
            Ok(Some(plan)) => plan,
            Ok(None) => return Ok(None),
            Err(error) if error.is::<DamagedPlan>() => {
                self.drop_plan()?;
                return Ok(Some(RotationOutcome::Desfeita {
                    message: DAMAGED.to_owned(),
                }));
            }
            Err(error) => return Err(error),
        };
        // "Guardar a senha" desligado no meio: as senhas saem do plano (V5).
        if !cfg.remember_folder_key && (plan.new_key.is_some() || plan.old_key.is_some()) {
            if let Some(new_key) = plan.new_key.take() {
                self.rotation_key.get_or_insert(new_key);
            }
            plan.old_key = None;
            self.write_plan(&plan)?;
        }
        if let Some(typed) = typed {
            let marked: Vec<PathBuf> = plan
                .mirrors
                .iter()
                .map(|m| plan.target(m))
                .filter(|p| sharedfolder::read_hint(p).is_some_and(|h| h.em_preparo == plan.id))
                .collect();
            let owns: Vec<Own> = marked.iter().map(|p| plan.own(p, typed)).collect();
            if let Some(at) = owns.iter().position(|o| *o == Own::Unreadable) {
                bail!("{} {RETRY}", marked[at].display());
            }
            ensure!(
                owns.iter().all(|o| *o == Own::Ours),
                "A senha digitada não abre as cópias que esta troca de senha já gravou na pasta. Digite a senha nova escolhida para ela, ou desista da troca."
            );
            self.rotation_key = Some(typed.to_owned());
        }
        let new_key = plan.new_key.clone().or_else(|| self.rotation_key.clone());
        let moved =
            self.load_intranet_config()?.folder_lineage != plan.lineage || !plan.same_folders(cfg);
        if plan.undoing || moved {
            let undone = self.undo(&mut plan, new_key.as_deref())?;
            return Ok(Some(if moved {
                RotationOutcome::Desfeita {
                    message: MOVED.to_owned(),
                }
            } else {
                undone
            }));
        }
        let new_key = new_key.ok_or(AsksNewPassword)?;
        reporter.step("Preparando a troca de senha da pasta…");
        let mut owned: Vec<Own> = plan
            .mirrors
            .iter()
            .map(|m| plan.own(&plan.target(m), &new_key))
            .collect();
        if let Some(at) = owned.iter().position(|o| *o == Own::Unreadable) {
            bail!("{} {RETRY}", plan.target(&plan.mirrors[at]).display());
        }
        for at in 0..plan.mirrors.len() {
            if self.foreign_in(&plan, &owned)? {
                return self.undo(&mut plan, Some(&new_key)).map(Some);
            }
            if owned[at] == Own::Absent {
                hit("antes-de-gravar")?;
                owned[at] = self.prepare(cfg, key, &plan, at, &new_key)?;
                if owned[at] == Own::Unreadable {
                    bail!("{} {RETRY}", plan.target(&plan.mirrors[at]).display());
                }
                hit("escrita")?;
            }
            if owned[at] != Own::Ours {
                return self.undo(&mut plan, Some(&new_key)).map(Some);
            }
            if !plan.mirrors[at].written {
                plan.mirrors[at].written = true;
                self.write_plan(&plan)?;
                hit("gravada")?;
            }
        }
        if self.foreign_in(&plan, &owned)? {
            return self.undo(&mut plan, Some(&new_key)).map(Some);
        }
        Ok(Some(RotationOutcome::Preparada {
            destino: plan.to,
            notes: Vec::new(),
        }))
    }

    /// "Desistir da troca": o plano sai sem a senha nova, e as cópias em
    /// preparo que restarem ficam para o cartão (nunca adotadas).
    pub fn give_up_folder_rotation(&mut self) -> Result<()> {
        self.refuse_in_consult()?;
        self.drop_plan()
    }

    /// Antes de uma troca pela pasta: retoma o plano, se houver. Só a falta
    /// da senha nova para a troca (a fila fica); o resto vira aviso.
    pub(crate) fn rotation_before_exchange(
        &mut self,
        cfg: &IntranetConfig,
        key: &str,
        reporter: &Reporter,
    ) -> Result<Vec<String>> {
        if self.consulta.is_some()
            || self.transport_off
            || cfg.mode != IntranetMode::SharedFolder
            || key.is_empty()
            || self.folder_role == crate::formatfloor::FolderRole::Phone
        {
            return Ok(Vec::new());
        }
        match self.resume_folder_rotation(cfg, key, None, reporter) {
            Ok(Some(RotationOutcome::Desfeita { message })) => Ok(vec![message]),
            Ok(_) => Ok(Vec::new()),
            Err(error) if error.is::<AsksNewPassword>() => Err(error),
            Err(error) => Ok(vec![format!(
                "A troca de senha da pasta não pôde continuar agora; a próxima sincronização tenta de novo. {error}"
            )]),
        }
    }

    /// O passo 2 num espelho: a cópia do destino N, selada de novo com a
    /// senha nova no destino M, em preparo, num nome livre, e relida.
    /// Devolve o que o nome guarda depois (outro: ocupado por outro).
    fn prepare(
        &self,
        cfg: &IntranetConfig,
        key: &str,
        plan: &Plan,
        at: usize,
        new_key: &str,
    ) -> Result<Own> {
        let mirror = &plan.mirrors[at];
        let source = mirror
            .folder
            .join(destination_name(&mirror.raiz, plan.from));
        // P4p2: esta cópia é um retrato do -g<N> na hora do preparo; a
        // finalização (passo 4) a refaz a partir do acervo e do -g<N> atual.
        let copy = sharedfolder::read(&source, key)?
            .filter(|c| {
                c.header.lineage == plan.lineage
                    && c.header.destino == plan.from
                    && c.header.em_preparo.is_empty()
            })
            .with_context(|| {
                format!(
                    "{} não pôde ser lido para preparar a troca de senha.",
                    source.display()
                )
            })?;
        let target = plan.target(mirror);
        let request = sharedfolder::WriteRequest {
            lineage: &plan.lineage,
            revision: copy.header.revision.max(plan.revision),
            writer: &cfg.folder_writer,
            writer_name: cfg.member_name.trim(),
            schema_version: crate::storage::LIBRARY_SCHEMA,
        };
        match sharedfolder::write_prepared(
            &target,
            new_key,
            &request,
            (&copy.payload, &copy.blobs),
            (plan.to, &plan.id),
        ) {
            Ok(_) => {}
            Err(error) if error.is::<sharedfolder::ChangedMeanwhile>() => {
                return Ok(plan.own(&target, new_key))
            }
            Err(error) => return Err(error),
        }
        let own = plan.own(&target, new_key);
        ensure!(
            own == Own::Ours,
            "A cópia gravada em {} não confere; sincronize de novo.",
            target.display()
        );
        Ok(own)
    }

    /// Se a pasta mostra outra troca: em qualquer espelho, um `-g<k>` com
    /// k ≥ M que não é do plano, ou uma cópia em conflito de um deles (V2);
    /// ou o piso deste aparelho subiu acima de N por outra via. Só o nome do
    /// destino M é aberto, uma vez por retomada (`owned`); acima do teto,
    /// nada conta (V7).
    fn foreign_in(&self, plan: &Plan, owned: &[Own]) -> Result<bool> {
        if self.floor(&plan.lineage)?.destino > plan.from {
            return Ok(true);
        }
        let ceiling = plan.from.saturating_add(CEILING);
        for (mirror, own) in plan.mirrors.iter().zip(owned) {
            for name in names_in(&mirror.folder)? {
                let foreign = match destination_of(&mirror.raiz, &name) {
                    NomeDeDestino::Destino(k) if k == plan.to => match own {
                        Own::Ours => false,
                        Own::Unreadable => bail!("{name} {RETRY}"),
                        Own::Absent | Own::Other => true,
                    },
                    NomeDeDestino::Destino(k) => k > plan.to && k <= ceiling,
                    _ => conflict_destination(&mirror.raiz, &name)
                        .is_some_and(|k| k >= plan.to && k <= ceiling),
                };
                if foreign {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    /// Desfaz o plano (V6): grava "desfazendo" antes de tocar a pasta; com a
    /// senha nova, apaga só as cópias que provam ser dele, com o cabeçalho
    /// conferido de novo logo antes; o plano sai quando nenhuma resta num
    /// espelho alcançável, nem uma que não pôde ser lida. Sem a senha nova,
    /// nada é apagado.
    fn undo(&mut self, plan: &mut Plan, new_key: Option<&str>) -> Result<RotationOutcome> {
        if !plan.undoing {
            plan.undoing = true;
            self.write_plan(plan)?;
            hit("desfazendo")?;
        }
        if let Some(new_key) = new_key {
            let mut left = false;
            for mirror in &plan.mirrors {
                let target = plan.target(mirror);
                match plan.own(&target, new_key) {
                    Own::Ours => {}
                    Own::Unreadable => {
                        left = true;
                        continue;
                    }
                    Own::Absent | Own::Other => continue,
                }
                let Ok(Some(seen)) = sharedfolder::header_line(&target) else {
                    left = true;
                    continue;
                };
                hit("antes-de-apagar")?;
                if sharedfolder::header_line(&target).ok().flatten().as_ref() == Some(&seen) {
                    std::fs::remove_file(&target).with_context(|| {
                        format!("Não foi possível apagar {}.", target.display())
                    })?;
                    hit("apagada")?;
                } else {
                    left |= matches!(plan.own(&target, new_key), Own::Ours | Own::Unreadable);
                }
            }
            ensure!(
                !left,
                "A troca de senha desfeita ainda tem uma cópia na pasta; sincronize de novo."
            );
        }
        self.drop_plan()?;
        Ok(RotationOutcome::Desfeita {
            message: UNDONE.to_owned(),
        })
    }

    fn plan_table(&self) -> Result<bool> {
        Ok(self
            .conn
            .query_row(
                "SELECT 1 FROM main.sqlite_master WHERE type='table' AND name='rotation_plan'",
                [],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
    }

    fn read_plan(&self) -> Result<Option<Plan>> {
        if !self.plan_table()? {
            return Ok(None);
        }
        let sealed: Option<Vec<u8>> = self
            .conn
            .query_row("SELECT payload FROM rotation_plan WHERE id=1", [], |r| {
                r.get(0)
            })
            .optional()?;
        sealed
            .map(|bytes| {
                crate::protection::unseal(&bytes)
                    .ok()
                    .and_then(|plain| serde_json::from_slice(&plain).ok())
                    .ok_or_else(|| anyhow::Error::new(DamagedPlan))
            })
            .transpose()
    }

    fn write_plan(&self, plan: &Plan) -> Result<()> {
        let sealed = crate::protection::seal(&serde_json::to_vec(plan)?)?;
        self.conn.execute_batch(ROTATION_PLAN_SQL)?;
        self.conn.execute(
            "INSERT OR REPLACE INTO rotation_plan(id,payload) VALUES(1,?1)",
            [sealed],
        )?;
        Ok(())
    }

    /// Tira o plano, legível ou não; nenhum arquivo é tocado.
    fn drop_plan(&mut self) -> Result<()> {
        if self.plan_table()? {
            self.conn.execute("DELETE FROM rotation_plan", [])?;
        }
        self.rotation_key = None;
        Ok(())
    }
}

/// Os nomes de uma pasta; uma que não se lista é espelho fora (V8).
fn names_in(folder: &Path) -> Result<Vec<String>> {
    std::fs::read_dir(folder)
        .and_then(|entries| {
            entries
                .map(|e| e.map(|e| e.file_name().to_string_lossy().into_owned()))
                .collect()
        })
        .map_err(|_| anyhow!(MIRRORS))
}

/// Pontos de falha e de pausa da troca de senha, só nos testes.
#[cfg(test)]
pub(crate) mod hooks {
    use std::cell::RefCell;
    type Hook = Box<dyn FnOnce() -> anyhow::Result<()>>;
    thread_local! {
        static AT: RefCell<Vec<(&'static str, Hook)>> = RefCell::new(Vec::new());
    }

    /// Roda `hook` uma vez, na próxima passagem por `label`.
    pub(crate) fn at(label: &'static str, hook: impl FnOnce() -> anyhow::Result<()> + 'static) {
        AT.with(|a| a.borrow_mut().push((label, Box::new(hook))));
    }

    /// Os testes da P4p1 param no destino em preparo (ainda não feito).
    pub(crate) fn hold_before_commit() {}

    /// O relógio da troca adiantado em `days` dias (ainda não feito).
    pub(crate) fn days_ahead(_days: i64) {}

    pub(super) fn hit(label: &str) -> anyhow::Result<()> {
        let hook = AT.with(|a| {
            let mut a = a.borrow_mut();
            let at = a.iter().position(|(l, _)| *l == label)?;
            Some(a.remove(at).1)
        });
        hook.map_or(Ok(()), |hook| hook())
    }
}
