//! A troca de senha da pasta compartilhada, no computador (etapas P4p1 e
//! P4p2 do desenho do fechamento, §7.2; RF11, RF16, RF17, RF18).
//!
//! A senha nova grava um destino novo `<raiz>-g<M>.ponte`, nunca por cima do
//! destino atual N: um escritor com a senha antiga grava no nome que conhece
//! e não alcança o novo. O plano, gravado no acervo (selado) antes de tocar a
//! pasta, é retomado a cada sincronização:
//! 1. o número M, acima de todo `-g<k>` de qualquer espelho (RF17);
//! 2. em cada espelho, o `-g<M>` em preparo (`em_preparo` = o plano),
//!    selado com a senha nova, num nome livre, relido autenticado.
//!
//! Antes do ponto sem volta, um `-g<k>` com k ≥ M que não é do plano, uma
//! cópia em conflito de um deles ou um piso que subiu desfazem o plano. O
//! desfazer é retomável e só apaga cópias que provam ser do plano.
//! 3. o ponto sem volta (a fase, fora do selo): o piso sobe para M, a guarda
//!    e a configuração passam à senha nova, e a que sai fica como "senha da
//!    última sincronização";
//! 4. e 5. uma troca pela pasta com a senha nova refaz o `-g<M>` do acervo e
//!    dos nomes anteriores lidos com a senha que sai, finalizado, e põe os
//!    marcadores selados com a senha nova; um nome que mudou no intervalo é
//!    lido e juntado, e o marcador tenta de novo;
//! 6. o plano sai.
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
/// A fase fica fora do selo: um plano que passou do ponto sem volta nunca é
/// descartado por não se ler agora.
pub(crate) const ROTATION_PLAN_SQL: &str = "CREATE TABLE IF NOT EXISTS rotation_plan(id INTEGER PRIMARY KEY CHECK(id=1), payload BLOB NOT NULL, phase TEXT NOT NULL DEFAULT '');";
/// O registro das cópias guardadas à parte (P4s, RF22): a senha que abre
/// cada uma, selada como o resto do acervo; nula com "Guardar a senha"
/// desligado (V5). Nunca vai no retrato, na cópia portátil nem nas
/// exportações.
/// `tried`: as impressões (seladas) das senhas já tentadas sem abrir, na
/// versão `seen` (tamanho e data) do arquivo; `missing_since`: a primeira
/// listagem que não o achou.
pub(crate) const ASIDE_COPIES_SQL: &str = "CREATE TABLE IF NOT EXISTS aside_copies(path TEXT PRIMARY KEY, reason TEXT NOT NULL, created_at TEXT NOT NULL, password BLOB, tried BLOB, seen TEXT, missing_since TEXT);";
/// A senha anterior fica pelo menos isto depois da troca concluída (D1):
/// uma gravação antiga que chega nesse tempo ainda é reconhecida.
const PREVIOUS_DAYS: i64 = 14;
/// Uma linha sai só com o arquivo ausente em duas listagens com isto entre
/// elas.
const MISSING_MINUTES: i64 = 10;
/// A fase de um plano que passou do ponto sem volta.
const COMMITTED: &str = "sem-volta";

const SAME: &str = "A senha nova é igual à atual. Escolha uma senha que esta pasta nunca usou.";
const MIRRORS: &str = "Conecte todos os espelhos da pasta para trocar a senha.";
const UNDONE: &str = "Outro aparelho começou a trocar a senha da pasta ao mesmo tempo. Esta troca foi desfeita e a senha continua a anterior; nada se perdeu. Se a troca do outro aparelho terminar, digite aqui a senha nova definida lá; senão, peça a troca de novo em alguns minutos.";
const MOVED: &str = "As pastas configuradas mudaram depois que a troca de senha começou. A troca foi desfeita e a senha continua a anterior; peça a troca de novo se ainda quiser.";
const DAMAGED: &str = "O plano da troca de senha da pasta não pôde ser lido e foi descartado; a senha continua a anterior. Uma cópia em preparo que ele tenha gravado fica na pasta e não é usada.";
const RETRY: &str = "não pôde ser lido agora; a próxima sincronização tenta de novo.";
pub(crate) const ASK_NEW: &str =
    "Uma troca de senha da pasta ficou pela metade. Digite a senha nova escolhida para ela.";
const KEPT: &str = "O plano da troca de senha da pasta não pôde ser lido agora. A troca já passou do ponto sem volta e continua quando ele puder ser lido; nada foi descartado.";
const NOT_DONE: &str = "A troca de senha da pasta ainda não terminou: um arquivo da pasta mudou durante ela. A próxima sincronização continua de onde parou.";
const CLOUD: &str = "Também pode ser que a nuvem ainda não tenha terminado de sincronizar esta pasta: espere e tente de novo antes de mudar a senha.";
/// O aviso de um `-g<k>` recusado pela regra do V1 (§1.2).
pub(crate) const V1_CARD: &str = "abre com a senha que este computador já usava, mas diz ser de uma troca de senha que este computador não recebeu, e não foi usado. Se a senha da pasta foi trocada em outro aparelho, digite a nova em Ajustes ▸ Equipe e sincronização. Se a senha da pasta voltou a uma senha usada antes, troque-a de novo, por uma que a pasta nunca usou.";
pub(crate) const TWO_ROTATIONS: &str = "Duas trocas de senha foram feitas ao mesmo tempo, em aparelhos que não se viam, e a pasta ficou com a senha definida no outro aparelho. Digite neste computador a senha definida lá; o trabalho deste computador entra a partir da cópia de segurança dele.";
pub(crate) const OLD_COPY: &str = "Um aparelho gravou na pasta com a senha antiga depois da troca.";
pub(crate) const ASK_OLD: &str = "Outro aparelho gravou na pasta com a senha anterior durante a troca. Digite a senha anterior para que esse trabalho entre.";
pub(crate) const ASK_GUARD: &str = "A cópia de segurança deste computador foi gravada com a senha anterior da pasta. Digite essa senha para que o trabalho dela entre.";
pub(crate) const ASK_TWICE: &str = "Nenhuma cópia desta troca de senha na pasta confere a senha digitada. Digite a senha nova escolhida para ela duas vezes.";

/// O texto da tela de troca de senha (§7.2): o que a troca faz e o que não.
pub const SCREEN_TEXT: &[&str] = &[
    "Use uma senha que esta pasta nunca usou.",
    "Trocar a senha impede que um aparelho com a senha antiga leia o que for gravado daqui em diante. Para impedir que ele altere ou apague os arquivos da pasta, retire o acesso dele à pasta no Google Drive.",
    "Todos os espelhos da pasta precisam estar conectados. Depois, digite a senha nova em cada aparelho.",
];

/// Uma cópia em preparo há mais que isto: a troca de outro aparelho parou.
const FORGOTTEN_DAYS: i64 = 3;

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

/// O que a troca de senha guarda só nesta sessão, nunca gravado.
#[derive(Default)]
pub(crate) struct Session {
    /// A senha nova de um plano em curso (com "Guardar a senha" desligado,
    /// o plano não a guarda).
    pub(crate) new_key: Option<String>,
    /// A senha que saiu, com "Guardar a senha" desligado (V5).
    pub(crate) previous_key: Option<String>,
    /// A finalização em curso (passos 4 e 5): a troca pela pasta adota a
    /// cópia em preparo deste plano e lê os nomes anteriores com `old_key`.
    pub(crate) finishing: Option<Finishing>,
    /// A senha nova de uma troca que passou do ponto sem volta nesta
    /// sessão, para a janela.
    pub(crate) rotated_to: Option<String>,
    /// A senha nova digitada duas vezes na janela.
    pub(crate) typed_twice: Option<String>,
    /// A senha anterior digitada para a finalização (passo 5).
    typed_old: Option<String>,
    /// O plano em que a pessoa escolheu "Continuar sem ela".
    without_old: Option<String>,
    /// No celular, "Continuar sem ela" nesta troca: o pendente selado com
    /// uma senha anterior que não veio fica à parte, sem ser lido (P4q, V5).
    pub(crate) phone_without_old: bool,
    /// No celular, uma senha anterior digitada quando pedida: tentada ao
    /// lado da última sincronizada, nunca no lugar dela.
    pub(crate) phone_typed_old: Option<String>,
    /// No computador, "Continuar sem ela" para a guarda selada com uma
    /// senha anterior que não veio (P4s, V5): só nesta troca.
    pub(crate) guard_without_old: bool,
    /// A senha da última troca concluída nesta sessão: com "Guardar a
    /// senha" desligado, vira a anterior quando outra é digitada (V5).
    pub(crate) last_key: Option<String>,
    /// Quando a troca concluiu com `previous_key` como anterior (D1).
    pub(crate) previous_since: Option<String>,
    /// Se a varredura de tudo desta troca alcançou cada lugar (m7): só
    /// então a data da senha anterior é marcada.
    pub(crate) scanned: bool,
    /// As cópias de espelho de outro aparelho que não abriram: por
    /// caminho, a versão (tamanho:mtime) e as senhas já tentadas nela.
    pub(crate) foreign_tried:
        std::cell::RefCell<std::collections::BTreeMap<String, (String, Vec<String>)>>,
}

/// Uma linha do registro das cópias guardadas à parte.
struct AsideRow {
    has_password: bool,
    tried: Vec<String>,
    seen: String,
    missing_since: String,
}

/// A guarda deste computador só abre com uma senha anterior que não está
/// guardada nem na sessão (P4s, V5).
#[derive(Debug)]
pub(crate) struct AsksGuardPassword;

impl std::fmt::Display for AsksGuardPassword {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(ASK_GUARD)
    }
}

impl std::error::Error for AsksGuardPassword {}

#[derive(Clone)]
pub(crate) struct Finishing {
    pub(crate) plan: String,
    pub(crate) old_key: Option<String>,
    /// A raiz de cada espelho, a do plano (nunca recalculada com a senha
    /// nova a partir do nome configurado).
    pub(crate) raizes: Vec<(PathBuf, String)>,
    /// "Continuar sem ela": um nome anterior que não abre fica à parte.
    pub(crate) without_old: bool,
}

/// A finalização precisa da senha que sai para um nome anterior que não
/// abre com a nova.
#[derive(Debug)]
pub(crate) struct AsksOldPassword;

impl std::fmt::Display for AsksOldPassword {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(ASK_OLD)
    }
}

impl std::error::Error for AsksOldPassword {}

/// O celular encontrou um marcador no arquivo escolhido (P4q): a pessoa
/// escolhe `points_to`, digitando antes a senha nova quando o marcador não
/// abre com a deste aparelho.
#[derive(Debug)]
pub struct PickFile {
    pub points_to: String,
    pub new_password: bool,
    message: String,
}

impl std::fmt::Display for PickFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for PickFile {}

impl PickFile {
    pub(crate) fn new(points_to: String, new_password: bool, message: String) -> Self {
        Self {
            points_to,
            new_password,
            message,
        }
    }
}

/// A mensagem de uma troca em preparo noutro aparelho (V6); depois de 3 dias
/// (a data do cabeçalho em claro), a saída. O celular, que escolhe o arquivo,
/// ouve também que precisa escolher de novo o anterior.
pub(crate) fn in_progress(written_at: &str, phone: bool) -> String {
    match forgotten_since(written_at) {
        Some(date) => format!(
            "Uma troca de senha começou em {date} em outro aparelho e não terminou. Se aquele aparelho não voltar, digite de novo a senha anterior em Ajustes ▸ Equipe e sincronização: a pasta continua com ela.{}",
            if phone { " No celular, escolha também de novo em Ajustes o arquivo que este aparelho usava antes." } else { "" }
        ),
        None => "Uma troca de senha está em andamento em outro aparelho; tente de novo em instantes.".to_owned(),
    }
}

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
    /// A prova da senha nova, sem ela (um plano de antes dela não tem).
    #[serde(default)]
    proof: Option<Proof>,
    /// Passou do ponto sem volta: guardado na fase, fora do selo.
    #[serde(skip)]
    committed: bool,
}

/// Um texto fixo selado com a senha nova: confere uma senha digitada sem
/// guardar a senha (V5), mesmo sem nenhuma cópia do plano na pasta.
#[derive(Clone, Serialize, Deserialize)]
struct Proof {
    salt: Vec<u8>,
    nonce: Vec<u8>,
    sealed: Vec<u8>,
}

const PROOF_TEXT: &[u8] = b"ponte-troca-de-senha-da-pasta";

impl Proof {
    fn new(password: &str) -> Result<Self> {
        let salt = sharedfolder::random(16)?;
        let nonce = sharedfolder::random(12)?;
        let mut sealed = PROOF_TEXT.to_vec();
        Self::key(password, &salt)?
            .seal_in_place_append_tag(Self::nonce(&nonce)?, ring::aead::Aad::empty(), &mut sealed)
            .map_err(|_| anyhow!("Não foi possível preparar a troca de senha."))?;
        Ok(Self {
            salt,
            nonce,
            sealed,
        })
    }

    fn key(password: &str, salt: &[u8]) -> Result<ring::aead::LessSafeKey> {
        let key = sharedfolder::derive_key(password, salt);
        ring::aead::UnboundKey::new(&ring::aead::AES_256_GCM, &key)
            .map(ring::aead::LessSafeKey::new)
            .map_err(|_| anyhow!("Senha de sincronização inválida."))
    }

    fn nonce(bytes: &[u8]) -> Result<ring::aead::Nonce> {
        ring::aead::Nonce::try_assume_unique_for_key(bytes)
            .map_err(|_| anyhow!("Plano da troca de senha danificado."))
    }

    fn opens(&self, password: &str) -> bool {
        let (Ok(key), Ok(nonce)) = (Self::key(password, &self.salt), Self::nonce(&self.nonce))
        else {
            return false;
        };
        let mut sealed = self.sealed.clone();
        key.open_in_place(nonce, ring::aead::Aad::empty(), &mut sealed)
            .is_ok_and(|plain| plain == PROOF_TEXT)
    }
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
                if (copy.header.em_preparo == self.id
                    || (self.committed && copy.header.em_preparo.is_empty()))
                    && copy.header.destino == self.to
                    && copy.header.lineage == self.lineage =>
            {
                Own::Ours
            }
            Ok(None) => Own::Absent,
            Ok(Some(_)) => Own::Other,
            // Abrir, travar ou ler que falhou não prova nada; um arquivo curto
            // demais para ter cabeçalho é outro arquivo.
            Err(error) if transient(&error) => Own::Unreadable,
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
pub(crate) use hooks::hit;
#[cfg(test)]
use hooks::{clock_days, held as hooks_held};
#[cfg(not(test))]
pub(crate) fn hit(_: &str) -> Result<()> {
    Ok(())
}
#[cfg(not(test))]
fn hooks_held() -> bool {
    false
}
#[cfg(not(test))]
fn clock_days() -> i64 {
    0
}

impl Store {
    /// As cópias guardadas à parte do registro (P4s): o caminho e se a
    /// linha tem senha. A senha nunca sai daqui.
    pub fn aside_copy_paths(&self) -> Result<Vec<(String, bool)>> {
        if !self.has_table("aside_copies")? {
            return Ok(Vec::new());
        }
        let mut statement = self
            .conn
            .prepare("SELECT path, password IS NOT NULL FROM aside_copies ORDER BY path")?;
        let rows = statement
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    /// A senha do registro da cópia em `path` (só os testes a leem, até E5).
    #[cfg(test)]
    pub(crate) fn aside_copy_password(&self, path: &Path) -> Result<Option<String>> {
        let sealed: Option<Vec<u8>> = self
            .conn
            .query_row(
                "SELECT password FROM aside_copies WHERE path=?1",
                [path.display().to_string()],
                |r| r.get(0),
            )
            .optional()?
            .flatten();
        sealed
            .map(|s| Ok(String::from_utf8(crate::protection::unseal(&s)?)?))
            .transpose()
    }

    /// O registro, pelo caminho.
    fn aside_rows(&self) -> Result<std::collections::BTreeMap<String, AsideRow>> {
        if !self.has_table("aside_copies")? {
            return Ok(Default::default());
        }
        let mut statement = self.conn.prepare(
            "SELECT path, password IS NOT NULL, tried, coalesce(seen,''), coalesce(missing_since,'') FROM aside_copies",
        )?;
        let rows = statement
            .query_map([], |r| {
                let tried: Option<Vec<u8>> = r.get(2)?;
                Ok((
                    r.get::<_, String>(0)?,
                    AsideRow {
                        has_password: r.get(1)?,
                        tried: tried
                            .and_then(|t| crate::protection::unseal(&t).ok())
                            .map(|t| {
                                String::from_utf8_lossy(&t)
                                    .split(',')
                                    .map(str::to_owned)
                                    .collect()
                            })
                            .unwrap_or_default(),
                        seen: r.get(3)?,
                        missing_since: r.get(4)?,
                    },
                ))
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    /// Registra as cópias guardadas à parte deste aparelho: as que esta
    /// troca guardou (`kept`) e as da família da guarda; com `scan_all` (o
    /// passo 3 e a primeira troca com uma senha anterior recém-conhecida,
    /// m7), também as `-divergente-` das pastas que abrem com uma de `keys`.
    /// A senha que abre cada uma vai selada, só com "Guardar a senha" ligado
    /// (V5; no celular a linha fica sem senha, limite aceito na 0.54, D2).
    /// Uma linha sem senha é tentada de novo uma vez por senha e por versão
    /// do arquivo. A linha sai só com o arquivo ausente em duas listagens
    /// com 10 minutos entre elas, num lugar alcançável. Devolve as notas e
    /// se tudo foi conferido.
    pub(crate) fn register_aside_copies(
        &self,
        cfg: &IntranetConfig,
        current: &str,
        keys: &[String],
        scan_all: bool,
        kept: &[PathBuf],
    ) -> Result<(Vec<String>, bool)> {
        self.conn.execute_batch(ASIDE_COPIES_SQL)?;
        let remember = cfg.remember_folder_key;
        let phone = self.folder_role == crate::formatfloor::FolderRole::Phone;
        let (mut notes, mut whole) = (Vec::new(), true);
        let rows = self.aside_rows()?;
        let mut listed: std::collections::BTreeMap<PathBuf, Option<Vec<String>>> =
            Default::default();
        let mut list = |dir: &Path| {
            listed
                .entry(dir.to_path_buf())
                .or_insert_with(|| names_in(dir).ok())
                .clone()
        };
        let aside = |n: &String| n.contains("-divergente-") && n.ends_with(".ponte");
        let mut found: Vec<(PathBuf, bool)> = kept.iter().map(|p| (p.clone(), true)).collect();
        let mut dirs: Vec<(PathBuf, String)> = Vec::new();
        if let Some(guard) = self.guard_copy_path() {
            let stem = guard.file_name().unwrap_or_default().to_string_lossy();
            let prefix = format!("{}-divergente-", stem.trim_end_matches(".ponte"));
            dirs.extend(guard.parent().map(|d| (d.to_path_buf(), prefix)));
        }
        if scan_all {
            dirs.extend(
                cfg.folder_paths()
                    .iter()
                    .filter_map(|p| p.parent().map(|d| (d.to_path_buf(), String::new()))),
            );
        }
        for (dir, prefix) in dirs {
            let Some(names) = list(&dir) else {
                whole = false;
                continue;
            };
            let own = phone || !prefix.is_empty();
            found.extend(
                names
                    .into_iter()
                    .filter(|n| aside(n) && n.starts_with(&prefix))
                    .map(|n| (dir.join(n), own)),
            );
        }
        if remember {
            found.extend(
                rows.iter()
                    .filter(|(_, r)| !r.has_password)
                    .map(|(p, _)| (PathBuf::from(p), true)),
            );
        }
        let mut done = std::collections::BTreeSet::new();
        for (path, own) in found {
            let key_of = path.display().to_string();
            let row = rows.get(&key_of);
            if !done.insert(key_of.clone()) || row.is_some_and(|r| r.has_password || !remember) {
                continue;
            }
            let Some(seen) = signature(&path) else {
                continue;
            };
            let mut tried: Vec<String> = row
                .filter(|r| r.seen == seen)
                .map(|r| r.tried.clone())
                .or_else(|| {
                    let foreign = self.rotation.foreign_tried.borrow();
                    foreign
                        .get(&key_of)
                        .filter(|(s, _)| !own && *s == seen)
                        .map(|(_, t)| t.clone())
                })
                .unwrap_or_default();
            let untried: Vec<&String> = keys
                .iter()
                .filter(|k| !tried.contains(&fingerprint(k)))
                .collect();
            if row.is_some() && untried.is_empty() {
                continue;
            }
            let (mut opened, mut failed) = (None, false);
            for key in &untried {
                #[cfg(test)]
                hooks::opened(&path);
                match sharedfolder::read_any(&path, key) {
                    Ok(Some(_)) => {
                        opened = Some(key.as_str());
                        break;
                    }
                    Err(error) if transient(&error) => failed = true,
                    _ => {}
                }
            }
            whole &= opened.is_some() || !failed;
            // Um arquivo preso agora, ou uma cópia de outro aparelho que não
            // abre: nada registrado.
            if opened.is_none() && (failed || !own) {
                if !failed {
                    tried.extend(untried.iter().map(|k| fingerprint(k)));
                    let mut foreign = self.rotation.foreign_tried.borrow_mut();
                    foreign.insert(key_of, (seen, tried));
                }
                continue;
            }
            let sealed = opened
                .filter(|_| remember)
                .map(|k| crate::protection::seal(k.as_bytes()))
                .transpose()?;
            tried.extend(untried.iter().map(|k| fingerprint(k)));
            let tried = (remember && opened.is_none())
                .then(|| crate::protection::seal(tried.join(",").as_bytes()))
                .transpose()?;
            let name = key_of.as_str();
            let reason = if name.contains("-guarda-divergente-") {
                "cópia de segurança deste aparelho"
            } else if name.contains("pendente") {
                "cópia pendente do celular"
            } else {
                "cópia da pasta"
            };
            hit("antes-do-registro")?;
            // "Guardar a senha" desligado no meio desta troca: nada selado.
            let (sealed, tried) = if remember && !self.load_intranet_config()?.remember_folder_key {
                (None, None)
            } else {
                (sealed, tried)
            };
            self.conn.execute(
                "INSERT INTO aside_copies(path,reason,created_at,password,tried,seen) VALUES(?1,?2,?3,?4,?5,?6)
                 ON CONFLICT(path) DO UPDATE SET password=excluded.password, tried=excluded.tried, seen=excluded.seen",
                rusqlite::params![key_of, reason, now_utc().to_rfc3339(), sealed, tried, seen],
            )?;
            if row.is_some() {
                continue;
            }
            let shown = path.display();
            match opened {
                Some(key) if key != current && sealed.is_some() => notes.push(format!("Uma cópia foi guardada à parte em {shown}. Ela abre com a senha que este computador guardou junto dela; não apague o acervo deste computador enquanto precisar dela. Essa senha só abre neste computador e neste usuário do Windows: um acervo restaurado em outro computador ou em outro usuário não a lê.")),
                Some(key) if key != current => notes.push(format!("Uma cópia foi guardada à parte em {shown}. Ela abre com a senha que a pasta tinha em {}; guarde essa senha.", written_on(&path))),
                None if scan_all => notes.push(format!("A cópia guardada à parte em {shown} não abre com a senha atual nem com a anterior deste aparelho; a senha dela não foi registrada.")),
                _ => {}
            }
        }
        // A linha sai só com o lugar alcançável e o arquivo ausente em duas
        // listagens com 10 minutos entre elas (V5).
        let now = now_utc();
        for (key_of, row) in &rows {
            let path = Path::new(key_of);
            let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
                continue;
            };
            let Some(names) = list(dir) else {
                continue;
            };
            let present = names.iter().any(|n| name.eq_ignore_ascii_case(n.as_str()))
                || std::fs::symlink_metadata(path).is_ok();
            let since = chrono::DateTime::parse_from_rfc3339(&row.missing_since).ok();
            let sql = if present {
                (!row.missing_since.is_empty())
                    .then_some("UPDATE aside_copies SET missing_since=NULL WHERE path=?1")
            } else if let Some(since) = since {
                (now.signed_duration_since(since) >= chrono::Duration::minutes(MISSING_MINUTES))
                    .then_some("DELETE FROM aside_copies WHERE path=?1")
            } else {
                Some("UPDATE aside_copies SET missing_since=?2 WHERE path=?1")
            };
            if let Some(sql) = sql {
                let mut statement = self.conn.prepare(sql)?;
                if sql.contains("?2") {
                    statement.execute(rusqlite::params![key_of, now.to_rfc3339()])?;
                } else {
                    statement.execute([key_of])?;
                }
            }
        }
        hit("registro")?;
        Ok((notes, whole))
    }

    /// As cópias que esta troca guardou à parte (`keep_aside`), registradas
    /// com a senha atual ou uma anterior; também quando a troca parou.
    pub(crate) fn register_kept(
        &self,
        cfg: &IntranetConfig,
        key: &str,
    ) -> Result<(Vec<String>, bool)> {
        let kept = sharedfolder::take_kept();
        if self.consulta.is_some()
            || self.transport_off
            || cfg.mode != crate::intranet::IntranetMode::SharedFolder
            || key.is_empty()
        {
            return Ok(Default::default());
        }
        let keys: Vec<String> = std::iter::once(key.to_owned())
            .chain(self.previous_folder_keys(cfg, key))
            .collect();
        self.register_aside_copies(cfg, key, &keys, false, &kept)
    }

    /// "Guardar a senha" desligado: as senhas e as tentativas do registro
    /// saem; as linhas ficam (V5).
    pub(crate) fn forget_aside_passwords(&self) -> Result<()> {
        if self.has_table("aside_copies")? {
            self.conn
                .execute("UPDATE aside_copies SET password=NULL, tried=NULL", [])?;
        }
        Ok(())
    }

    /// Se a senha anterior acaba de ser conhecida: nenhuma troca concluída
    /// com ela ainda (m7, a varredura de tudo).
    pub(crate) fn previous_is_fresh(&self, cfg: &IntranetConfig) -> Result<bool> {
        if self.rotation.previous_key.is_some() {
            return Ok(self.rotation.previous_since.is_none());
        }
        // On the phone the previous password comes with each exchange and
        // no date is kept: every exchange that has it is a first one.
        let stored = self.load_intranet_config()?;
        Ok(!cfg.folder_key_previous.is_empty() && stored.folder_key_previous_since.is_empty())
    }

    /// Descarta a "senha da última sincronização" quando nenhum arquivo
    /// local depende dela (P4s, RF22, D1): a troca terminou sem nada por
    /// gravar nem por resolver, sem troca de senha em curso, com a guarda
    /// regravada com a atual, com toda cópia à parte conferida e toda linha
    /// sem senha já tentada com ela, e 14 dias depois da primeira troca
    /// concluída com ela. A primeira troca concluída marca essa data. Nunca
    /// no celular, onde a senha anterior é do aplicativo (P4q).
    pub(crate) fn drop_previous_when_unneeded(
        &mut self,
        cfg: &IntranetConfig,
        key: &str,
        report: &crate::intranet::FolderSyncReport,
        whole: bool,
    ) -> Result<()> {
        if self.folder_role == crate::formatfloor::FolderRole::Phone {
            self.rotation.scanned = false;
            return Ok(());
        }
        let now = now_utc();
        let mut stored = self.load_intranet_config()?;
        // Sem a varredura de tudo completa, nada é marcado: a próxima troca
        // varre de novo (um espelho fora guarda cópias com a senha que sai).
        let scanned = std::mem::take(&mut self.rotation.scanned);
        if scanned && self.rotation.previous_key.is_some() && self.rotation.previous_since.is_none()
        {
            self.rotation.previous_since = Some(now.to_rfc3339());
        }
        if scanned
            && !stored.folder_key_previous.is_empty()
            && stored.folder_key_previous_since.is_empty()
        {
            stored.folder_key_previous_since = now.to_rfc3339();
            crate::intranet::write_intranet_config(&self.conn, &stored)?;
        }
        if !whole
            || self.rotation.finishing.is_some()
            || !report.unwritten.is_empty()
            || !report.preserve_failed.is_empty()
            || !report.unsettled.is_empty()
            || (self.plan_table()?
                && self
                    .conn
                    .query_row("SELECT count(*) FROM rotation_plan", [], |r| {
                        r.get::<_, i64>(0)
                    })?
                    > 0)
        {
            return Ok(());
        }
        if let Some(guard) = self.guard_copy_path().filter(|g| g.exists()) {
            if !matches!(sharedfolder::read(&guard, key), Ok(Some(_))) {
                return Ok(());
            }
        }
        let rows = self.aside_rows()?;
        let free = |previous: &str, since: &str| {
            previous != key
                && chrono::DateTime::parse_from_rfc3339(since).is_ok_and(|at| {
                    now.signed_duration_since(at) >= chrono::Duration::days(PREVIOUS_DAYS)
                })
                && (!cfg.remember_folder_key
                    || rows
                        .values()
                        .all(|r| r.has_password || r.tried.contains(&fingerprint(previous))))
        };
        let session = self.rotation.previous_key.clone().unwrap_or_default();
        if !session.is_empty()
            && free(
                &session,
                self.rotation.previous_since.as_deref().unwrap_or(""),
            )
        {
            self.rotation.previous_key = None;
            self.rotation.previous_since = None;
        }
        if !stored.folder_key_previous.is_empty()
            && free(
                &stored.folder_key_previous,
                &stored.folder_key_previous_since,
            )
        {
            stored.folder_key_previous.clear();
            stored.folder_key_previous_since.clear();
            crate::intranet::write_intranet_config(&self.conn, &stored)?;
        }
        Ok(())
    }

    fn has_table(&self, name: &str) -> Result<bool> {
        Ok(self
            .conn
            .query_row(
                "SELECT 1 FROM main.sqlite_master WHERE type='table' AND name=?1",
                [name],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
    }

    /// O celular: "Continuar sem ela" vale para a próxima troca (P4q, V5).
    pub fn phone_continue_without_previous(&mut self, on: bool) {
        self.rotation.phone_without_old = on;
    }

    /// O celular: a senha anterior digitada vale para a próxima troca.
    pub fn phone_typed_previous(&mut self, typed: &str) {
        self.rotation.phone_typed_old = (!typed.is_empty()).then(|| typed.to_owned());
    }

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
            Some(RotationOutcome::Concluida {
                destino,
                notes: more,
            }) => Ok(RotationOutcome::Concluida {
                destino,
                notes: [notes, more].concat(),
            }),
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
            proof: Some(Proof::new(nova)?),
            committed: false,
        };
        self.write_plan(&plan)?;
        self.rotation.new_key = Some(nova.to_owned());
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
        hit("retomada")?;
        let mut plan = match self.read_plan() {
            Ok(Some(plan)) => plan,
            Ok(None) => return Ok(None),
            Err(error) if error.is::<DamagedPlan>() && !self.plan_committed()? => {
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
                self.rotation.new_key.get_or_insert(new_key);
            }
            plan.old_key = None;
            self.write_plan(&plan)?;
        }
        if let Some(typed) = typed {
            let marked: Vec<PathBuf> = plan
                .mirrors
                .iter()
                .map(|m| plan.target(m))
                .filter(|p| {
                    sharedfolder::read_hint(p).is_some_and(|h| {
                        h.em_preparo == plan.id
                            || (plan.committed && h.em_preparo.is_empty() && h.destino == plan.to)
                    })
                })
                .collect();
            let owns: Vec<Own> = marked.iter().map(|p| plan.own(p, typed)).collect();
            if let Some(at) = owns.iter().position(|o| *o == Own::Unreadable) {
                bail!("{} {RETRY}", marked[at].display());
            }
            let proved = plan.proof.as_ref().map(|p| p.opens(typed));
            ensure!(
                owns.iter().all(|o| *o == Own::Ours) && proved != Some(false),
                "A senha digitada não abre as cópias que esta troca de senha já gravou na pasta. Digite a senha nova escolhida para ela, ou desista da troca."
            );
            // Depois do ponto sem volta, uma senha sem prova nenhuma vale
            // só digitada duas vezes.
            let twice = self.rotation.typed_twice.take();
            if plan.committed && proved.is_none() && marked.is_empty() {
                ensure!(twice.as_deref() == Some(typed), ASK_TWICE);
            }
            self.rotation.new_key = Some(typed.to_owned());
        }
        let mut new_key = plan
            .new_key
            .clone()
            .or_else(|| self.rotation.new_key.clone());
        if plan.committed {
            // Depois do ponto sem volta a senha da sessão pode já ser a nova.
            let opens = plan.proof.as_ref().is_some_and(|p| p.opens(key))
                || plan
                    .mirrors
                    .iter()
                    .any(|m| plan.own(&plan.target(m), key) == Own::Ours);
            if new_key.is_none() && opens {
                new_key = Some(key.to_owned());
            }
            let new_key = new_key.ok_or(AsksNewPassword)?;
            return self.complete(&mut plan, key, &new_key, reporter).map(Some);
        }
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
        if hooks_held() {
            return Ok(Some(RotationOutcome::Preparada {
                destino: plan.to,
                notes: Vec::new(),
            }));
        }
        self.complete(&mut plan, key, &new_key, reporter).map(Some)
    }

    /// Do ponto sem volta em diante (passos 3 a 6), também na retomada: o
    /// passo 3 é refeito sem efeito quando já feito, e a finalização é uma
    /// troca pela pasta com a senha nova. Depois do passo 3 o plano nunca é
    /// desfeito.
    fn complete(
        &mut self,
        plan: &mut Plan,
        key: &str,
        new_key: &str,
        reporter: &Reporter,
    ) -> Result<RotationOutcome> {
        let old_key = self
            .rotation
            .typed_old
            .clone()
            .or_else(|| plan.old_key.clone())
            .or_else(|| self.rotation.previous_key.clone())
            .or_else(|| (key != new_key).then(|| key.to_owned()));
        if !plan.committed {
            plan.committed = true;
            self.write_plan(plan)?;
        }
        // 3. O piso, as cópias à parte de antes de P4s (m7), a guarda e a
        // configuração.
        let mut notes = Vec::new();
        if let Some(old) = old_key.as_deref() {
            let cfg = self.load_intranet_config()?;
            notes = self
                .register_aside_copies(&cfg, new_key, &[old.to_owned(), key.to_owned()], true, &[])?
                .0;
        }
        self.raise_floor(
            &plan.lineage,
            crate::formatfloor::Floor {
                format: sharedfolder::FORMAT_9,
                level: sharedfolder::LEVEL,
                destino: plan.to,
            },
        )?;
        if let (Some(path), Some(old)) = (self.guard_copy_path(), old_key.as_deref()) {
            if let Ok(Some(copy)) = sharedfolder::read(&path, old) {
                let h = &copy.header;
                let request = sharedfolder::WriteRequest {
                    lineage: &h.lineage,
                    revision: h.revision,
                    writer: &h.writer,
                    writer_name: &h.writer_name,
                    schema_version: h.schema_version,
                };
                sharedfolder::write_checked(
                    &path,
                    new_key,
                    &request,
                    &copy.payload,
                    &copy.blobs,
                    (h.format, h.destino),
                    None,
                    Some(&h.written_at),
                )?;
            }
        }
        let mut cfg = self.load_intranet_config()?;
        if let Some(old) = old_key.as_deref().filter(|o| *o != new_key) {
            if !cfg.remember_folder_key {
                self.rotation.previous_key = Some(old.to_owned());
                self.rotation.previous_since = None;
            } else if cfg.folder_key != new_key {
                cfg.folder_key_previous = old.to_owned();
                cfg.folder_key_previous_since.clear();
                cfg.folder_key = new_key.to_owned();
                crate::intranet::write_intranet_config(&self.conn, &cfg)?;
            }
        }
        self.rotation.rotated_to = Some(new_key.to_owned());
        hit("sem-volta")?;
        // 4. e 5. A finalização e os marcadores; de novo se um nome anterior
        // mudou entre a leitura e o marcador.
        reporter.step("Terminando a troca de senha da pasta…");
        for _ in 0..3 {
            self.rotation.finishing = Some(Finishing {
                plan: plan.id.clone(),
                old_key: old_key.clone(),
                raizes: plan
                    .mirrors
                    .iter()
                    .map(|m| (m.folder.clone(), m.raiz.clone()))
                    .collect(),
                without_old: self.rotation.without_old.as_deref() == Some(plan.id.as_str()),
            });
            let cfg = self.config_after_rotation(new_key)?;
            let report = self.sync_with_folders_inner(&cfg, new_key, false, reporter);
            self.rotation.finishing = None;
            match report {
                Ok(report) => {
                    let again = report.stub_changed;
                    notes.extend(report.notes);
                    if !again && report.unwritten.is_empty() {
                        break;
                    }
                }
                Err(error) if error.is::<sharedfolder::ChangedMeanwhile>() => {}
                Err(error) => {
                    if let Ok(cfg) = self.config_after_rotation(new_key) {
                        let _ = self.register_kept(&cfg, new_key);
                    }
                    return Err(error);
                }
            }
        }
        // As cópias que a finalização guardou à parte, antes de qualquer
        // saída (P4s): o `--sync` que parar depois não as perde.
        notes.extend(
            self.register_kept(&self.config_after_rotation(new_key)?, new_key)?
                .0,
        );
        // 6. Feita quando cada espelho tem o `-g<M>` finalizado e, em cada
        // nome anterior, o marcador da senha nova para ele.
        let done = plan.mirrors.iter().all(|m| {
            sharedfolder::read_hint(&plan.target(m)).is_some_and(|h| {
                h.em_preparo.is_empty() && h.destino == plan.to && h.lineage == plan.lineage
            })
        });
        hit("fim")?;
        ensure!(done && marked(plan, new_key), NOT_DONE);
        self.drop_plan()?;
        Ok(RotationOutcome::Concluida {
            destino: plan.to,
            notes,
        })
    }

    /// "Continuar a troca" com a senha anterior digitada, ou "Continuar sem
    /// ela" (`old` vazio).
    pub fn resume_with_old_folder_password(
        &mut self,
        cfg: &IntranetConfig,
        key: &str,
        old: Option<&str>,
        reporter: &Reporter,
    ) -> Result<Option<RotationOutcome>> {
        match old {
            Some(old) => {
                // Só vale a senha que abre um nome anterior desta linhagem
                // ou a guarda deste computador; sem plano, só a guarda (P4s).
                let plan = self.read_plan()?;
                let opens = |path: &Path| matches!(sharedfolder::read_any(path, old), Ok(Some(_)));
                let names = plan
                    .iter()
                    .flat_map(|plan| plan.mirrors.iter().map(|m| earlier_names(plan, m)))
                    .collect::<Result<Vec<_>>>()?;
                let ask = if plan.is_some() { ASK_OLD } else { ASK_GUARD };
                ensure!(
                    names.iter().flatten().any(|p| opens(p))
                        || self.guard_copy_path().is_some_and(|p| opens(&p)),
                    "A senha digitada não abre os arquivos anteriores da pasta nem a cópia de segurança deste computador. {ask}"
                );
                if plan.is_some() {
                    self.rotation.typed_old = Some(old.to_owned());
                } else {
                    self.rotation.previous_key = Some(old.to_owned());
                    self.rotation.previous_since = None;
                }
            }
            None => {
                self.rotation.without_old = self.own_plan_id();
                self.rotation.guard_without_old = true;
            }
        }
        // "Continuar sem ela" vale só para a troca em que foi escolhida.
        let resumed = self.resume_folder_rotation(cfg, key, None, reporter);
        if resumed.is_err() {
            self.rotation.guard_without_old = false;
        }
        resumed
    }

    /// A configuração depois que a senha passou à nova: a gravada, com a
    /// senha da sessão quando "Guardar a senha" está desligado.
    pub(crate) fn config_after_rotation(&self, new_key: &str) -> Result<IntranetConfig> {
        let mut cfg = self.load_intranet_config()?;
        if cfg.folder_key.is_empty() {
            cfg.folder_key = new_key.to_owned();
        }
        Ok(cfg)
    }

    /// "Desistir da troca": o plano sai sem a senha nova, e as cópias em
    /// preparo que restarem ficam para o cartão (nunca adotadas).
    pub fn give_up_folder_rotation(&mut self) -> Result<()> {
        self.refuse_in_consult()?;
        ensure!(
            !self.plan_committed()?,
            "A troca de senha da pasta já passou do ponto sem volta e não pode mais ser desfeita; ela termina na próxima sincronização."
        );
        self.drop_plan()
    }

    /// O identificador do plano em curso, se houver e se ler.
    pub(crate) fn own_plan_id(&self) -> Option<String> {
        self.read_plan().ok().flatten().map(|plan| plan.id)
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
            Ok(Some(RotationOutcome::Concluida { notes, .. })) => Ok(notes),
            Ok(_) => Ok(Vec::new()),
            Err(error)
                if error.is::<AsksNewPassword>()
                    || error.is::<AsksOldPassword>()
                    || error.is::<AsksGuardPassword>() =>
            {
                Err(error)
            }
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
        let row: Option<(Vec<u8>, String)> = self
            .conn
            .query_row(
                "SELECT payload, phase FROM rotation_plan WHERE id=1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((bytes, phase)) = row else {
            return Ok(None);
        };
        let committed = phase == COMMITTED;
        match crate::protection::unseal(&bytes)
            .ok()
            .and_then(|plain| serde_json::from_slice::<Plan>(&plain).ok())
        {
            Some(plan) => Ok(Some(Plan { committed, ..plan })),
            // Depois do ponto sem volta, nunca descartado (pode ser o selo
            // que falhou agora).
            None if committed => bail!(KEPT),
            None => Err(anyhow::Error::new(DamagedPlan)),
        }
    }

    /// Se o plano gravado passou do ponto sem volta, legível ou não.
    fn plan_committed(&self) -> Result<bool> {
        if !self.plan_table()? {
            return Ok(false);
        }
        Ok(self
            .conn
            .query_row(
                "SELECT 1 FROM rotation_plan WHERE phase=?1",
                [COMMITTED],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
    }

    fn write_plan(&self, plan: &Plan) -> Result<()> {
        let sealed = crate::protection::seal(&serde_json::to_vec(plan)?)?;
        self.conn.execute_batch(ROTATION_PLAN_SQL)?;
        self.conn.execute(
            "INSERT OR REPLACE INTO rotation_plan(id,payload,phase) VALUES(1,?1,?2)",
            rusqlite::params![sealed, if plan.committed { COMMITTED } else { "" }],
        )?;
        Ok(())
    }

    /// Tira o plano, legível ou não; nenhum arquivo é tocado.
    fn drop_plan(&mut self) -> Result<()> {
        if self.plan_table()? {
            self.conn.execute("DELETE FROM rotation_plan", [])?;
        }
        self.rotation.new_key = None;
        self.rotation.typed_old = None;
        self.rotation.without_old = None;
        Ok(())
    }

    /// A senha que saiu, para os arquivos deste aparelho (e, na finalização,
    /// para os nomes anteriores da pasta); `None` quando é a mesma.
    /// Todas as senhas anteriores à mão, para os arquivos deste aparelho: a
    /// da finalização, a da sessão (digitada ou da última troca) e a
    /// guardada, sem repetir, nunca a atual.
    pub(crate) fn previous_folder_keys(&self, cfg: &IntranetConfig, key: &str) -> Vec<String> {
        let finishing = self.rotation.finishing.as_ref();
        let mut keys: Vec<String> = Vec::new();
        for k in [
            finishing.and_then(|f| f.old_key.clone()),
            self.rotation.previous_key.clone(),
            Some(cfg.folder_key_previous.clone()),
        ]
        .into_iter()
        .flatten()
        {
            if !k.is_empty() && k != key && !keys.contains(&k) {
                keys.push(k);
            }
        }
        keys
    }

    pub(crate) fn previous_folder_key(&self, cfg: &IntranetConfig, key: &str) -> Option<String> {
        let finishing = self.rotation.finishing.as_ref();
        finishing
            .and_then(|f| f.old_key.clone())
            .or_else(|| self.rotation.previous_key.clone())
            .or_else(|| {
                (!cfg.folder_key_previous.is_empty()).then(|| cfg.folder_key_previous.clone())
            })
            .filter(|previous| previous != key)
    }
}

/// A mensagem para o nome do destino do piso que não abre, escolhida pela
/// pista (RF16, §7.2): troca em preparo noutro aparelho (e a saída depois de
/// 3 dias), senha que mudou, senha intermediária; `None`: a de sempre.
pub(crate) fn unopened(
    listagem: &sharedfolder::Listagem,
    here: &sharedfolder::Arquivo,
    senha_nova: &dyn Fn() -> bool,
) -> Option<String> {
    use sharedfolder::Situacao;
    if let Some(pending) = listagem
        .arquivos
        .iter()
        .find(|a| a.destino > here.destino && a.situacao == Situacao::EmPreparo)
    {
        let since = pending.pista.as_ref().map_or("", |p| p.written_at.as_str());
        return Some(in_progress(since, false));
    }
    let pointed = here
        .pista
        .as_ref()
        .map(|p| p.points_to.clone())
        .filter(|to| !to.is_empty());
    let above = listagem
        .arquivos
        .iter()
        .rev()
        .find(|a| a.destino > here.destino && a.situacao == Situacao::NaoAbre)
        .and_then(|a| a.caminho.file_name())
        .map(|n| n.to_string_lossy().into_owned());
    let newest = pointed.or(above)?;
    Some(if senha_nova() {
        format!("A senha digitada não abre o arquivo atual da pasta ({newest}). Digite a senha mais recente. {CLOUD}")
    } else {
        format!("A senha da pasta mudou em outro aparelho. Digite a senha nova em Ajustes ▸ Equipe e sincronização; nada foi gravado. {CLOUD}")
    })
}

/// O aviso de um `-g<k>` que não é base (§1.2), fora do destino do piso: o
/// recusado pela regra do V1 e a cópia em preparo esquecida de outro plano.
pub(crate) fn card(arquivo: &sharedfolder::Arquivo, own_plan: Option<&str>) -> Option<String> {
    use sharedfolder::Situacao;
    let name = arquivo.caminho.file_name()?.to_string_lossy();
    let pista = arquivo.pista.as_ref();
    match &arquivo.situacao {
        Situacao::SemSenhaNova => Some(format!("O arquivo {name} {V1_CARD}")),
        Situacao::EmPreparo | Situacao::NaoAbre => {
            let pista = pista
                .filter(|p| !p.em_preparo.is_empty() && Some(p.em_preparo.as_str()) != own_plan)?;
            let date = forgotten_since(&pista.written_at)?;
            Some(format!("O arquivo {name} é de uma troca de senha que começou em {date} e não terminou. Nenhum aparelho o usa; ele pode ser apagado."))
        }
        _ => None,
    }
}

/// A data (dd/mm/aaaa) de `written_at`, se faz mais de 3 dias. A data vem do
/// cabeçalho em claro e só muda mensagens.
fn forgotten_since(written_at: &str) -> Option<String> {
    let at = chrono::DateTime::parse_from_rfc3339(written_at).ok()?;
    let now = chrono::Utc::now() + chrono::Duration::days(clock_days());
    (now.signed_duration_since(at) > chrono::Duration::days(FORGOTTEN_DAYS))
        .then(|| at.format("%d/%m/%Y").to_string())
}

/// Agora, no relógio dos testes adiantado quando eles pedem.
fn now_utc() -> chrono::DateTime<chrono::Utc> {
    chrono::Utc::now() + chrono::Duration::days(clock_days())
}

/// A impressão de uma senha, para saber que ela já foi tentada (guardada
/// selada no registro).
fn fingerprint(password: &str) -> String {
    let digest = ring::digest::digest(
        &ring::digest::SHA256,
        format!("ponte-registro-de-copias\0{password}").as_bytes(),
    );
    digest.as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

/// A versão do arquivo em `path` (tamanho e data); `None` se não está lá.
fn signature(path: &Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    let at = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos());
    Some(format!("{}:{at}", meta.len()))
}

/// A data (dd/mm/aaaa) em que a cópia em `path` foi gravada, pelo
/// cabeçalho em claro; hoje, se não se lê.
fn written_on(path: &Path) -> String {
    sharedfolder::read_hint(path)
        .and_then(|h| chrono::DateTime::parse_from_rfc3339(&h.written_at).ok())
        .unwrap_or_else(|| chrono::Local::now().fixed_offset())
        .format("%d/%m/%Y")
        .to_string()
}

/// Se a leitura falhou agora (abrir, travar, ler), e não pelo que o arquivo
/// guarda: tenta-se de novo depois. Um arquivo curto demais para ter
/// cabeçalho não é isso.
pub(crate) fn transient(error: &anyhow::Error) -> bool {
    error.chain().any(|c| {
        c.downcast_ref::<std::io::Error>()
            .is_some_and(|e| e.kind() != std::io::ErrorKind::UnexpectedEof)
    })
}

/// Se o nome anterior em `path` precisa do marcador da troca: diz ser desta
/// linhagem (pela pista, que só escolhe), não é uma cópia em preparo e não
/// é de um Ponte mais novo. Um arquivo curto ou vazio não tem pista e nunca
/// prende a troca.
pub(crate) fn must_mark(path: &Path, lineage: &str) -> bool {
    sharedfolder::read_hint(path).is_some_and(|h| {
        h.lineage == lineage
            && h.em_preparo.is_empty()
            && h.format <= sharedfolder::NEWEST_FORMAT
            && h.level <= sharedfolder::LEVEL
    })
}

/// Se cada nome anterior de cada espelho que precisa do marcador tem o da
/// senha nova, para o destino M.
fn marked(plan: &Plan, new_key: &str) -> bool {
    plan.mirrors.iter().all(|m| {
        let Ok(names) = earlier_names(plan, m) else {
            return false;
        };
        let to = destination_name(&m.raiz, plan.to);
        names
            .into_iter()
            .filter(|path| must_mark(path, &plan.lineage))
            .all(|path| {
                matches!(sharedfolder::read_any(&path, new_key),
                    Ok(Some(Found::Moved { header, moved_to }))
                        if header.lineage == plan.lineage
                            && header.destino == plan.to
                            && header.em_preparo.is_empty()
                            && moved_to.eq_ignore_ascii_case(&to))
            })
    })
}

/// Os nomes anteriores de um espelho: os antigos e cada `-g<k>` com k < M.
fn earlier_names(plan: &Plan, m: &PlanMirror) -> Result<Vec<PathBuf>> {
    let olds = [
        format!("{}.ponte", m.raiz),
        format!("{}{}.ponte", m.raiz, sharedfolder::NINE_SUFFIX),
    ];
    Ok(names_in(&m.folder)?
        .into_iter()
        .filter(|name| {
            olds.iter().any(|o| o.eq_ignore_ascii_case(name))
                || matches!(destination_of(&m.raiz, name), NomeDeDestino::Destino(k) if k < plan.to)
        })
        .map(|name| m.folder.join(name))
        .collect())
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
        static HOLD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        static DAYS: std::cell::Cell<i64> = const { std::cell::Cell::new(0) };
    }

    /// Roda `hook` uma vez, na próxima passagem por `label`.
    pub(crate) fn at(label: &'static str, hook: impl FnOnce() -> anyhow::Result<()> + 'static) {
        AT.with(|a| a.borrow_mut().push((label, Box::new(hook))));
    }

    /// Os testes da P4p1 param no destino em preparo.
    pub(crate) fn hold_before_commit() {
        HOLD.with(|h| h.set(true));
    }

    pub(super) fn held() -> bool {
        HOLD.with(|h| h.get())
    }

    /// O relógio das mensagens da troca adiantado em `days` dias.
    pub(crate) fn days_ahead(days: i64) {
        DAYS.with(|d| d.set(days));
    }

    pub(super) fn clock_days() -> i64 {
        DAYS.with(|d| d.get())
    }

    thread_local! {
        static OPENS: RefCell<std::collections::BTreeMap<std::path::PathBuf, usize>> =
            RefCell::new(Default::default());
    }

    /// Quantas vezes o registro (P4s) tentou abrir a cópia em `path`.
    pub(crate) fn opens(path: &std::path::Path) -> usize {
        OPENS.with(|o| o.borrow().get(path).copied().unwrap_or(0))
    }

    pub(crate) fn opened(path: &std::path::Path) {
        OPENS.with(|o| *o.borrow_mut().entry(path.to_path_buf()).or_default() += 1);
    }

    pub(crate) fn hit(label: &str) -> anyhow::Result<()> {
        let hook = AT.with(|a| {
            let mut a = a.borrow_mut();
            let at = a.iter().position(|(l, _)| *l == label)?;
            Some(a.remove(at).1)
        });
        hook.map_or(Ok(()), |hook| hook())
    }
}
