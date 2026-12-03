//! Working on more than one computer. Four modes: only this computer, main
//! computer of the team, connected to the main computer (HTTP JSON on the
//! local network) and shared folder (an encrypted transport file, see
//! `sharedfolder`). No SQLite file is ever opened from a network or synced
//! folder: each computer keeps its own DPAPI-sealed library. Changes travel
//! as `IntranetMutation`s; when the other side is out of reach they wait in
//! the offline queue, and edits made on both sides become conflicts the
//! person resolves field by field.

use crate::{
    dossier::LinkPayload,
    evidence::Source,
    files::{FileInput, FileSummary},
    model::{Analysis, Capture, DraftProvenance, ImportReceipt},
    pdf_reader::PageText,
    protection::{seal, unseal},
    storage::Store,
    tasks::Task,
    trash::{Kind as TrashKind, Target as TrashTarget},
    work_context::WorkContext,
};
use anyhow::{bail, ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use chrono::{SecondsFormat, Utc};
#[cfg(feature = "desktop")]
use eframe::egui;
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
#[cfg(feature = "desktop")]
use std::sync::mpsc;
use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader, Read, Write},
    net::{IpAddr, SocketAddr, TcpListener, TcpStream, UdpSocket},
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};
use url::Url;

pub const DEFAULT_PORT: u16 = 7878;
const MAX_HTTP_BODY: usize = 28 * 1024 * 1024;
/// Request line plus headers of one team request.
const MAX_HTTP_HEADER: u64 = 16 * 1024;
const MAX_TEAM_EVENTS: i64 = 500;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IntranetMode {
    #[default]
    Local,
    Host,
    Client,
    /// The same person on more than one computer, exchanging a passphrase-
    /// encrypted transport file through synced folders (see `sharedfolder`).
    SharedFolder,
}

impl IntranetMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Local => "Só neste computador",
            Self::Host => "Este é o computador principal",
            Self::Client => "Conectar ao computador principal",
            Self::SharedFolder => "Pasta compartilhada: eu, em mais de um computador",
        }
    }

    /// Modes where every change is queued for a later exchange (with the
    /// host over HTTP, or with the transport file in the folders).
    pub fn queues_changes(self) -> bool {
        matches!(self, Self::Client | Self::SharedFolder)
    }
}

fn default_true() -> bool {
    true
}

/// Network configuration of this computer. `Debug` is written by hand so
/// the cabinet key and the folder passphrase never reach logs or test output.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IntranetConfig {
    pub mode: IntranetMode,
    pub member_name: String,
    pub bind_addr: String,
    pub host_url: String,
    pub cabinet_token: String,
    pub auto_start_host: bool,
    #[serde(default)]
    pub synced_revision: i64,
    #[serde(default)]
    pub last_sync_at: String,
    /// Transport files of the shared-folder mode, one per folder
    /// (`…\Google Drive\Ponte\ponte-sync.ponte`, a pen drive, a share…).
    #[serde(default)]
    pub folder_files: Vec<String>,
    /// Passphrase of the transport files; empty when not kept.
    #[serde(default)]
    pub folder_key: String,
    #[serde(default = "default_true")]
    pub remember_folder_key: bool,
    /// Stable identity of this computer in the folders (uuid).
    #[serde(default)]
    pub folder_writer: String,
    /// Identity of the library lineage adopted from (or given to) the folders.
    #[serde(default)]
    pub folder_lineage: String,
    /// Client: the history (`generation`) of the main computer this copy was
    /// last taken from. Empty until the main computer says one.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub host_generation: String,
    /// Shared folder: the identity (`sharedfolder::snapshot_identity`) of the
    /// content this library last matched in the folders. Empty before the
    /// first exchange of this build.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub folder_identity: String,
    /// Shared folder: the level of format 9 of the copy this library last
    /// matched in the folders (adopted or written), recorded with
    /// `synced_revision`. 0: not recorded (an 8, or a Ponte before F3, which
    /// drops this field when it saves: its 9 is at most level 1).
    #[serde(default, skip_serializing_if = "is_zero_level")]
    pub synced_level: u32,
    /// Client: this library already had content of its own when it was
    /// pointed at a main computer it never exchanged with (a restored
    /// library, a computer that worked alone). The first exchange then asks
    /// before the main computer's library replaces it, and keeps a copy
    /// first. Cleared when a copy of the main computer is applied.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub join_replaces_items: bool,
}

impl std::fmt::Debug for IntranetConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let secret = |value: &str| if value.is_empty() { "" } else { "<oculto>" };
        f.debug_struct("IntranetConfig")
            .field("mode", &self.mode)
            .field("member_name", &self.member_name)
            .field("bind_addr", &self.bind_addr)
            .field("host_url", &self.host_url)
            .field("cabinet_token", &secret(&self.cabinet_token))
            .field("auto_start_host", &self.auto_start_host)
            .field("synced_revision", &self.synced_revision)
            .field("last_sync_at", &self.last_sync_at)
            .field("folder_files", &self.folder_files)
            .field("folder_key", &secret(&self.folder_key))
            .field("remember_folder_key", &self.remember_folder_key)
            .field("folder_writer", &self.folder_writer)
            .field("folder_lineage", &self.folder_lineage)
            .field("host_generation", &self.host_generation)
            .field("synced_level", &self.synced_level)
            .finish()
    }
}

impl IntranetConfig {
    /// A client whose first exchange must first be confirmed (its library
    /// had content of its own when it was pointed at the main computer):
    /// nothing is sent until the confirmed replacement is done.
    pub fn join_pending(&self) -> bool {
        self.mode == IntranetMode::Client
            && self.join_replaces_items
            && self.synced_revision == 0
            && self.host_generation.is_empty()
    }

    /// Copy to persist: the passphrase is dropped when the person chose not
    /// to keep it (it then lives only in the window, for the session).
    fn for_storage(&self) -> Self {
        let mut copy = self.clone();
        if !copy.remember_folder_key {
            copy.folder_key.clear();
        }
        copy
    }

    pub fn folder_paths(&self) -> Vec<PathBuf> {
        self.folder_files
            .iter()
            .map(|p| PathBuf::from(p.trim()))
            .filter(|p| !p.as_os_str().is_empty())
            .collect()
    }
}

impl Default for IntranetConfig {
    fn default() -> Self {
        let raw_user = std::env::var("USERNAME")
            .or_else(|_| std::env::var("USER"))
            .unwrap_or_else(|_| "Integrante".into());
        let member: String = raw_user
            .chars()
            .filter(|c| !c.is_control())
            .take(80)
            .collect();
        Self {
            mode: IntranetMode::Local,
            member_name: if member.trim().is_empty() {
                "Integrante".into()
            } else {
                member.trim().into()
            },
            bind_addr: format!("0.0.0.0:{DEFAULT_PORT}"),
            host_url: format!("http://127.0.0.1:{DEFAULT_PORT}"),
            cabinet_token: generate_token(),
            auto_start_host: false,
            synced_revision: 0,
            last_sync_at: String::new(),
            folder_files: Vec::new(),
            folder_key: String::new(),
            remember_folder_key: true,
            folder_writer: uuid::Uuid::new_v4().simple().to_string(),
            folder_lineage: String::new(),
            host_generation: String::new(),
            folder_identity: String::new(),
            synced_level: 0,
            join_replaces_items: false,
        }
    }
}

pub fn generate_token() -> String {
    format!(
        "ponte-{}-{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    )
}

impl IntranetConfig {
    pub fn validate(&self) -> Result<()> {
        let member = self.member_name.trim();
        ensure!(
            !member.is_empty() && member.len() <= 120 && !member.chars().any(char::is_control),
            "Informe seu nome ou identificação na equipe (até 120 bytes)."
        );
        match self.mode {
            IntranetMode::Local => Ok(()),
            IntranetMode::Host => {
                validate_bind_addr(&self.bind_addr)?;
                validate_token(&self.cabinet_token)?;
                Ok(())
            }
            IntranetMode::Client => {
                validate_host_url(&self.host_url)?;
                validate_token(&self.cabinet_token)?;
                Ok(())
            }
            IntranetMode::SharedFolder => {
                let paths = self.folder_paths();
                ensure!(
                    !paths.is_empty(),
                    "Escolha pelo menos uma pasta (o arquivo ponte-sync.ponte dentro dela)."
                );
                ensure!(paths.len() <= 8, "Use no máximo 8 pastas.");
                for path in &paths {
                    let text = path.to_string_lossy();
                    ensure!(
                        text.len() <= 1024 && !text.chars().any(char::is_control),
                        "Caminho de pasta inválido."
                    );
                    ensure!(
                        path.extension().is_some_and(|e| e.eq_ignore_ascii_case("ponte")),
                        "O arquivo de sincronização precisa terminar em .ponte (ex.: ponte-sync.ponte)."
                    );
                }
                // One file twice (another case, or one entry the other's file
                // of format 9): a copy would be read twice, or a 9 taken for
                // an 8.
                if let Some((first, second)) = crate::sharedfolder::aliases(&paths) {
                    bail!(
                        "Dois arquivos da lista são o mesmo arquivo ({} e {}); retire um deles da lista.",
                        first.display(),
                        second.display()
                    );
                }
                ensure!(
                    self.folder_key.len() <= 256 && !self.folder_key.chars().any(char::is_control),
                    "Senha de sincronização inválida."
                );
                ensure!(
                    !self.folder_writer.trim().is_empty() && self.folder_writer.len() <= 64,
                    "Identificação deste computador inválida."
                );
                Ok(())
            }
        }
    }
}

/// One line the person on the host copies and the person on the client
/// pastes, instead of transcribing an address and a key separately.
pub fn connection_code(host_url: &str, token: &str) -> String {
    let host: String = url::form_urlencoded::byte_serialize(host_url.trim().as_bytes()).collect();
    let key: String = url::form_urlencoded::byte_serialize(token.trim().as_bytes()).collect();
    format!("ponte://conectar?host={host}&chave={key}")
}

/// Accepts the code alone or pasted inside a longer message.
pub fn parse_connection_code(text: &str) -> Option<(String, String)> {
    let start = text.find("ponte://conectar?")?;
    let query = &text[start + "ponte://conectar?".len()..];
    let end = query
        .find(|c: char| c.is_whitespace() || c == '"' || c == '\'' || c == '<' || c == '>')
        .unwrap_or(query.len());
    let mut host = None;
    let mut key = None;
    for (name, value) in url::form_urlencoded::parse(&query.as_bytes()[..end]) {
        match name.as_ref() {
            "host" => host = Some(value.into_owned()),
            "chave" => key = Some(value.into_owned()),
            _ => {}
        }
    }
    let host = host?;
    let key = key?;
    validate_host_url(&host).ok()?;
    validate_token(&key).ok()?;
    Some((host, key))
}

pub fn validate_token(token: &str) -> Result<()> {
    let trimmed = token.trim();
    ensure!(
        trimmed.len() >= 16
            && trimmed.len() <= 256
            && !trimmed.chars().any(|c| c.is_control() || c.is_whitespace()),
        "A chave de acesso do gabinete deve ter entre 16 e 256 caracteres, sem espaços."
    );
    Ok(())
}

pub fn is_intranet_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            v4.is_loopback() || v4.is_private() || v4.is_link_local() || v4.is_unspecified()
        }
        IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return mapped.is_loopback() || mapped.is_private() || mapped.is_link_local();
            }
            v6.is_loopback()
                || v6.is_unspecified()
                || (v6.segments()[0] & 0xfe00) == 0xfc00
                || (v6.segments()[0] & 0xffc0) == 0xfe80
        }
    }
}

pub fn is_allowed_peer_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_loopback() || v4.is_private() || v4.is_link_local(),
        IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return mapped.is_loopback() || mapped.is_private() || mapped.is_link_local();
            }
            v6.is_loopback()
                || (v6.segments()[0] & 0xfe00) == 0xfc00
                || (v6.segments()[0] & 0xffc0) == 0xfe80
        }
    }
}

pub fn validate_bind_addr(raw: &str) -> Result<SocketAddr> {
    let addr: SocketAddr = raw
        .trim()
        .parse()
        .context("Endereço de escuta inválido. Use o formato IP:PORTA (ex.: 0.0.0.0:7878).")?;
    ensure!(
        is_intranet_ip(addr.ip()),
        "O computador principal só pode receber conexões de endereços da rede interna do órgão."
    );
    Ok(addr)
}

pub fn validate_host_url(raw: &str) -> Result<String> {
    let trimmed = raw.trim().trim_end_matches('/');
    ensure!(
        !trimmed.is_empty() && trimmed.len() <= 512,
        "Informe o endereço do computador principal."
    );
    let url = Url::parse(trimmed)
        .context("Endereço do computador principal inválido. Exemplo: http://192.168.1.10:7878")?;
    ensure!(
        matches!(url.scheme(), "http" | "https"),
        "O endereço do computador principal deve começar com http:// ou https://."
    );
    ensure!(
        url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
            && (url.path() == "/" || url.path().is_empty()),
        "Informe só o endereço do computador principal (ex.: http://192.168.1.10:7878), sem nada depois do número da porta."
    );
    let host = url
        .host_str()
        .context("O endereço do computador principal não indica o computador.")?;
    if let Ok(ip) = host.trim_matches(['[', ']']).parse::<IpAddr>() {
        ensure!(
            is_allowed_peer_ip(ip),
            "O endereço do computador principal deve ser da rede interna do órgão."
        );
    } else {
        let lower = host.to_ascii_lowercase();
        let is_local_name = !lower.contains('.')
            || lower.ends_with(".local")
            || lower.ends_with(".lan")
            || lower.ends_with(".intranet")
            || lower.ends_with(".internal")
            || lower.ends_with(".corp")
            || lower.ends_with(".gov.br");
        ensure!(
            is_local_name,
            "Use o número IP do computador na rede interna (ex.: 192.168.1.10) ou o nome dele na rede."
        );
    }
    Ok(trimmed.to_owned())
}

fn verify_token_constant_time(expected: &str, provided: &str) -> bool {
    if validate_token(expected).is_err() || validate_token(provided).is_err() {
        return false;
    }
    let a = Sha256::digest(expected.trim().as_bytes());
    let b = Sha256::digest(provided.trim().as_bytes());
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

pub fn local_intranet_hints(port: u16) -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(socket) = UdpSocket::bind("0.0.0.0:0") {
        if socket.connect("10.254.254.254:80").is_ok() {
            if let Ok(addr) = socket.local_addr() {
                if !addr.ip().is_loopback() && !addr.ip().is_unspecified() {
                    out.push(format!("http://{}:{port}", addr.ip()));
                }
            }
        }
    }
    if let Ok(name) = std::env::var("COMPUTERNAME") {
        let clean = name.trim();
        if !clean.is_empty() {
            out.push(format!("http://{clean}:{port}"));
        }
    }
    if out.is_empty() {
        out.push(format!("http://127.0.0.1:{port}"));
    }
    out
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VersionMeta {
    pub version: i64,
    pub updated_by: String,
    pub updated_at: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamEvent {
    pub id: i64,
    pub created_at: String,
    pub actor: String,
    pub action: String,
    pub document_id: Option<i64>,
    pub details: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DocRow {
    pub id: i64,
    pub identity_hash: Vec<u8>,
    pub latest_capture_id: Option<i64>,
    pub last_seen_at: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CaptureRow {
    pub id: i64,
    pub document_id: i64,
    pub content_hash: Vec<u8>,
    pub capture: Capture,
    pub created_at: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RequestRow {
    pub request_id: String,
    pub document_id: i64,
    pub capture_id: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NoteRow {
    pub id: i64,
    pub document_id: i64,
    pub note: String,
    pub created_at: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DraftRow {
    pub id: i64,
    pub document_id: i64,
    pub capture_id: i64,
    pub materials: Vec<Source>,
    pub kind: String,
    pub body: String,
    pub created_at: String,
    #[serde(default)]
    pub provenance: Option<DraftProvenance>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AnalysisRow {
    pub id: i64,
    pub document_id: i64,
    pub capture_id: i64,
    pub analysis: Analysis,
    pub created_at: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FileMetaRow {
    pub id: i64,
    pub capture_id: i64,
    pub summary: FileSummary,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AttachmentRow {
    pub id: i64,
    pub owner_kind: String,
    pub owner_id: i64,
    /// None for an attachment of an atendimento without a linked document.
    #[serde(default)]
    pub document_id: Option<i64>,
    pub meta: crate::attachments::AttachmentMeta,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PageTextRow {
    pub file_id: i64,
    pub page: u32,
    pub value: PageText,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LinkRow {
    pub id: i64,
    pub source_id: i64,
    pub target_id: i64,
    pub active: bool,
    pub payload: LinkPayload,
    pub kind_hash: Vec<u8>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TrashRow {
    pub kind: String,
    pub item_id: i64,
    /// `None` for a task without document (and its attachments).
    pub document_id: Option<i64>,
    pub deleted_at: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CaptureRefRow {
    pub capture_id: i64,
    pub owner_kind: String,
    pub owner_id: i64,
    pub owner_document: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SaiopAttendanceRow {
    pub attendance: crate::saiop::SaiopAttendance,
    pub raw_import: Option<crate::saiop::RawSpreadsheetRow>,
    pub updated_at: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct CabinetSnapshot {
    pub revision: i64,
    pub documents: Vec<DocRow>,
    pub captures: Vec<CaptureRow>,
    pub requests: Vec<RequestRow>,
    pub notes: Vec<NoteRow>,
    pub drafts: Vec<DraftRow>,
    pub analyses: Vec<AnalysisRow>,
    pub tasks: Vec<Task>,
    pub work_contexts: Vec<(i64, WorkContext)>,
    pub files_meta: Vec<FileMetaRow>,
    pub page_texts: Vec<PageTextRow>,
    pub document_links: Vec<LinkRow>,
    pub trash: Vec<TrashRow>,
    pub capture_refs: Vec<CaptureRefRow>,
    pub item_versions: Vec<(String, i64, VersionMeta)>,
    pub team_events: Vec<TeamEvent>,
    #[serde(default)]
    pub saiop_batches: Vec<crate::saiop::SaiopImportBatch>,
    #[serde(default)]
    pub saiop_attendances: Vec<SaiopAttendanceRow>,
    #[serde(default)]
    pub attachments: Vec<AttachmentRow>,
    /// Work templates, blocks, examples and generation records.
    #[serde(default)]
    pub templates: crate::work_templates::TemplatesSnapshot,
    /// Recursos and their uses. A copy written before them loads without.
    #[serde(default)]
    pub resources: crate::resources::ResourcesSnapshot,
    /// The categories (tasks and documents carry their uids). A copy written
    /// before them loads without.
    #[serde(default)]
    pub categories: Vec<crate::categories::Category>,
    /// The library settings (the holidays). A copy written before them loads
    /// without, and applying it keeps the ones this library has.
    #[serde(default)]
    pub settings: Vec<crate::library_settings::SettingRow>,
    /// The projects (tasks carry their uid). A copy written before them
    /// loads without, and applying it keeps the ones this library has.
    #[serde(default)]
    pub projects: Vec<crate::projects::Project>,
    /// The library schema of the computer that wrote this copy (0 when it
    /// did not say: a Ponte before the recursos). A copy below
    /// [`RESOURCES_SCHEMA`] knows nothing of recursos, so applying it keeps
    /// the ones this library has.
    #[serde(default)]
    pub schema_version: i64,
    /// History of the main computer that answered (see
    /// `Store::host_generation`); empty from a Ponte that does not say one,
    /// and never written into a transport file.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub generation: String,
    /// The identity of every item this copy carries (format 9 and the team
    /// protocol V2): one triple per row actually projected above, sorted by
    /// kind, then row. Absent from what a format 8 file or an older Ponte
    /// carries.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub idents: Vec<crate::idents::IdentRow>,
    /// When the identities were cut (format 9: the folder's promotion; V2:
    /// the main computer's nonce). Absent where `idents` is.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub ident_epoch: String,
    /// The highest number each id table of a copy of format 9 ever gave,
    /// by table (adendo §4 rule 2): the library that loads the copy never
    /// numbers below it, so a row removed from the copy is never reused.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub id_high: BTreeMap<String, i64>,
}

/// The first library schema that stores recursos.
pub(crate) const RESOURCES_SCHEMA: i64 = 15;

/// The first library schema that stores the proposals of the AI: the facts,
/// proposals and run of an analysis, and the proposal ids kept by tasks, uses
/// and atendimentos made from them.
pub(crate) const PROPOSALS_SCHEMA: i64 = 16;

/// The first library schema that stores the categories.
pub(crate) const CATEGORIES_SCHEMA: i64 = 17;
pub(crate) const SCHEDULE_SCHEMA: i64 = 18;
/// The first library schema that stores the library settings.
pub(crate) const SETTINGS_SCHEMA: i64 = 20;
/// The first library schema that stores the projects.
pub(crate) const PROJECTS_SCHEMA: i64 = 21;

/// The sealed bytes of row `copy_id` of a copy that this library already
/// holds, from the rows here (`held`: number here → hash and bytes): those
/// of the row here that has its identity (`by_identity`: copy number →
/// number here; `None` when this library numbers the kind as the copy does,
/// so the number is the same), or of any row here with the same content.
/// The hash decides: bytes that do not match it are never reused. The row
/// that has the item's own identity keeps its bytes as it always did (its
/// recorded hash is compared); a row found only by content hands its bytes
/// over after they are unsealed and hashed (review F3.4, F4): a damaged
/// row, whose payload is not what its metadata says, is never given to
/// another item, and that item's bytes are fetched.
pub(crate) fn reusable_blob(
    held: &BTreeMap<i64, (String, Vec<u8>)>,
    by_identity: Option<&std::collections::HashMap<i64, i64>>,
    copy_id: i64,
    sha256: &str,
) -> Option<Vec<u8>> {
    let here = match by_identity {
        Some(rows) => rows.get(&copy_id).copied(),
        None => Some(copy_id),
    };
    here.and_then(|id| held.get(&id))
        .filter(|(sha, _)| sha == sha256)
        .or_else(|| {
            held.values().find(|(sha, blob)| {
                sha == sha256
                    && unseal(blob)
                        .is_ok_and(|bytes| format!("{:x}", Sha256::digest(&bytes)) == sha256)
            })
        })
        .map(|(_, blob)| blob.clone())
}

fn is_zero_level(level: &u32) -> bool {
    *level == 0
}

/// What a person is told when the main computer does not store projects.
pub(crate) const HOST_WITHOUT_PROJECTS: &str = "O computador principal está numa versão anterior do Ponte, que ainda não guarda projetos. Atualize o Ponte no computador principal e tente de novo.";

/// What a person is told when the main computer does not store the library
/// settings (the holidays shared by every computer).
pub(crate) const HOST_WITHOUT_SETTINGS: &str = "O computador principal está numa versão anterior do Ponte, que ainda não guarda os feriados do acervo. Atualize o Ponte no computador principal e tente de novo.";

/// What a person is told when the main computer does not store categories.
pub(crate) const HOST_WITHOUT_CATEGORIES: &str = "O computador principal está numa versão anterior do Ponte, que ainda não guarda categorias. Atualize o Ponte no computador principal e tente de novo.";

/// What a person is told when the main computer does not store the
/// proposals of the AI.
pub(crate) const HOST_WITHOUT_PROPOSALS: &str = "O computador principal está numa versão anterior do Ponte, que ainda não guarda as propostas da IA. Atualize o Ponte no computador principal e tente de novo.";

/// What a person is told when the main computer cannot store recursos.
pub(crate) const HOST_WITHOUT_RESOURCES: &str = "O computador principal está numa versão anterior do Ponte, que ainda não guarda recursos. Atualize o Ponte no computador principal e tente de novo.";

// Captures and file bundles make some variants large. A change is built,
// sent and stored once, so boxing them would only add noise at every call.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum IntranetMutation {
    ImportCapture {
        capture: Capture,
    },
    ImportBundle {
        capture: Capture,
        files: Vec<FileInput>,
    },
    SaveNote {
        document_id: i64,
        note: String,
        expected_version: Option<i64>,
    },
    SaveDraft {
        document_id: i64,
        capture_id: i64,
        kind: String,
        body: String,
        materials: Vec<Source>,
        #[serde(default)]
        provenance: Option<DraftProvenance>,
    },
    SaveAnalysis {
        document_id: i64,
        analysis: Analysis,
    },
    SaveTask {
        task: Task,
        expected_version: Option<i64>,
        /// The writer chose NO project: for a saved task it is the explicit
        /// removal of the link (an empty `project_uid` alone only means that
        /// the writer did not touch it, or never saw it, and the stored link
        /// is kept); for a new subtask it is the choice of not taking the
        /// project of its parent. Absent (a queue or a request written by an
        /// older Ponte): false. Ignored when the task names a project.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        no_project: bool,
    },
    /// Moves a task to another document, or to none, keeping everything
    /// else about it (id, attachments, checklist, history). Never a side
    /// effect of `SaveTask`, which refuses a changed link.
    RelinkTask {
        task_id: i64,
        document_id: Option<i64>,
        expected_version: Option<i64>,
    },
    SaveWorkContext {
        document_id: i64,
        value: WorkContext,
        expected_version: Option<i64>,
    },
    SavePageText {
        file_id: i64,
        page: u32,
        value: PageText,
    },
    AddDocumentLink {
        source: i64,
        target: i64,
        kind: String,
        reason: String,
    },
    SetLinkActive {
        id: i64,
        active: bool,
    },
    TrashItem {
        kind: String,
        id: i64,
    },
    RestoreItem {
        kind: String,
        id: i64,
    },
    DeleteDocument {
        id: i64,
    },
    SaveSaiopAttendance {
        attendance: crate::saiop::SaiopAttendance,
        expected_version: Option<i64>,
    },
    ImportSaiopBatch {
        file_name: String,
        file_sha256: String,
        sheet_name: String,
        items: Vec<(
            crate::saiop::SaiopAttendance,
            crate::saiop::RawSpreadsheetRow,
        )>,
    },
    UndoSaiopBatch {
        batch_id: i64,
    },
    /// Permanent removal of one atendimento (and its attachments); there is
    /// no trash for atendimentos.
    DeleteSaiopAttendance {
        id: i64,
    },
    /// A task created from an atendimento and its record in the
    /// atendimento's timeline, written together (`task` is `None` when the
    /// atendimento has no document: only the timeline changes).
    CreateTaskForSaiop {
        attendance_id: i64,
        task: Option<Task>,
        title: String,
        expected_version: Option<i64>,
    },
    AddAttachment {
        owner_kind: String,
        owner_id: i64,
        name: String,
        description: String,
        data_base64: String,
    },
    UpdateAttachment {
        id: i64,
        description: String,
    },
    /// Permanent removal of an attachment (atendimentos have no trash).
    DeleteAttachment {
        id: i64,
    },
    /// Permanent removal of an item that sat in the trash past its time.
    PurgeTrash {
        kind: String,
        id: i64,
    },
    /// Work templates, instruction blocks and examples are addressed by
    /// uid, so these need no number translation.
    SaveTemplate {
        template: crate::work_templates::WorkTemplate,
        expected_version: Option<i64>,
    },
    SetTemplateStatus {
        uid: String,
        status: crate::work_templates::Status,
        /// What the publisher saw (draft number, block versions); absent
        /// from older computers and for archiving.
        #[serde(default)]
        plan: Option<crate::work_templates::PublishPlan>,
        expected_version: Option<i64>,
    },
    DeleteTemplate {
        uid: String,
    },
    SaveInstructionBlock {
        block: crate::work_templates::InstructionBlock,
        expected_version: Option<i64>,
    },
    SetBlockStatus {
        uid: String,
        status: crate::work_templates::Status,
        expected_version: Option<i64>,
    },
    DeleteBlock {
        uid: String,
    },
    SaveExample {
        example: crate::work_templates::Example,
        expected_version: Option<i64>,
    },
    DeleteExample {
        uid: String,
    },
    /// What one AI generation used (its document and capture numbers are
    /// translated like a draft's).
    RecordGeneration {
        record: crate::work_templates::GenerationRecord,
    },
    /// Text of a file attached to an example: extracted by the computer
    /// holding the library, or confirmed by a person.
    ExtractAttachmentText {
        attachment_id: i64,
    },
    ReviewAttachmentText {
        attachment_id: i64,
        text: String,
    },
    /// Recursos and their uses are addressed by uid; a use's document,
    /// atendimento and task numbers are translated like any other change's.
    SaveResource {
        resource: crate::resources::Resource,
        expected_version: Option<i64>,
    },
    DeleteResource {
        uid: String,
        /// The version the person saw; a newer one makes the delete a
        /// conflict instead of removing someone else's change. Absent from
        /// older computers.
        #[serde(default)]
        expected_version: Option<i64>,
    },
    SaveResourceUse {
        item: crate::resources::ResourceUse,
        expected_version: Option<i64>,
    },
    DeleteResourceUse {
        uid: String,
        #[serde(default)]
        expected_version: Option<i64>,
    },
    /// Categories are addressed by uid. Archiving is a save with the flag
    /// changed; the categories of a document travel in `SaveWorkContext`, and
    /// those of a task in `SaveTask`.
    SaveCategory {
        category: crate::categories::Category,
        #[serde(default)]
        expected_version: Option<i64>,
    },
    /// Takes the category off every task and document that has it too.
    DeleteCategory {
        uid: String,
        #[serde(default)]
        expected_version: Option<i64>,
    },
    /// Projects are addressed by uid. Archiving is a save with the status
    /// `arquivado`; the project of a task travels in `SaveTask`.
    SaveProject {
        project: crate::projects::Project,
        #[serde(default)]
        expected_version: Option<i64>,
    },
    /// Takes the project off every task that has it too (the tasks stay).
    DeleteProject {
        uid: String,
        #[serde(default)]
        expected_version: Option<i64>,
    },
    /// A library setting (the holidays). Never a conflict: the change applied
    /// last wins. With `seed`, it is the one-time hand-over of what a device
    /// kept before the setting lived in the library: every replica applies it
    /// only when the key is absent (an empty value counts as present), so it
    /// can never overwrite what another device already shared, however late
    /// it is replayed.
    SaveSetting {
        key: String,
        value: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        seed: bool,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum MutationReply {
    Receipt(ImportReceipt),
    Id(i64),
    SaiopBatch(crate::saiop::SaiopImportBatch),
    Counts(usize, usize),
    Unit,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OutboxEntry {
    pub id: i64,
    pub created_at: String,
    pub actor: String,
    pub label: String,
    pub mutation: IntranetMutation,
    /// The item as it was before the offline edit (same variant as
    /// `mutation`). It is the common ancestor for a field-by-field merge.
    #[serde(default)]
    pub base: Option<IntranetMutation>,
    /// Stable identity of the change, so a transport copy can say whether
    /// it already incorporates it (shared-folder mode).
    #[serde(default)]
    pub uid: String,
    /// What the change created here, with this computer's numbers, so that
    /// later changes can be translated to the numbers it gets elsewhere.
    #[serde(default)]
    pub created: Vec<crate::idmap::CreatedId>,
    /// A send of this change may have reached the main computer (its answer
    /// did not come back): it keeps its `uid` for the next send and later
    /// edits of the same item are queued after it, not merged into it.
    #[serde(default)]
    pub attempted: bool,
    /// The identities (`item_ident`) of the rows this change inserted here,
    /// by slot, so that a replay gives the same identity to the row it
    /// inserts for that slot. Local only: never written to a shared file.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub idents: Vec<crate::idents::SlotIdent>,
    /// The proofs of the items the change and its base name, captured here
    /// before it ran (level 2). `None`: queued by an older Ponte (legacy).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refs: Option<crate::idrefs::Refs>,
    /// The version the change leaves its item at here, when that is more
    /// than one past the version it expects: several saves of the same item
    /// merged into this one change (each moved the version here by one), and
    /// its replay must leave the item at the same version, never at a lower
    /// one the screens of this computer have already seen. `None`: the
    /// replay's own step (one past the expected version).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub leaves: Option<i64>,
}

/// How far past its own step a change may leave its item (see
/// [`OutboxEntry::leaves`]): one version per save merged into it. Far more
/// saves of one item than anyone makes between two exchanges; a `leaves`
/// beyond it (or not past the step, or that would overflow a later save)
/// comes from a damaged or hostile copy and is ignored: the replay takes
/// its own step, as a Ponte without the field does.
const MAX_LEAVES_AHEAD: i64 = 1_000_000;

/// The version one replay of `mutation` leaves its item at by itself: one
/// past the version it expects, or 1 for a creation (no version expected,
/// the item has none yet). `None` when that would overflow.
fn one_step(mutation: &IntranetMutation) -> Option<i64> {
    match expected_version_of(mutation) {
        Some(expected) if expected >= 0 => expected.checked_add(1),
        Some(_) => None,
        None => Some(1),
    }
}

/// The `leaves` of a change when it is sound: past the replay's own step
/// and not too far past it ([`MAX_LEAVES_AHEAD`]). Anything else, from
/// this computer or from a peer, is taken as absent. A deletion never has
/// one: the item is gone and no screen holds its version (and the file of
/// format 8 stays the one 0.51 writes for it).
pub(crate) fn sound_leaves(mutation: &IntranetMutation, leaves: Option<i64>) -> Option<i64> {
    use IntranetMutation as M;
    if matches!(
        mutation,
        M::DeleteCategory { .. }
            | M::DeleteProject { .. }
            | M::DeleteResource { .. }
            | M::DeleteResourceUse { .. }
    ) {
        return None;
    }
    let leaves = leaves?;
    let step = one_step(mutation)?;
    (leaves > step && leaves - step <= MAX_LEAVES_AHEAD && version_kind(mutation).is_some())
        .then_some(leaves)
}

/// The version a queued change leaves its item at on the computer that
/// made it: its `leaves`, or one past the version it expects.
fn leaves_of(mutation: &IntranetMutation, leaves: Option<i64>) -> Option<i64> {
    sound_leaves(mutation, leaves).or_else(|| {
        expected_version_of(mutation)
            .filter(|v| *v >= 0)
            .and_then(|v| v.checked_add(1))
    })
}

/// The kind of the version an edit merged by item checks, as
/// [`record_mutation`] names it (the prefix of [`mutation_target_key`]).
fn version_kind(mutation: &IntranetMutation) -> Option<String> {
    mutation_target_key(mutation).and_then(|key| key.split(':').next().map(str::to_owned))
}

/// The version a replay must leave its item at (see [`OutboxEntry::leaves`]).
struct LeavesFloor {
    kind: String,
    /// `None`: a creation that absorbed later saves; it takes the floor only
    /// where the item has no version yet.
    expected: Option<i64>,
    leaves: i64,
}

thread_local! {
    /// Set only while a queued change with [`OutboxEntry::leaves`] is
    /// replayed: [`record_mutation`] of its item (same kind, the version it
    /// expects found) takes it.
    static REPLAY_LEAVES: std::cell::RefCell<Option<LeavesFloor>> =
        const { std::cell::RefCell::new(None) };
}

/// Runs `replay` (the replay of a queued change) so that the change leaves
/// its item at `leaves` when it is applied as made: the same version the
/// computer that made it already shows. A change that does not apply (a
/// conflict) takes nothing, and nothing outlives the call.
pub(crate) fn replaying_to<T>(
    mutation: &IntranetMutation,
    leaves: Option<i64>,
    replay: impl FnOnce() -> T,
) -> T {
    struct Clear;
    impl Drop for Clear {
        fn drop(&mut self) {
            REPLAY_LEAVES.with(|cell| cell.borrow_mut().take());
        }
    }
    let floor = match (version_kind(mutation), sound_leaves(mutation, leaves)) {
        (Some(kind), Some(leaves)) => Some(LeavesFloor {
            kind,
            expected: expected_version_of(mutation),
            leaves,
        }),
        _ => None,
    };
    let _clear = Clear;
    REPLAY_LEAVES.with(|cell| *cell.borrow_mut() = floor);
    replay()
}

/// The version the replay of a queued change must leave this item at, when
/// the change carries one (see [`replaying_to`]); taken once. An edit takes
/// it when the version it expects is the one found (`current`); a creation
/// that absorbed later saves, where the item has no version yet.
fn replay_floor(item_kind: &str, expected_version: Option<i64>, current: i64) -> Option<i64> {
    REPLAY_LEAVES.with(|cell| {
        let mut floor = cell.borrow_mut();
        let matches = floor.as_ref().is_some_and(|f| {
            f.kind == item_kind
                && f.expected == expected_version
                && match expected_version {
                    Some(expected) => expected == current,
                    None => current == 0,
                }
        });
        if matches {
            floor.take().map(|f| f.leaves)
        } else {
            None
        }
    })
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SyncConflict {
    pub id: i64,
    pub created_at: String,
    pub actor: String,
    pub item_label: String,
    pub local_summary: String,
    pub host_summary: String,
    pub reason: String,
    pub mutation: IntranetMutation,
    #[serde(default)]
    pub base: Option<IntranetMutation>,
    /// The change refers to an item created without connection that never
    /// reached the team's library: it cannot be applied again, only redone.
    #[serde(default)]
    pub unresolved: bool,
    /// For the edit of a manual record: the request ids of the record it was
    /// written against, so that it is never applied again by number to
    /// another record (see `Store::revalidated_manual_edit`). Local to this
    /// library, like the whole conflict.
    #[serde(default)]
    pub identity: Vec<String>,
    /// The `uid` of the change the card holds (empty on cards of older
    /// versions): a change already held by a card here is not carded again
    /// (the same older copy merged twice, or seen again from a cloud cache).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub mutation_uid: String,
    /// When the person resolved it (empty: still waiting). A resolved card
    /// is kept, hidden, for a while ([`RESOLVED_KEPT`], [`RESOLVED_DAYS`])
    /// only so that the same refused change, met again in an old copy, does
    /// not come back as a new card.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub resolved_at: String,
    /// The proofs of `mutation` and `base` as they were captured, in that
    /// frame (F3.0b, v2 §2.7); `None` on older cards.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refs: Option<crate::idrefs::Refs>,
}

/// How many resolved cards are remembered, and for how long.
const RESOLVED_KEPT: usize = 1_000;
const RESOLVED_DAYS: i64 = 180;

/// The `uid`s of the changes this library already holds a card for,
/// waiting or resolved.
fn carded_uids(conn: &Connection) -> Result<std::collections::BTreeSet<String>> {
    let mut out = std::collections::BTreeSet::new();
    let mut statement = conn.prepare("SELECT payload FROM offline_conflicts")?;
    let rows = statement.query_map([], |r| r.get::<_, Vec<u8>>(0))?;
    for row in rows {
        if let Some(held) = unseal(&row?)
            .ok()
            .and_then(|b| serde_json::from_slice::<SyncConflict>(&b).ok())
        {
            if !held.mutation_uid.is_empty() {
                out.insert(held.mutation_uid);
            }
        }
    }
    Ok(out)
}

/// Marks a card resolved (kept hidden, see [`SyncConflict::resolved_at`])
/// and forgets the resolved cards beyond the limits; a card of an older
/// version, without the change's `uid`, has nothing to remember and goes.
/// A resolved card keeps no file: only what tells its change apart
/// (`revisao-f3-1b2.md` finding 6).
pub(crate) fn retire_conflict(conn: &Connection, id: i64) -> Result<()> {
    crate::phoneops::card_retired(conn, id)?;
    let blob: Option<Vec<u8>> = conn
        .query_row(
            "SELECT payload FROM offline_conflicts WHERE id=?1",
            [id],
            |r| r.get(0),
        )
        .optional()?;
    let card = blob
        .and_then(|b| unseal(&b).ok())
        .and_then(|b| serde_json::from_slice::<SyncConflict>(&b).ok());
    match card {
        Some(mut card) if !card.mutation_uid.is_empty() => {
            card.resolved_at = now_iso();
            if let IntranetMutation::AddAttachment { data_base64, .. } = &mut card.mutation {
                data_base64.clear();
            }
            conn.execute(
                "UPDATE offline_conflicts SET payload=?1 WHERE id=?2",
                params![seal(&serde_json::to_vec(&card)?)?, id],
            )?;
        }
        _ => {
            conn.execute("DELETE FROM offline_conflicts WHERE id=?1", [id])?;
        }
    }
    let cutoff = (Utc::now() - chrono::Duration::days(RESOLVED_DAYS))
        .to_rfc3339_opts(SecondsFormat::Millis, true);
    let mut resolved: Vec<(i64, String)> = Vec::new();
    let mut statement = conn.prepare("SELECT id,payload FROM offline_conflicts")?;
    let rows = statement.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?)))?;
    for row in rows {
        let (id, blob) = row?;
        if let Some(held) = unseal(&blob)
            .ok()
            .and_then(|b| serde_json::from_slice::<SyncConflict>(&b).ok())
        {
            if !held.resolved_at.is_empty() {
                resolved.push((id, held.resolved_at));
            }
        }
    }
    resolved.sort_by(|a, b| b.1.cmp(&a.1));
    for (index, (id, at)) in resolved.iter().enumerate() {
        if index >= RESOLVED_KEPT || *at < cutoff {
            conn.execute("DELETE FROM offline_conflicts WHERE id=?1", [id])?;
        }
    }
    Ok(())
}

/// What the person can do when a copy could not be kept aside, from the
/// cause the system gave.
fn archive_advice(error: &anyhow::Error, path: &std::path::Path) -> String {
    let folder = path
        .parent()
        .map(|p| p.display().to_string())
        .unwrap_or_default();
    let io = error
        .chain()
        .find_map(|e| e.downcast_ref::<std::io::Error>());
    match io {
        Some(e)
            if e.kind() == std::io::ErrorKind::StorageFull
                || matches!(e.raw_os_error(), Some(28 | 39 | 112)) =>
        {
            "Falta espaço no disco: libere espaço e sincronize de novo.".to_owned()
        }
        Some(e) if e.kind() == std::io::ErrorKind::PermissionDenied => format!(
            "A pasta {folder} não permite gravar: confira as permissões dela (ou se outro programa está com o arquivo aberto) e sincronize de novo."
        ),
        _ if error.to_string().contains("Já existe um arquivo em") => format!(
            "Outro arquivo ocupa o nome da cópia em {folder}: mova-o para outro lugar (sem apagá-lo antes de conferir o que ele tem) e sincronize de novo."
        ),
        _ => format!(
            "Confira o espaço livre e as permissões da pasta {folder} e sincronize de novo."
        ),
    }
}

/// Stores a conflict card, unless one for the same change (`mutation_uid`)
/// is already here. Answers the card stored (`None`: one was here). A
/// phone operation that queued the change is refused with that card, in
/// this transaction (adendo §10 rule 4).
pub(crate) fn insert_conflict(conn: &Connection, conflict: &SyncConflict) -> Result<Option<i64>> {
    if !conflict.mutation_uid.is_empty() {
        let mut statement = conn.prepare("SELECT id,payload FROM offline_conflicts")?;
        let rows =
            statement.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?)))?;
        for row in rows {
            let (id, blob) = row?;
            let held: SyncConflict = match unseal(&blob)
                .ok()
                .and_then(|b| serde_json::from_slice(&b).ok())
            {
                Some(held) => held,
                None => continue,
            };
            if held.mutation_uid == conflict.mutation_uid {
                if held.resolved_at.is_empty() {
                    crate::phoneops::bind_card(conn, conflict, id)?;
                }
                return Ok(None);
            }
        }
    }
    conn.execute(
        "INSERT INTO offline_conflicts(created_at,payload) VALUES(?1,?2)",
        params![conflict.created_at, seal(&serde_json::to_vec(conflict)?)?],
    )?;
    let id = conn.last_insert_rowid();
    crate::phoneops::bind_card(conn, conflict, id)?;
    Ok(Some(id))
}

/// One field that differs between the host and the offline edit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FieldDiff {
    pub label: String,
    pub host: String,
    pub local: String,
    /// What the field was before the offline edit, when known.
    pub base: Option<String>,
}

impl FieldDiff {
    /// Who changed this field relative to the common ancestor.
    pub fn changed_by(&self) -> &'static str {
        match &self.base {
            Some(base) if *base == self.local => "só no computador principal",
            Some(base) if *base == self.host => "só por você",
            Some(_) => "pelos dois lados",
            None => "desconhecido (sem versão anterior registrada)",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConflictResolution {
    Merge,
    KeepLocal,
    KeepHost,
}

enum RpcError {
    Unreachable(String),
    Rejected(String),
}

// A request carries a whole change; it is built and sent once.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum RpcRequest {
    Ping,
    Sync {
        since_revision: Option<i64>,
        /// The epoch of the identities this client holds (V2): the main
        /// computer answers "up to date" only when it is its own.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        known_epoch: String,
    },
    FetchFileBytes {
        file_id: i64,
        capture_id: i64,
    },
    FetchAttachmentBytes {
        id: i64,
    },
    Mutate {
        actor: String,
        mutation: IntranetMutation,
        /// The schema of the sender's library; 0 from a Ponte that does not
        /// send it. The host uses it to keep what the sender cannot see.
        #[serde(default)]
        client_schema: i64,
        /// The history (`generation`) of the main computer the sender last
        /// took its copy from. When it is not the main computer's own, the
        /// change is refused: it was made against another history. Empty from
        /// a Ponte that does not send it (never refused).
        #[serde(default, skip_serializing_if = "String::is_empty")]
        expected_generation: String,
        /// Identity of this change, made before the first attempt to send
        /// it and kept by the queue. The main computer records it with the
        /// answer, so a change whose answer was lost is not applied twice
        /// when it is sent again. Empty from a Ponte that does not send it.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        mutation_uid: String,
        /// The identities of the rows the change inserted on the sender
        /// (V2): the main computer gives them to the rows it inserts.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        idents: Vec<crate::idents::SlotIdent>,
        /// The proofs of the items the change names, in the sender's frame
        /// (level 2); `None` from a change of an older Ponte.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        refs: Option<crate::idrefs::Refs>,
        /// The version the change leaves its item at on the sender, when
        /// several of its saves were merged into it (see
        /// [`OutboxEntry::leaves`]); `None` from a Ponte that does not send it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        leaves: Option<i64>,
    },
    /// Whether the change sent under this identity was applied (level 2,
    /// adendo §6): asked before a change that may already be there is
    /// checked or resolved again. Answered `Mutated` (its receipt),
    /// `AlreadyApplied` or `NotApplied`.
    ReceiptOf {
        mutation_uid: String,
        /// The identities of the rows the change inserted on the sender:
        /// sent before its rows existed there (its answer lost), the rows it
        /// inserted here take them now.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        idents: Vec<crate::idents::SlotIdent>,
    },
    /// The team protocol V2 (F2b): every request of a Ponte that carries
    /// identities. A main computer of this build answers the five requests
    /// above, sent bare by an older Ponte, with 503 before opening its
    /// library.
    V2 {
        level: u32,
        request: Box<RpcRequest>,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum RpcResponse {
    Pong {
        revision: i64,
        host_member: String,
        documents: usize,
        tasks: usize,
        /// The host's library schema; absent from a Ponte before the recursos.
        #[serde(default)]
        schema_version: i64,
    },
    UpToDate {
        revision: i64,
        /// History of the main computer (empty from one that does not say).
        #[serde(default, skip_serializing_if = "String::is_empty")]
        generation: String,
        /// The epoch of the main computer's identities (V2).
        #[serde(default, skip_serializing_if = "String::is_empty")]
        epoch: String,
        /// The level of format 9 the main computer speaks (V2).
        #[serde(default, skip_serializing_if = "is_zero_level")]
        level: u32,
    },
    Snapshot(Box<CabinetSnapshot>),
    FileBytes {
        data_base64: String,
    },
    /// The change sent under this identity was applied before, and the full
    /// answer is gone (receipts are pruned sooner than the record of what was
    /// applied): the sender drops it from its queue instead of sending it
    /// again.
    AlreadyApplied {
        revision: i64,
        /// The bindings the main computer holds for the identities the
        /// request carried (its completion after a fall bound them to the
        /// identities the rows kept there): the sender keeps them, so what
        /// depends here on its own identities follows those rows.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        bound: Vec<crate::idents::Bound>,
    },
    Mutated {
        revision: i64,
        reply: MutationReply,
        snapshot: Box<CabinetSnapshot>,
        /// What the change created, with the numbers of the main computer, as
        /// recorded when it was applied. Present when the change came with an
        /// identity: an answer repeated from the receipt must not derive them
        /// from a library that has moved on since.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        created: Option<Vec<crate::idmap::CreatedId>>,
        /// The identities of the rows the change inserted there (V2).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        idents: Vec<crate::idents::SlotIdent>,
        /// The proof of each item the change created there (level 2).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        proof: Vec<crate::idrefs::Ref>,
    },
    /// The change asked about (`ReceiptOf`) was never applied here.
    NotApplied,
    /// A change of level 2 refused before anything ran because one of its
    /// items could not be proven here (frozen rules 5–7 and 23): the sender
    /// keeps it as a card, never applied again by number.
    ProofRefused {
        message: String,
    },
    Error {
        message: String,
    },
}

/// A failure of the main computer AFTER the effect of a change may have been
/// committed (its log, rekey, receipt or answer): never a refusal of the
/// change. It is answered 503, so the sender keeps the change and asks its
/// receipt next time (frozen rules 10 and 11).
#[derive(Debug)]
struct NotARefusal;

impl std::fmt::Display for NotARefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("O computador principal recebeu a alteração, mas não conseguiu concluir o registro dela agora. Ela continua guardada aqui e é conferida na próxima sincronização; não a repita.")
    }
}

fn not_a_refusal(error: anyhow::Error) -> anyhow::Error {
    error.context(NotARefusal)
}

#[derive(Serialize, Deserialize)]
pub(crate) struct StoredDraftPayload {
    #[serde(default)]
    materials: Vec<Source>,
    kind: String,
    body: String,
    #[serde(default)]
    provenance: Option<DraftProvenance>,
}

/// Why a replacement of the library was rolled back: a change was queued
/// meanwhile (by the window or by the process serving the browser) on the
/// library about to be replaced. The next synchronization redoes it.
/// What a main computer before 0.23.6 answers to a message it cannot read:
/// from an older version, it does not know a newer kind of change. From
/// 0.23.6 on, the answer names the version (`host_cannot_read`), so a
/// message that a current main computer cannot read is a plain refusal.
/// Starts the notice that asks the person to confirm before this library is
/// replaced by another history (a folder being joined, a main computer that
/// went back to an older copy); the window shows what follows it.
const CONFIRM_REPLACE: &str = "[confirmar-substituicao]";
/// Every kind of item an incoming copy of the library replaces: the field of
/// the snapshot that carries it (`templates.blocks` for a nested one), its
/// table, its name (one, many) and whether the question of a first exchange
/// names it (the others are parts of the ones named, counted together when
/// nothing named is there).
pub(crate) const LIBRARY_INVENTORY: &[(&str, &str, &str, &str, bool)] = &[
    ("documents", "documents", "documento", "documentos", true),
    (
        "captures",
        "captures",
        "versão de documento",
        "versões de documentos",
        false,
    ),
    (
        "requests",
        "requests",
        "pedido de importação",
        "pedidos de importação",
        false,
    ),
    (
        "notes",
        "notes",
        "versão de nota",
        "versões de notas",
        false,
    ),
    ("drafts", "drafts", "minuta", "minutas", false),
    ("analyses", "analyses", "análise", "análises", false),
    ("tasks", "tasks", "tarefa", "tarefas", true),
    (
        "work_contexts",
        "work_context",
        "contexto de trabalho",
        "contextos de trabalho",
        false,
    ),
    ("files_meta", "files", "PDF", "PDFs", false),
    (
        "page_texts",
        "page_text",
        "página reconhecida",
        "páginas reconhecidas",
        false,
    ),
    (
        "document_links",
        "document_links",
        "ligação entre documentos",
        "ligações entre documentos",
        false,
    ),
    (
        "trash",
        "trash",
        "item na lixeira",
        "itens na lixeira",
        true,
    ),
    (
        "capture_refs",
        "capture_refs",
        "referência",
        "referências",
        false,
    ),
    (
        "saiop_batches",
        "saiop_batches",
        "lote de atendimentos",
        "lotes de atendimentos",
        true,
    ),
    (
        "saiop_attendances",
        "saiop_attendances",
        "atendimento",
        "atendimentos",
        true,
    ),
    ("attachments", "attachments", "anexo", "anexos", false),
    (
        "templates.templates",
        "work_templates",
        "modelo",
        "modelos",
        true,
    ),
    (
        "templates.template_versions",
        "work_template_versions",
        "versão de modelo",
        "versões de modelos",
        false,
    ),
    (
        "templates.blocks",
        "instruction_blocks",
        "instrução",
        "instruções",
        true,
    ),
    (
        "templates.block_versions",
        "instruction_block_versions",
        "versão de instrução",
        "versões de instruções",
        false,
    ),
    (
        "templates.examples",
        "template_examples",
        "exemplo de modelo",
        "exemplos de modelos",
        true,
    ),
    (
        "templates.generations",
        "draft_generations",
        "registro de geração",
        "registros de geração",
        false,
    ),
    (
        "templates.attachment_texts",
        "attachment_texts",
        "texto de anexo",
        "textos de anexos",
        false,
    ),
    (
        "resources.resources",
        "resources",
        "recurso",
        "recursos",
        true,
    ),
    (
        "resources.uses",
        "resource_uses",
        "uso de recurso",
        "usos de recursos",
        true,
    ),
    ("categories", "categories", "categoria", "categorias", true),
    (
        "settings",
        "library_settings",
        "configuração do acervo (como os feriados)",
        "configurações do acervo (como os feriados)",
        true,
    ),
    ("projects", "projects", "projeto", "projetos", true),
];

/// Fields of the snapshot that are bookkeeping of the exchange, not items.
#[cfg(test)]
pub(crate) const SNAPSHOT_BOOKKEEPING: &[&str] = &[
    "revision",
    "item_versions",
    "team_events",
    "schema_version",
    "generation",
    // The identities of the items above and their epoch (format 9, team
    // V2): never items of their own.
    "idents",
    "ident_epoch",
];

/// Exchanges dispatched and not finished in this process: synchronizations
/// running on the worker thread, and requests a main computer of this
/// process is still answering. Counted where the work runs, so nothing the
/// window does (saving another mode, stopping the main computer) hides it.
static SYNCS_IN_FLIGHT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static HOST_REQUESTS_IN_FLIGHT: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

/// Held while one dispatched exchange runs.
pub(crate) struct InFlight(&'static std::sync::atomic::AtomicUsize);

impl InFlight {
    #[cfg_attr(not(feature = "desktop"), allow(dead_code))]
    pub(crate) fn sync() -> Self {
        SYNCS_IN_FLIGHT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Self(&SYNCS_IN_FLIGHT)
    }
    pub(crate) fn host_request() -> Self {
        HOST_REQUESTS_IN_FLIGHT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Self(&HOST_REQUESTS_IN_FLIGHT)
    }
}

impl Drop for InFlight {
    fn drop(&mut self) {
        self.0.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

/// Synchronizations of this process still running.
pub fn syncs_in_flight() -> usize {
    SYNCS_IN_FLIGHT.load(std::sync::atomic::Ordering::SeqCst)
}

/// Requests a main computer of this process is still answering (also after
/// it was stopped, until they end).
pub fn host_requests_in_flight() -> usize {
    HOST_REQUESTS_IN_FLIGHT.load(std::sync::atomic::Ordering::SeqCst)
}

/// Starts a reply that the replacement was stopped because its safety copy
/// is not a good one; "Substituir mesmo assim" goes on.
pub const CONFIRM_BAD_COPY: &str = "[confirmar-copia-ruim]";

/// Said when a first-time client would contact its main computer before the
/// replacement of its library was confirmed.
pub const JOIN_PENDING: &str = "A substituição do acervo deste computador pelo do computador principal ainda não foi confirmada; até lá o Ponte não fala com o computador principal (nem para testar a conexão). Confirme ou cancele em Ajustes ▸ Equipe e sincronização.";

/// Said when an exchange is asked of a library open only to be looked at.
pub const TRANSPORT_OFF: &str = "Este acervo está aberto só para olhar (não é o acervo em uso neste computador): ele não sincroniza nem atende outros computadores. Para sincronizá-lo, use-o como acervo deste computador em Ajustes ▸ Cópia de segurança.";

/// The note kept beside the library file by [`Store::host_generation`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct GenerationNote {
    generation: String,
    /// The highest revision answered under `generation`.
    revision: i64,
    /// Ids this library had before (the last ones), so a file that still
    /// carries one of them is recognized as an older file.
    #[serde(default)]
    previous: Vec<String>,
}

enum GenerationVerdict {
    Keep,
    Adopt,
    Rotate,
}

/// Whether the library is still the one the note was written for. `fresh` reads
/// the revision once more, only when the first reading is below the note's.
fn judge_generation(
    stored: Option<&str>,
    note: Option<&GenerationNote>,
    revision: i64,
    fresh: impl FnOnce() -> i64,
) -> GenerationVerdict {
    match (stored, note) {
        (None, _) => GenerationVerdict::Rotate,
        (Some(_), None) => GenerationVerdict::Keep,
        (Some(own), Some(n)) if own == n.generation => {
            if revision >= n.revision || fresh() >= n.revision {
                GenerationVerdict::Keep
            } else {
                GenerationVerdict::Rotate
            }
        }
        (Some(own), Some(n)) if n.previous.iter().any(|p| p == own) => GenerationVerdict::Rotate,
        (Some(_), Some(_)) => GenerationVerdict::Adopt,
    }
}

/// One lock per library file (the notes of two libraries never wait for each
/// other).
fn generation_lock(path: Option<&std::path::Path>) -> Arc<std::sync::Mutex<()>> {
    static LOCKS: std::sync::Mutex<BTreeMap<String, Arc<std::sync::Mutex<()>>>> =
        std::sync::Mutex::new(BTreeMap::new());
    let key = path.map(|p| p.display().to_string()).unwrap_or_default();
    let mut locks = LOCKS.lock().unwrap_or_else(|e| e.into_inner());
    locks.entry(key).or_default().clone()
}

/// Writes the note beside its place and renames it over: a reader sees the
/// old note or the new one, never half of one.
fn write_generation_note(path: &std::path::Path, note: &GenerationNote) -> bool {
    let Ok(text) = serde_json::to_vec(note) else {
        return false;
    };
    let temp = PathBuf::from(format!(
        "{}.tmp-{}",
        path.display(),
        uuid::Uuid::new_v4().simple()
    ));
    let done = std::fs::write(&temp, text).is_ok() && std::fs::rename(&temp, path).is_ok();
    if !done {
        let _ = std::fs::remove_file(&temp);
    }
    done
}

/// Whether a copy of the library made before a replacement opens and passes
/// SQLite's own check.
fn backup_checks_out(path: &std::path::Path) -> bool {
    let ok =
        rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .and_then(|conn| conn.query_row("PRAGMA quick_check", [], |r| r.get::<_, String>(0)))
            .is_ok_and(|answer| answer == "ok");
    // Opening a copy in WAL mode may leave its (empty) side files behind.
    for suffix in ["-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
    }
    ok
}

/// What the main computer keeps of an applied change: the answer it gave and
/// what the change created, with its own numbers at that moment.
#[derive(Serialize, Deserialize)]
pub(crate) struct StoredReceipt {
    reply: MutationReply,
    #[serde(default)]
    created: Option<Vec<crate::idmap::CreatedId>>,
    /// The identities the change's rows were given (V2).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    idents: Vec<crate::idents::SlotIdent>,
    /// The proof of each item it created (level 2; none in older receipts).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    proof: Vec<crate::idrefs::Ref>,
}

/// How long, and how many, answers to applied changes the main computer keeps.
const RECEIPT_DAYS: i64 = 30;
const RECEIPT_LIMIT: i64 = 5000;
/// Receipts are pruned at most this often (seconds) in one process.
const PRUNE_EVERY_SECS: i64 = 3600;

/// Whether the receipts are due for pruning at `now` (unix seconds); asking
/// marks the moment, so the answer is yes once per interval.
fn prune_is_due(last_pruned: &std::sync::atomic::AtomicI64, now: i64) -> bool {
    let last = last_pruned.load(std::sync::atomic::Ordering::SeqCst);
    let due = last == 0 || now < last || now - last >= PRUNE_EVERY_SECS;
    if due {
        last_pruned.store(now, std::sync::atomic::Ordering::SeqCst);
    }
    due
}

/// The compact record of applied identities (no answer) is kept far longer.
const APPLIED_DAYS: i64 = 365;
const APPLIED_LIMIT: i64 = 500_000;

/// Whether a change identity sent by a client is one the main computer keeps
/// answers for (a uuid, as the queue makes them).
fn valid_mutation_uid(uid: &str) -> bool {
    (8..=64).contains(&uid.len()) && uid.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// The card of a queued change an older Ponte sent under no identity of its
/// own and whose answer was lost: whether it was applied is unknown.
const UNCERTAIN_STATE: &str = "Esta alteração foi enviada por uma versão anterior do Ponte, sem identificação própria, e a resposta do computador principal não chegou: não há como saber se ela foi aplicada lá. Ela não foi enviada de novo; confira o item e refaça a alteração, se ainda for preciso.";

/// The card of a queued change made after another change of the same item
/// that became a card in the same exchange.
const AFTER_A_CARD: &str = "Uma alteração anterior deste mesmo item não pôde ser aplicada e ficou em Conflitos de edição; esta, feita depois dela, também não foi aplicada, para não gravar sobre o que outro aparelho mudou. Confira as duas e refaça o que ainda for preciso.";

/// What the main computer answers to a change made against another history
/// (its library was replaced by a backup): the change is kept in the sender's
/// queue and the next synchronization asks the person what to do.
const HISTORY_CHANGED: &str = "O acervo do computador principal mudou de história (uma cópia de segurança foi restaurada, por exemplo). A alteração não foi aplicada; ela fica guardada neste computador até você decidir na próxima sincronização.";

const HOST_TOO_OLD: &str = "Formato de mensagem incompatível com o anfitrião.";

/// What a client of this build is told by a main computer of an older
/// Ponte, which cannot read the team protocol V2: it waits, its queue kept.
pub(crate) const HOST_WITHOUT_IDENTS: &str = "O computador principal está numa versão anterior do Ponte, que ainda não guarda a identidade dos itens. Atualize o Ponte no computador principal; as alterações continuam guardadas aqui.";

/// What a main computer of this build answers (503, before changing
/// anything) while its own library is still at schema 21.
pub(crate) const HOST_NOT_UPDATED: &str = "O computador principal ainda não terminou de atualizar o acervo dele (falta espaço ou a atualização parou; o aviso aparece na janela dele). Aguarde o computador principal concluir a atualização; as alterações continuam guardadas aqui.";

/// What a main computer of this build answers (503, before opening its
/// library) to a request of an older Ponte, sent without the protocol V2.
pub(crate) const LEGACY_REFUSED: &str = "O computador principal foi atualizado para uma versão nova do Ponte. Atualize o Ponte neste computador para voltar a sincronizar; as alterações continuam guardadas aqui.";

/// What a main computer of this build answers (503, before opening its
/// library) to a request of the protocol V2 below its level (F2b).
pub(crate) const LEVEL_REFUSED: &str = "O computador principal foi atualizado para uma versão nova do Ponte, que exige a mesma versão nos outros computadores. Atualize o Ponte neste computador para voltar a sincronizar; as alterações continuam guardadas aqui.";

const HOST_CANNOT_READ_START: &str = "O computador principal não entendeu esta mensagem";

fn host_cannot_read() -> String {
    format!(
        "{HOST_CANNOT_READ_START} (Ponte {}). Atualize o Ponte nos dois computadores.",
        env!("CARGO_PKG_VERSION")
    )
}

fn is_resource_mutation(mutation: &IntranetMutation) -> bool {
    matches!(
        mutation,
        IntranetMutation::SaveResource { .. }
            | IntranetMutation::DeleteResource { .. }
            | IntranetMutation::SaveResourceUse { .. }
            | IntranetMutation::DeleteResourceUse { .. }
    )
}

fn is_setting_mutation(mutation: &IntranetMutation) -> bool {
    matches!(mutation, IntranetMutation::SaveSetting { .. })
}

fn is_category_mutation(mutation: &IntranetMutation) -> bool {
    matches!(
        mutation,
        IntranetMutation::SaveCategory { .. } | IntranetMutation::DeleteCategory { .. }
    )
}

/// Records the library schema of the copy this library now holds (see
/// `Store::projects_cache_stale`). Written in the transaction that settles
/// the exchange which made the library that copy.
fn record_cache_schema(tx: &Connection, schema: i64) -> Result<()> {
    tx.execute(
        "INSERT INTO client_cache(id,schema) VALUES(1,?1)
         ON CONFLICT(id) DO UPDATE SET schema=excluded.schema",
        [schema],
    )?;
    Ok(())
}

fn is_project_mutation(mutation: &IntranetMutation) -> bool {
    matches!(
        mutation,
        IntranetMutation::SaveProject { .. } | IntranetMutation::DeleteProject { .. }
    )
}

/// Whether a change carries something only a schema 21 library keeps: a
/// project, or a task that belongs to one.
fn mutation_carries_projects(mutation: &IntranetMutation) -> bool {
    match mutation {
        IntranetMutation::SaveProject { .. } | IntranetMutation::DeleteProject { .. } => true,
        IntranetMutation::SaveTask { task, .. } => !task.project_uid.is_empty(),
        _ => false,
    }
}

/// Whether a change carries something only a schema 17 library keeps: a
/// category, or a task or document context that has categories.
fn mutation_carries_categories(mutation: &IntranetMutation) -> bool {
    match mutation {
        IntranetMutation::SaveCategory { .. } | IntranetMutation::DeleteCategory { .. } => true,
        IntranetMutation::SaveTask { task, .. } => !task.categories.is_empty(),
        IntranetMutation::SaveWorkContext { value, .. } => !value.categories.is_empty(),
        _ => false,
    }
}

/// Whether a change carries something only a schema 16 library keeps.
fn mutation_carries_proposals(mutation: &IntranetMutation) -> bool {
    match mutation {
        IntranetMutation::SaveAnalysis { analysis, .. } => {
            !analysis.facts.is_empty() || analysis.proposals.is_some() || analysis.run.is_some()
        }
        IntranetMutation::SaveTask { task, .. } => !task.proposal_id.is_empty(),
        IntranetMutation::SaveResourceUse { item, .. } => !item.proposal_id.is_empty(),
        IntranetMutation::SaveSaiopAttendance { attendance, .. } => {
            !attendance.proposal_ids.is_empty()
        }
        _ => false,
    }
}

impl Store {
    /// Before a recurso is written through the main computer: refuses, with
    /// nothing queued, when that computer answers and is a Ponte that does
    /// not store recursos. When it cannot be reached the change is queued as
    /// usual (and waits if it turns out to be too old).
    pub(crate) fn ensure_host_stores_resources(&self, cfg: &IntranetConfig) -> Result<()> {
        self.ensure_host_schema(cfg, RESOURCES_SCHEMA, HOST_WITHOUT_RESOURCES)
    }

    pub(crate) fn ensure_host_stores_schedule(&self, cfg: &IntranetConfig) -> Result<()> {
        self.ensure_host_schema(
            cfg,
            SCHEDULE_SCHEMA,
            "Atualize o Ponte no computador principal para sincronizar tarefas.",
        )
    }

    /// The same for the categories.
    pub(crate) fn ensure_host_stores_categories(&self, cfg: &IntranetConfig) -> Result<()> {
        self.ensure_host_schema(cfg, CATEGORIES_SCHEMA, HOST_WITHOUT_CATEGORIES)
    }

    /// The same for the projects.
    pub(crate) fn ensure_host_stores_projects(&self, cfg: &IntranetConfig) -> Result<()> {
        self.ensure_host_schema(cfg, PROJECTS_SCHEMA, HOST_WITHOUT_PROJECTS)
    }

    /// The same for the library settings.
    pub(crate) fn ensure_host_stores_settings(&self, cfg: &IntranetConfig) -> Result<()> {
        self.ensure_host_schema(cfg, SETTINGS_SCHEMA, HOST_WITHOUT_SETTINGS)
    }

    /// The same for what carries the proposals of the AI (an analysis with
    /// facts, proposals or a run; a task, use or atendimento that keeps a
    /// proposal id): an older main computer would drop those fields without
    /// a word.
    pub(crate) fn ensure_host_stores_proposals(&self, cfg: &IntranetConfig) -> Result<()> {
        self.ensure_host_schema(cfg, PROPOSALS_SCHEMA, HOST_WITHOUT_PROPOSALS)
    }

    /// Refuses with `message`, nothing queued, when the main computer answers
    /// and its library schema is below `minimum`. Unreachable, nothing is
    /// refused here: the change waits in the queue and is checked again when
    /// it is sent (see `mutation_carries_proposals`).
    fn ensure_host_schema(&self, cfg: &IntranetConfig, minimum: i64, message: &str) -> Result<()> {
        // No contact from a library open only to be looked at, nor before a
        // first join is confirmed: the change is queued (`remote_mutate`) and
        // checked when it is sent (`send_rpc_tracked`).
        if cfg.mode != IntranetMode::Client
            || self.host_known_unreachable()
            || self.contact_allowed(cfg).is_err()
        {
            return Ok(());
        }
        if let Ok(RpcResponse::Pong { schema_version, .. }) =
            send_rpc_classified(cfg, &RpcRequest::Ping)
        {
            ensure!(schema_version >= minimum, "{message}");
        }
        Ok(())
    }
}

/// What an analysis keeps of the proposals of the AI: its `created_at` and
/// the facts, proposals and run.
type KeptAnalysis = (
    String,
    Vec<crate::model::Fact>,
    Option<crate::model::Proposals>,
    Option<crate::model::AnalysisRun>,
);

fn carry_old_task_fields(old: &Task, value: &mut Task, schema: i64) {
    if schema < SCHEDULE_SCHEMA {
        value.uid = old.uid.clone();
        value.scheduled_start = old.scheduled_start.clone();
        value.scheduled_end = old.scheduled_end.clone();
        value.estimate_minutes = old.estimate_minutes;
        value.parent_task_id = old.parent_task_id;
        value.reminder_offsets_minutes = old.reminder_offsets_minutes.clone();
    }
    if schema < CATEGORIES_SCHEMA {
        value.categories = old.categories.clone();
    }
    if schema < PROJECTS_SCHEMA {
        value.project_uid = old.project_uid.clone();
    }
    if schema < PROPOSALS_SCHEMA && old.title == value.title {
        value.proposal_id = old.proposal_id.clone();
    }
}

/// What a library holds of the proposals of the AI, read before a copy from
/// an older main computer replaces it. Unreadable rows are left out.
#[derive(Default)]
struct KeptProposals {
    /// Analysis id to what it holds.
    analyses: BTreeMap<i64, KeptAnalysis>,
    /// Task id to (document, title, proposal id).
    tasks: BTreeMap<i64, (Option<i64>, String, String)>,
    /// Atendimento id to (reference, subject, proposal ids).
    attendances: BTreeMap<i64, (String, String, Vec<String>)>,
    /// Use uid to proposal id.
    uses: BTreeMap<String, String>,
}

impl KeptProposals {
    fn read(conn: &Connection) -> Self {
        fn rows<T: serde::de::DeserializeOwned>(conn: &Connection, sql: &str) -> Vec<(i64, T)> {
            let Ok(mut statement) = conn.prepare(sql) else {
                return Vec::new();
            };
            let Ok(found) =
                statement.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?)))
            else {
                return Vec::new();
            };
            found
                .filter_map(std::result::Result::ok)
                .filter_map(|(id, blob)| {
                    let plain = unseal(&blob).ok()?;
                    Some((id, serde_json::from_slice::<T>(&plain).ok()?))
                })
                .collect()
        }
        let mut kept = Self::default();
        for (id, a) in rows::<Analysis>(conn, "SELECT id,payload FROM analyses") {
            if !a.facts.is_empty() || a.proposals.is_some() || a.run.is_some() {
                kept.analyses
                    .insert(id, (a.created_at, a.facts, a.proposals, a.run));
            }
        }
        for (id, t) in rows::<Task>(conn, "SELECT id,payload FROM tasks") {
            if !t.proposal_id.is_empty() {
                kept.tasks
                    .insert(id, (t.document_id, t.title, t.proposal_id));
            }
        }
        for (id, a) in
            rows::<crate::saiop::SaiopAttendance>(conn, "SELECT id,payload FROM saiop_attendances")
        {
            if !a.proposal_ids.is_empty() {
                kept.attendances
                    .insert(id, (a.reference_raw, a.subject, a.proposal_ids));
            }
        }
        for (_, u) in
            rows::<crate::resources::ResourceUse>(conn, "SELECT id,payload FROM resource_uses")
        {
            if !u.proposal_id.is_empty() {
                kept.uses.insert(u.uid, u.proposal_id);
            }
        }
        kept
    }

    fn restore_analysis(&self, id: i64, analysis: &mut Analysis) {
        if !analysis.facts.is_empty() || analysis.proposals.is_some() || analysis.run.is_some() {
            return;
        }
        if let Some((created_at, facts, proposals, run)) = self.analyses.get(&id) {
            if *created_at == analysis.created_at {
                analysis.facts = facts.clone();
                analysis.proposals = proposals.clone();
                analysis.run = run.clone();
            }
        }
    }

    fn restore_task(&self, task: &mut Task) {
        if !task.proposal_id.is_empty() {
            return;
        }
        if let Some((document, title, proposal)) = self.tasks.get(&task.id) {
            if *document == task.document_id && *title == task.title {
                task.proposal_id = proposal.clone();
            }
        }
    }

    fn restore_attendance(&self, attendance: &mut crate::saiop::SaiopAttendance) {
        if !attendance.proposal_ids.is_empty() {
            return;
        }
        if let Some((reference, subject, ids)) = self.attendances.get(&attendance.id) {
            if *reference == attendance.reference_raw && *subject == attendance.subject {
                attendance.proposal_ids = ids.clone();
            }
        }
    }

    fn restore_use(&self, item: &mut crate::resources::ResourceUse) {
        if item.proposal_id.is_empty() {
            if let Some(proposal) = self.uses.get(&item.uid) {
                item.proposal_id = proposal.clone();
            }
        }
    }
}

const QUEUE_GREW: &str =
    "Uma alteração foi feita durante a sincronização; ela será concluída na próxima.";

/// Inside the transaction that replaces the library: nothing may be queued
/// besides the changes that were sent (`sent`), or its numbers would refer
/// to a library that no longer exists.
fn ensure_queue_settled(conn: &Connection, sent: &[(i64, String)]) -> Result<()> {
    for queued in queued_identities(conn)? {
        ensure!(sent.contains(&queued), "{QUEUE_GREW}");
    }
    Ok(())
}

/// Inside the adoption of a snapshot of the main computer (V2): the
/// identities of this library are now the main computer's, of `epoch`.
fn adopted_from_host(tx: &Connection, epoch: &str) -> Result<()> {
    if epoch.is_empty() {
        return Ok(());
    }
    crate::idents::set_origin(tx, "adopted", Some("principal"), Some(epoch))
}

/// The last statement of a transaction that commits a verbatim point (the
/// adoption of a copy, a first copy published, the identities taken at the
/// same revision): the library becomes mapped when its identities come from
/// a copy or a main computer (`adopted`/`stamped`), no queued change is
/// without proofs, nothing waits to be translated, and the copy is of level
/// 2 (`level_two`). Idempotent; never unsets (adendo §2, frozen rule 15).
fn settle_mapping(tx: &Connection, level_two: bool) -> Result<()> {
    if !level_two || !crate::idents::has_idents(tx)? || crate::idmap::has_pending(tx)? {
        return Ok(());
    }
    if !matches!(crate::idents::origin(tx)?.0.as_str(), "adopted" | "stamped") {
        return Ok(());
    }
    let mut queued = tx.prepare("SELECT payload FROM offline_outbox")?;
    for blob in queued.query_map([], |r| r.get::<_, Vec<u8>>(0))? {
        let entry: OutboxEntry = serde_json::from_slice(&unseal(&blob?)?)?;
        if entry.refs.is_none() {
            return Ok(());
        }
    }
    crate::idents::set_meta(tx, "mapped", 1)
}

/// Number and uid of every queued change. A change merged into a queued row
/// (the same item edited again) keeps the number but gets a new uid, so the
/// pair tells a row that was sent from one rewritten while it was sent.
fn queued_identities(conn: &Connection) -> Result<Vec<(i64, String)>> {
    let rows = conn
        .prepare("SELECT id,created_at,payload FROM offline_outbox")?
        .query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Vec<u8>>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    rows.into_iter()
        .map(|(id, created_at, blob)| {
            let entry: OutboxEntry = serde_json::from_slice(&unseal(&blob)?)?;
            Ok((id, outbox_uid(&entry.uid, &created_at, id)))
        })
        .collect()
}

/// The uid of a queued change; rows queued by older versions get the same
/// stand-in as `list_offline_outbox`.
fn outbox_uid(uid: &str, created_at: &str, id: i64) -> String {
    if uid.is_empty() {
        format!("legacy-{created_at}-{id}")
    } else {
        uid.to_owned()
    }
}

/// Removes a queued change that was sent, unless it was rewritten meanwhile
/// (then it holds a newer edit and goes with the next exchange).
fn delete_sent_outbox(conn: &Connection, id: i64, uid: &str) -> Result<()> {
    delete_sent_outboxes(conn, &[(id, uid.to_owned())])
}

/// The same for several changes, reading the queue once.
fn delete_sent_outboxes(conn: &Connection, sent: &[(i64, String)]) -> Result<()> {
    let queued = queued_identities(conn)?;
    for (id, uid) in sent {
        if queued.iter().any(|(q, q_uid)| q == id && q_uid == uid) {
            conn.execute("DELETE FROM offline_outbox WHERE id=?1", params![id])?;
            crate::phoneops::bind_sent(conn, uid)?;
        }
    }
    Ok(())
}

/// Stores the network settings (sealed), also inside a caller's transaction.
fn write_intranet_config(conn: &Connection, config: &IntranetConfig) -> Result<()> {
    config.validate()?;
    let payload = seal(&serde_json::to_vec(&config.for_storage())?)?;
    conn.execute(
        "INSERT INTO intranet_config(id,payload) VALUES(1,?1)
         ON CONFLICT(id) DO UPDATE SET payload=excluded.payload",
        [payload],
    )?;
    Ok(())
}

fn now_iso() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

/// The refusal of a change that would be queued without reaching the main
/// computer now, asked for by [`Store::send_only`]: nothing was written,
/// here or there.
#[derive(Debug)]
pub struct WouldQueue;
impl std::fmt::Display for WouldQueue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("A alteração não chegaria agora ao computador principal (ele não respondeu, ou há alterações mais antigas esperando na fila deste computador) e ficaria na fila; nada foi gravado.")
    }
}
impl std::error::Error for WouldQueue {}

/// The words that start the refusal of a save whose version moved after it
/// was read ([`record_mutation`], and the same refusal said by a screen,
/// `edit_check::changed_then`). A screen or a command knows the refusal by
/// them ([`is_edit_conflict`]), here and in an answer of the main computer,
/// which reaches a client only as text.
pub const EDIT_CONFLICT: &str = "Conflito de edição simultânea";

/// Whether `error` is the refusal of a save whose version moved (see
/// [`EDIT_CONFLICT`]).
pub fn is_edit_conflict(error: &anyhow::Error) -> bool {
    format!("{error:#}").contains(EDIT_CONFLICT)
}

/// Records one change to the library. Must run inside the write
/// transaction of every change: checks `expected_version` (fails with the
/// "conflito de edição" message when another computer saved first), bumps
/// the item and library versions and logs a team event (the newest 500 are
/// kept). Each argument is a separate field of the team log, so they stay
/// separate parameters.
#[allow(clippy::too_many_arguments)]
pub(crate) fn record_mutation(
    tx: &Connection,
    actor: &str,
    item_kind: &str,
    item_id: i64,
    expected_version: Option<i64>,
    action: &str,
    document_id: Option<i64>,
    details: &str,
) -> Result<i64> {
    let current = read_version_tx(tx, item_kind, item_id)?;
    if let Some(expected) = expected_version {
        if current.version != expected {
            let who = if current.updated_by.is_empty() {
                "outro integrante"
            } else {
                &current.updated_by
            };
            // The same person uses the same name on every computer and on
            // the phone: "by CARLO" said to CARLO only makes sense as where.
            if !current.updated_by.trim().is_empty()
                && current.updated_by.trim().eq_ignore_ascii_case(actor.trim())
            {
                bail!(
                    "{EDIT_CONFLICT}: este registro já foi atualizado com o seu nome ({}) em outro computador, no celular ou em outra tela (versão #{}, em {}). Atualize ou cancele sua edição para revisar os dados atuais antes de salvar.",
                    who,
                    current.version,
                    crate::labels::datetime(&current.updated_at)
                );
            }
            bail!(
                "{EDIT_CONFLICT}: este registro já foi atualizado por {} (versão #{}). Atualize ou cancele sua edição para revisar os dados atuais antes de salvar.",
                who,
                current.version
            );
        }
    }
    // The replay of several saves merged into one change leaves the item
    // where they left it on the computer that made them.
    let next_version = current
        .version
        .checked_add(1)
        .context("A versão deste registro chegou ao limite e não pode avançar.")?
        .max(replay_floor(item_kind, expected_version, current.version).unwrap_or(0));
    let timestamp = now_iso();
    let actor_clean = if actor.trim().is_empty() {
        "Integrante"
    } else {
        actor.trim()
    };
    let meta = VersionMeta {
        version: next_version,
        updated_by: actor_clean.to_owned(),
        updated_at: timestamp.clone(),
    };
    tx.execute(
        "INSERT INTO item_versions(kind,item_id,version,payload) VALUES(?1,?2,?3,?4)
         ON CONFLICT(kind,item_id) DO UPDATE SET version=excluded.version,payload=excluded.payload",
        params![
            item_kind,
            item_id,
            next_version,
            seal(&serde_json::to_vec(&meta)?)?
        ],
    )?;
    let cab = read_version_tx(tx, "cabinet", 1)?;
    let next_cab = cab.version + 1;
    let cab_meta = VersionMeta {
        version: next_cab,
        updated_by: actor_clean.to_owned(),
        updated_at: timestamp.clone(),
    };
    tx.execute(
        "INSERT INTO item_versions(kind,item_id,version,payload) VALUES('cabinet',1,?1,?2)
         ON CONFLICT(kind,item_id) DO UPDATE SET version=excluded.version,payload=excluded.payload",
        params![next_cab, seal(&serde_json::to_vec(&cab_meta)?)?],
    )?;
    let event = TeamEvent {
        id: 0,
        created_at: timestamp.clone(),
        actor: actor_clean.to_owned(),
        action: action.to_owned(),
        document_id,
        details: details.to_owned(),
    };
    tx.execute(
        "INSERT INTO team_events(created_at,payload) VALUES(?1,?2)",
        params![timestamp, seal(&serde_json::to_vec(&event)?)?],
    )?;
    tx.execute(
        "DELETE FROM team_events WHERE id NOT IN (SELECT id FROM team_events ORDER BY id DESC LIMIT ?1)",
        [MAX_TEAM_EVENTS],
    )?;
    Ok(next_version)
}

/// The kinds of `item_versions` keyed by a row id, with the table whose `id`
/// that row id names. A row id can be given again to another item (a shared
/// folder rebuilds the library from the copy, so a purged top id is reused):
/// a version row left behind for a removed item would describe the next one.
/// Kinds keyed by a uid or a setting key (`version_key`) are not here: those
/// keys are never given to another item.
pub(crate) const ROW_VERSION_KINDS: &[(&str, &str)] = &[
    ("document", "documents"),
    ("note", "documents"),
    ("work_context", "documents"),
    ("capture", "captures"),
    ("draft", "drafts"),
    ("analysis", "analyses"),
    ("page_text", "files"),
    ("task", "tasks"),
    ("attachment", "attachments"),
    ("attachment_text", "attachments"),
    ("document_link", "document_links"),
    ("saiop", "saiop_attendances"),
    ("saiop_batch", "saiop_batches"),
];

/// SQL condition, over `item_versions`, of a version row whose item is gone.
fn orphan_version_condition() -> String {
    ROW_VERSION_KINDS
        .iter()
        .map(|(kind, table)| format!("(kind='{kind}' AND item_id NOT IN (SELECT id FROM {table}))"))
        .collect::<Vec<_>>()
        .join(" OR ")
}

/// Removes the version rows of items that no longer exist (the item and
/// everything that went with it: notes, versions, files, tasks,
/// attachments...). Runs in the transaction that removed them, after
/// `record_mutation`, which writes a version row for the removed item too.
pub(crate) fn forget_orphan_versions(tx: &Connection) -> Result<usize> {
    Ok(tx.execute(
        &format!(
            "DELETE FROM item_versions WHERE {}",
            orphan_version_condition()
        ),
        [],
    )?)
}

/// The uid of a task that reaches this library without one (a copy written
/// before task uids): derived only from what every device that adopts the
/// same copy reads in it (the main computer's generation, empty in a shared
/// folder, and the task's own number, document, title and action), so that
/// all of them give it the same uid instead of a random one each.
pub(crate) fn derived_task_uid(generation: &str, task: &crate::tasks::Task) -> String {
    let mut hash = Sha256::new();
    hash.update(b"ponte:tarefa-sem-uid:1");
    hash.update([0u8]);
    hash.update(generation.as_bytes());
    hash.update([0u8]);
    hash.update(task.id.to_be_bytes());
    hash.update(task.document_id.unwrap_or(0).to_be_bytes());
    hash.update(task.title.as_bytes());
    hash.update([0u8]);
    hash.update(task.action.as_bytes());
    let digest = hash.finalize();
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    uuid::Builder::from_random_bytes(bytes)
        .into_uuid()
        .to_string()
}

/// The revision of the copy the library on `conn` last adopted or
/// published (0: none).
pub(crate) fn synced_revision(conn: &Connection) -> Result<i64> {
    let blob: Option<Vec<u8>> = conn
        .query_row("SELECT payload FROM intranet_config WHERE id=1", [], |r| {
            r.get(0)
        })
        .optional()?;
    Ok(match blob {
        Some(bytes) => serde_json::from_slice::<IntranetConfig>(&unseal(&bytes)?)?.synced_revision,
        None => 0,
    })
}

fn insert_outbox_row(conn: &Connection, entry: &OutboxEntry) -> Result<()> {
    conn.execute(
        "INSERT INTO offline_outbox(created_at,payload) VALUES(?1,?2)",
        params![entry.created_at, seal(&serde_json::to_vec(entry)?)?],
    )?;
    Ok(())
}

/// What `queue_locally_as` leaves in the queue for an import and then one
/// `AddAttachment` per file stored (`added`: index in `files`, attachment
/// id), written inside the caller's transaction: the same entries, in the
/// same order, with the same content. `capture` is the capture as requested
/// (a manual record still without its number).
pub(crate) fn queue_import_locally(
    tx: &Connection,
    actor: &str,
    capture: &Capture,
    receipt: &ImportReceipt,
    files: &[crate::attachments::AttachmentInput<'_>],
    added: &[(usize, i64)],
) -> Result<()> {
    let frame = crate::idmap::ConnFrame(tx);
    // The rows this transaction inserted (the import opened the log).
    let inserted = crate::idents::logged(tx)?;
    let mut entries = Vec::with_capacity(1 + added.len());
    let import = IntranetMutation::ImportCapture {
        capture: capture.clone(),
    };
    let reply = MutationReply::Receipt(receipt.clone());
    let created = crate::idmap::created_ids(&frame, &import, &reply)?;
    let idents = crate::idents::created_idents(tx, &import, &reply, &inserted)?;
    let refs = crate::idrefs::Refs::capture(tx, &import, None)?;
    entries.push((import, created, idents, refs));
    for (index, id) in added {
        let file = &files[*index];
        let mutation = IntranetMutation::AddAttachment {
            owner_kind: crate::attachments::Owner::Document(receipt.document_id)
                .kind()
                .into(),
            owner_id: receipt.document_id,
            name: file.name.trim().into(),
            description: file.description.trim().into(),
            data_base64: STANDARD.encode(file.data),
        };
        let created = crate::idmap::created_ids(&frame, &mutation, &MutationReply::Id(*id))?;
        let idents =
            crate::idents::created_idents(tx, &mutation, &MutationReply::Id(*id), &inserted)?;
        // Its record exists before the attachment row: proved from this
        // same transaction.
        let refs = crate::idrefs::Refs::capture(tx, &mutation, None)?;
        entries.push((mutation, created, idents, refs));
    }
    for (mutation, created, idents, refs) in entries {
        insert_outbox_row(
            tx,
            &OutboxEntry {
                id: 0,
                created_at: now_iso(),
                actor: actor.to_owned(),
                label: mutation_label(&mutation),
                mutation,
                base: None,
                uid: uuid::Uuid::new_v4().simple().to_string(),
                created,
                attempted: false,
                idents,
                refs,
                leaves: None,
            },
        )?;
    }
    Ok(())
}

/// What `queue_locally_as` leaves in the queue for one `AddAttachment` (the file
/// stored as attachment `attachment_id` of document `document_id`), written
/// inside the caller's transaction: the same entry, with the same content.
pub(crate) fn queue_attachment_locally(
    tx: &Connection,
    actor: &str,
    document_id: i64,
    name: &str,
    description: &str,
    data: &[u8],
    attachment_id: i64,
) -> Result<String> {
    let frame = crate::idmap::ConnFrame(tx);
    let mutation = IntranetMutation::AddAttachment {
        owner_kind: crate::attachments::Owner::Document(document_id)
            .kind()
            .into(),
        owner_id: document_id,
        name: name.trim().into(),
        description: description.trim().into(),
        data_base64: STANDARD.encode(data),
    };
    let created = crate::idmap::created_ids(&frame, &mutation, &MutationReply::Id(attachment_id))?;
    // The rows this transaction inserted (the caller opened the log).
    let inserted = crate::idents::logged(tx)?;
    let idents =
        crate::idents::created_idents(tx, &mutation, &MutationReply::Id(attachment_id), &inserted)?;
    let refs = crate::idrefs::Refs::capture(tx, &mutation, None)?;
    let uid = uuid::Uuid::new_v4().simple().to_string();
    insert_outbox_row(
        tx,
        &OutboxEntry {
            id: 0,
            created_at: now_iso(),
            actor: actor.to_owned(),
            label: mutation_label(&mutation),
            mutation,
            base: None,
            uid: uid.clone(),
            created,
            attempted: false,
            idents,
            refs,
            leaves: None,
        },
    )?;
    Ok(uid)
}

/// The version number of an item inside a transaction; 0 when it never had one.
pub(crate) fn version_of(tx: &Connection, kind: &str, item_id: i64) -> Result<i64> {
    Ok(read_version_tx(tx, kind, item_id)?.version)
}

impl Store {
    /// The versions of the projects, as a snapshot carries them: the ones of
    /// projects that exist and the ones kept for deleted projects (a change
    /// made on top of an older view of a deleted project must not bring it
    /// back).
    pub(crate) fn project_item_versions(&self) -> Result<Vec<(String, i64, VersionMeta)>> {
        let rows = self
            .conn
            .prepare(
                "SELECT item_id,version,payload FROM item_versions WHERE kind='project' ORDER BY item_id",
            )?
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, Vec<u8>>(2)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut out = Vec::with_capacity(rows.len());
        for (item_id, version, blob) in rows {
            let mut meta: VersionMeta = serde_json::from_slice(&unseal(&blob)?)?;
            meta.version = version;
            out.push(("project".to_owned(), item_id, meta));
        }
        Ok(out)
    }
}

fn read_version_tx(tx: &Connection, kind: &str, item_id: i64) -> Result<VersionMeta> {
    let row: Option<(i64, Vec<u8>)> = tx
        .query_row(
            "SELECT version,payload FROM item_versions WHERE kind=?1 AND item_id=?2",
            params![kind, item_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    match row {
        Some((version, blob)) => {
            let mut meta: VersionMeta = serde_json::from_slice(&unseal(&blob)?)?;
            meta.version = version;
            Ok(meta)
        }
        None => Ok(VersionMeta::default()),
    }
}

impl Store {
    pub(crate) fn ensure_intranet(&mut self) -> Result<()> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let had_applied_record: bool = tx.query_row(
            "SELECT count(*) FROM sqlite_master WHERE type='table' AND name='applied_mutations'",
            [],
            |r| r.get::<_, i64>(0),
        )? > 0;
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS intranet_config(
                id INTEGER PRIMARY KEY CHECK(id=1),
                payload BLOB NOT NULL
            );
            CREATE TABLE IF NOT EXISTS item_versions(
                kind TEXT NOT NULL,
                item_id INTEGER NOT NULL,
                version INTEGER NOT NULL,
                payload BLOB NOT NULL,
                PRIMARY KEY(kind,item_id)
            );
            CREATE TABLE IF NOT EXISTS team_events(
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                created_at TEXT NOT NULL,
                payload BLOB NOT NULL
            );
            CREATE TABLE IF NOT EXISTS offline_outbox(
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                created_at TEXT NOT NULL,
                payload BLOB NOT NULL
            );
            CREATE TABLE IF NOT EXISTS offline_conflicts(
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                created_at TEXT NOT NULL,
                payload BLOB NOT NULL
            );
            CREATE TABLE IF NOT EXISTS mutation_receipts(
                uid TEXT PRIMARY KEY,
                created_at TEXT NOT NULL,
                reply BLOB NOT NULL
            );
            CREATE TABLE IF NOT EXISTS applied_mutations(
                uid TEXT PRIMARY KEY,
                created_at TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS mutation_receipts_by_time ON mutation_receipts(created_at);
            CREATE INDEX IF NOT EXISTS applied_mutations_by_time ON applied_mutations(created_at);
            CREATE TABLE IF NOT EXISTS phone_operations(
                operation_id TEXT PRIMARY KEY,
                kind TEXT NOT NULL,
                document_id INTEGER NOT NULL,
                attachment_id INTEGER,
                size INTEGER,
                created_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS import_receipts(
                request_id TEXT PRIMARY KEY,
                manifest TEXT NOT NULL,
                completed_at TEXT NOT NULL,
                state TEXT NOT NULL DEFAULT 'done'
            );
            CREATE TABLE IF NOT EXISTS host_generation(
                id INTEGER PRIMARY KEY CHECK(id=1),
                value TEXT NOT NULL
            );",
        )?;
        // `state` ('done' or 'in_progress': an import of a connected computer
        // whose files are still being sent) came after the table itself.
        let has_state: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('import_receipts') WHERE name='state')",
            [],
            |r| r.get(0),
        )?;
        if !has_state {
            tx.execute(
                "ALTER TABLE import_receipts ADD COLUMN state TEXT NOT NULL DEFAULT 'done'",
                [],
            )?;
        }
        // A library whose receipts predate the compact record (the table is
        // new here) gets the record from them: what they cover must not be
        // forgotten when the full answers are pruned.
        if !had_applied_record {
            tx.execute(
                "INSERT OR IGNORE INTO applied_mutations(uid,created_at)
                 SELECT uid,created_at FROM mutation_receipts",
                [],
            )?;
        }
        crate::idmap::ensure_schema(&tx)?;
        if tx.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))? < 9 {
            tx.pragma_update(None, "user_version", 9)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Network configuration of this computer, memoized until the library
    /// changes (the status bar reads it on every frame).
    pub fn load_intranet_config(&self) -> Result<IntranetConfig> {
        self.cached("intranet_config", || self.load_intranet_config_uncached())
    }
    fn load_intranet_config_uncached(&self) -> Result<IntranetConfig> {
        let blob: Option<Vec<u8>> = self
            .conn
            .query_row("SELECT payload FROM intranet_config WHERE id=1", [], |r| {
                r.get(0)
            })
            .optional()?;
        match blob {
            Some(bytes) => Ok(serde_json::from_slice(&unseal(&bytes)?)?),
            None => Ok(IntranetConfig::default()),
        }
    }

    pub fn save_intranet_config(&mut self, config: &IntranetConfig) -> Result<()> {
        let mut config = config.clone();
        // The unconfirmed origin of this library survives any change of
        // mode (to "Só neste computador" and back included): only a copy of
        // a main computer applied here clears it (`apply_snapshot`), or a
        // first exchange that gave this library a revision.
        let never_exchanged = config.synced_revision == 0 && config.host_generation.is_empty();
        let previous = self.load_intranet_config().ok();
        let was_pending = previous.as_ref().is_some_and(|p| p.join_replaces_items);
        config.join_replaces_items = if !never_exchanged {
            false
        } else if was_pending || config.join_replaces_items {
            true
        } else if config.mode == IntranetMode::Client
            && previous.is_none_or(|p| p.mode != IntranetMode::Client)
        {
            // Becoming a client now: what is here (nothing queued yet) is
            // this library's own, and the first exchange replaces it.
            self.list_offline_outbox()?.is_empty() && self.local_items_summary()?.is_some()
        } else {
            false
        };
        let config = &config;
        write_intranet_config(&self.conn, config)?;
        // Out of the shared-folder mode, this computer's copy of the library
        // (passphrase-protected) has no use and is not left behind.
        if config.mode != IntranetMode::SharedFolder {
            if let Some(path) = self.guard_copy_path() {
                let _ = std::fs::remove_file(path);
            }
        }
        // With nothing waiting to be sent, this library matches the team's
        // (or starts a shared copy): its numbers become the reference.
        crate::idmap::reset_frame_if_settled(&self.conn)?;
        Ok(())
    }

    /// The history of this library as the main computer of the clients: a
    /// random id that changes whenever the library file is replaced by an
    /// older one (a restored backup), so a client can tell "the same library,
    /// moved forward" from "another history that reuses the same numbers".
    ///
    /// It is kept in the library and, beside the library file, in a note with
    /// the highest revision answered so far and the ids it replaced. The
    /// comparison and the update of the two are done one at a time per
    /// library file (a second opening of the same file, a backup for
    /// instance, waits), the note is read before the revision (so a revision
    /// is never older than the note only because it was read first) and it is
    /// written whole or not at all. A library whose id is one the note
    /// replaced, or whose revision is below the note's even when read again,
    /// was replaced by an older file: it gets a new id. An id the note never
    /// heard of (a stale copy of the note brought by the cloud) is adopted,
    /// and a rotation is kept in the library even when the note cannot be
    /// written (the next opening adopts it).
    pub(crate) fn host_generation(&mut self) -> Result<String> {
        let note_path = self
            .conn
            .path()
            .filter(|p| !p.is_empty())
            .map(|db| PathBuf::from(format!("{db}-geracao.json")));
        let lock = generation_lock(note_path.as_deref());
        let _turn = lock.lock().unwrap_or_else(|e| e.into_inner());
        let note: Option<GenerationNote> = note_path
            .as_ref()
            .and_then(|path| serde_json::from_slice(&std::fs::read(path).ok()?).ok());
        let revision = self.cabinet_revision()?;
        let stored: Option<String> = self
            .conn
            .query_row("SELECT value FROM host_generation WHERE id=1", [], |r| {
                r.get(0)
            })
            .optional()?;
        let verdict = judge_generation(stored.as_deref(), note.as_ref(), revision, || {
            self.cabinet_revision().unwrap_or(revision)
        });
        let mut previous = note
            .as_ref()
            .map(|n| n.previous.clone())
            .unwrap_or_default();
        let mut remember = |old: &str| {
            if !old.is_empty() && !previous.iter().any(|p| p == old) {
                previous.push(old.to_owned());
            }
        };
        let adopted = matches!(verdict, GenerationVerdict::Adopt);
        let (generation, rotated) = match (verdict, &stored) {
            (GenerationVerdict::Rotate, old) => {
                if let Some(old) = old {
                    remember(old);
                }
                if let Some(n) = &note {
                    remember(&n.generation);
                }
                (uuid::Uuid::new_v4().simple().to_string(), true)
            }
            (GenerationVerdict::Adopt, Some(own)) => {
                if let Some(n) = &note {
                    remember(&n.generation);
                }
                (own.clone(), false)
            }
            (_, Some(own)) => (own.clone(), false),
            (_, None) => (uuid::Uuid::new_v4().simple().to_string(), true),
        };
        let skip = previous.len().saturating_sub(16);
        let wanted = GenerationNote {
            generation: generation.clone(),
            revision: if rotated || adopted {
                revision
            } else {
                revision.max(note.as_ref().map_or(0, |n| n.revision))
            },
            previous: previous.split_off(skip),
        };
        if let Some(path) = &note_path {
            if note.as_ref() != Some(&wanted) {
                let _ = write_generation_note(path, &wanted);
            }
        }
        // A rotation is a detected rollback: it is kept in the library whether
        // or not the note could be written. The next opening finds an id the
        // note never heard of and adopts it (see `judge_generation`), so a
        // note that cannot be written neither repeats the rotation at every
        // opening nor lets the rollback vanish once the revision catches up.
        if rotated || stored.is_none() {
            self.conn.execute(
                "INSERT INTO host_generation(id,value) VALUES(1,?1)
                 ON CONFLICT(id) DO UPDATE SET value=excluded.value",
                [&generation],
            )?;
        }
        Ok(generation)
    }

    /// The answer given to a change already applied here under `uid`.
    fn mutation_receipt(&self, uid: &str) -> Result<Option<StoredReceipt>> {
        let blob: Option<Vec<u8>> = self
            .conn
            .query_row(
                "SELECT reply FROM mutation_receipts WHERE uid=?1",
                [uid],
                |r| r.get(0),
            )
            .optional()?;
        match blob {
            Some(bytes) => {
                let plain = unseal(&bytes)?;
                match serde_json::from_slice::<StoredReceipt>(&plain) {
                    Ok(receipt) => Ok(Some(receipt)),
                    // A receipt kept as the bare answer: no numbers recorded.
                    Err(_) => Ok(Some(StoredReceipt {
                        reply: serde_json::from_slice(&plain)?,
                        created: None,
                        idents: Vec::new(),
                        proof: Vec::new(),
                    })),
                }
            }
            None => Ok(None),
        }
    }

    /// Keeps the answer given to the change `uid`, so sending it again gets
    /// the same answer instead of applying it again. Old receipts go away:
    /// a lost answer is retried within days, not months.
    fn record_mutation_receipt(&self, uid: &str, receipt: &StoredReceipt) -> Result<()> {
        self.conn.execute(
            "INSERT OR IGNORE INTO mutation_receipts(uid,created_at,reply) VALUES(?1,?2,?3)",
            params![uid, now_iso(), seal(&serde_json::to_vec(receipt)?)?],
        )?;
        // The compact record (identity and moment only) outlives the answer.
        self.conn.execute(
            "INSERT OR IGNORE INTO applied_mutations(uid,created_at) VALUES(?1,?2)",
            params![uid, now_iso()],
        )?;
        // Pruning is not done at every mutation: at most once per
        // `PRUNE_EVERY_SECS` in this process.
        static LAST_PRUNED: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);
        if prune_is_due(&LAST_PRUNED, Utc::now().timestamp()) {
            self.prune_mutation_records()?;
        }
        Ok(())
    }

    /// Drops the full answers older than `RECEIPT_DAYS` (or beyond
    /// `RECEIPT_LIMIT`) and the compact records older than `APPLIED_DAYS` (or
    /// beyond `APPLIED_LIMIT`).
    fn prune_mutation_records(&self) -> Result<()> {
        let moment = |days: i64| {
            (Utc::now() - chrono::Duration::days(days)).to_rfc3339_opts(SecondsFormat::Millis, true)
        };
        self.prune_table("mutation_receipts", &moment(RECEIPT_DAYS), RECEIPT_LIMIT)?;
        self.prune_table("applied_mutations", &moment(APPLIED_DAYS), APPLIED_LIMIT)
    }

    /// Age by the index on the moment, count by a range of row numbers (the
    /// row `limit` places from the newest is looked up once): neither scans
    /// the table.
    fn prune_table(&self, table: &str, cutoff: &str, limit: i64) -> Result<()> {
        self.conn.execute(
            &format!("DELETE FROM {table} WHERE created_at<?1"),
            [cutoff],
        )?;
        let oldest_kept: Option<i64> = self
            .conn
            .query_row(
                &format!("SELECT rowid FROM {table} ORDER BY rowid DESC LIMIT 1 OFFSET ?1"),
                [limit],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(rowid) = oldest_kept {
            self.conn
                .execute(&format!("DELETE FROM {table} WHERE rowid<=?1"), [rowid])?;
        }
        Ok(())
    }

    /// Whether a change sent under `uid` was applied here (kept longer than
    /// its full answer).
    fn mutation_was_applied(&self, uid: &str) -> Result<bool> {
        Ok(self
            .conn
            .query_row(
                "SELECT 1 FROM applied_mutations WHERE uid=?1",
                [uid],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
    }

    /// Notes the history (see [`Store::host_generation`]) when this library
    /// is a main computer. Never prevents opening.
    pub(crate) fn note_host_history(&mut self) {
        if self
            .load_intranet_config()
            .is_ok_and(|cfg| cfg.mode == IntranetMode::Host)
        {
            let _ = self.host_generation();
        }
    }

    /// The settled ID marks (`kind`, highest number) this library keeps for
    /// translating its queue. Read only; the tests of the phone use it to
    /// prove a refused exchange touched nothing.
    pub fn id_marks(&self) -> Result<Vec<(String, i64)>> {
        let mut statement = self
            .conn
            .prepare("SELECT kind,max_id FROM offline_watermark ORDER BY kind")?;
        let rows =
            statement.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub(crate) fn active_actor(&self) -> String {
        if !self.actor_override.is_empty() {
            return self.actor_override.clone();
        }
        self.load_intranet_config()
            .map(|c| c.member_name)
            .unwrap_or_else(|_| "Integrante".into())
    }

    /// Opens this library only to be looked at (`true`): no change leaves it
    /// and no exchange runs, whatever its saved configuration says. A
    /// library takes its sync role back only when it is the one in use.
    pub fn set_transport_off(&mut self, off: bool) {
        self.transport_off = off;
    }

    pub fn transport_off(&self) -> bool {
        self.transport_off
    }

    /// Whether this library may contact the main computer (or the folders)
    /// of `cfg` at all: never when it is open only to be looked at, and
    /// never a main computer before its first join is confirmed (only the
    /// confirmed exchange itself, `sync_from_host_confirmed`, does). Every
    /// path that can reach a principal or a folder asks this first.
    pub fn contact_allowed(&self, cfg: &IntranetConfig) -> Result<()> {
        ensure!(!self.transport_off, TRANSPORT_OFF);
        let stored = self.load_intranet_config().unwrap_or_else(|_| cfg.clone());
        ensure!(!(cfg.join_pending() || stored.join_pending()), JOIN_PENDING);
        Ok(())
    }

    /// The setting of a substituted library's safety copy that is not a good
    /// copy, for the person (drained by the synchronization's report).
    #[cfg_attr(not(feature = "desktop"), allow(dead_code))]
    pub(crate) fn take_replacement_notes(&self) -> Vec<String> {
        std::mem::take(&mut *self.replacement_notes.borrow_mut())
    }

    pub(crate) fn client_config(&self) -> Result<Option<IntranetConfig>> {
        if self.suppress_remote {
            return Ok(None);
        }
        let cfg = self.load_intranet_config()?;
        if cfg.mode.queues_changes() {
            Ok(Some(cfg))
        } else {
            Ok(None)
        }
    }

    pub fn cabinet_revision(&self) -> Result<i64> {
        Ok(read_version_tx(&self.conn, "cabinet", 1)?.version)
    }

    pub fn item_version(&self, kind: &str, item_id: i64) -> Result<VersionMeta> {
        read_version_tx(&self.conn, kind, item_id)
    }

    pub fn list_team_events(&self, limit: usize) -> Result<Vec<TeamEvent>> {
        let mut stmt = self
            .conn
            .prepare("SELECT id,created_at,payload FROM team_events ORDER BY id DESC LIMIT ?1")?;
        let rows = stmt.query_map([limit.min(500) as i64], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Vec<u8>>(2)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, created_at, blob) = row?;
            let mut event: TeamEvent = serde_json::from_slice(&unseal(&blob)?)?;
            event.id = id;
            event.created_at = created_at;
            out.push(event);
        }
        Ok(out)
    }

    pub fn export_snapshot(&self) -> Result<CabinetSnapshot> {
        let revision = self.cabinet_revision()?;
        let documents = self
            .conn
            .prepare(
                "SELECT id,identity_hash,latest_capture_id,last_seen_at FROM documents ORDER BY id",
            )?
            .query_map([], |r| {
                Ok(DocRow {
                    id: r.get(0)?,
                    identity_hash: r.get(1)?,
                    latest_capture_id: r.get(2)?,
                    last_seen_at: r.get(3)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;

        let raw_captures = self
            .conn
            .prepare(
                "SELECT id,document_id,content_hash,payload,created_at FROM captures ORDER BY id",
            )?
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, Vec<u8>>(2)?,
                    r.get::<_, Vec<u8>>(3)?,
                    r.get::<_, String>(4)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut captures = Vec::with_capacity(raw_captures.len());
        for (id, document_id, content_hash, blob, created_at) in raw_captures {
            captures.push(CaptureRow {
                id,
                document_id,
                content_hash,
                capture: serde_json::from_slice(&unseal(&blob)?)?,
                created_at,
            });
        }

        let requests = self
            .conn
            .prepare("SELECT request_id,document_id,capture_id FROM requests ORDER BY request_id")?
            .query_map([], |r| {
                Ok(RequestRow {
                    request_id: r.get(0)?,
                    document_id: r.get(1)?,
                    capture_id: r.get(2)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;

        let raw_notes = self
            .conn
            .prepare("SELECT id,document_id,payload,created_at FROM notes ORDER BY id")?
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, Vec<u8>>(2)?,
                    r.get::<_, String>(3)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut notes = Vec::with_capacity(raw_notes.len());
        for (id, document_id, blob, created_at) in raw_notes {
            notes.push(NoteRow {
                id,
                document_id,
                note: serde_json::from_slice(&unseal(&blob)?)?,
                created_at,
            });
        }

        let raw_drafts = self
            .conn
            .prepare("SELECT id,document_id,capture_id,payload,created_at FROM drafts ORDER BY id")?
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, Vec<u8>>(3)?,
                    r.get::<_, String>(4)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut drafts = Vec::with_capacity(raw_drafts.len());
        for (id, document_id, capture_id, blob, created_at) in raw_drafts {
            let payload: StoredDraftPayload = serde_json::from_slice(&unseal(&blob)?)?;
            drafts.push(DraftRow {
                id,
                document_id,
                capture_id,
                materials: payload.materials,
                kind: payload.kind,
                body: payload.body,
                created_at,
                provenance: payload.provenance,
            });
        }

        let raw_analyses = self
            .conn
            .prepare(
                "SELECT id,document_id,capture_id,payload,created_at FROM analyses ORDER BY id",
            )?
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, Vec<u8>>(3)?,
                    r.get::<_, String>(4)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut analyses = Vec::with_capacity(raw_analyses.len());
        for (id, document_id, capture_id, blob, created_at) in raw_analyses {
            analyses.push(AnalysisRow {
                id,
                document_id,
                capture_id,
                analysis: serde_json::from_slice(&unseal(&blob)?)?,
                created_at,
            });
        }

        let raw_tasks = self
            .conn
            .prepare("SELECT id,document_id,payload FROM tasks ORDER BY id")?
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, Option<i64>>(1)?,
                    r.get::<_, Vec<u8>>(2)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut tasks = Vec::with_capacity(raw_tasks.len());
        for (id, document_id, blob) in raw_tasks {
            let Some(mut task) = crate::tasks::decode_task_or_skip_trashed(&self.conn, id, &blob)?
            else {
                continue;
            };
            task.id = id;
            task.document_id = document_id;
            tasks.push(task);
        }

        let raw_contexts = self
            .conn
            .prepare("SELECT document_id,payload FROM work_context ORDER BY document_id")?
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut work_contexts = Vec::with_capacity(raw_contexts.len());
        for (doc_id, blob) in raw_contexts {
            work_contexts.push((doc_id, serde_json::from_slice(&unseal(&blob)?)?));
        }

        let raw_files = self
            .conn
            .prepare("SELECT id,capture_id,metadata FROM files ORDER BY id")?
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, Vec<u8>>(2)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut files_meta = Vec::with_capacity(raw_files.len());
        for (id, capture_id, blob) in raw_files {
            let mut summary: FileSummary = serde_json::from_slice(&unseal(&blob)?)?;
            summary.id = id;
            files_meta.push(FileMetaRow {
                id,
                capture_id,
                summary,
            });
        }

        let raw_pages = self
            .conn
            .prepare("SELECT file_id,page,payload FROM page_text ORDER BY file_id,page")?
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, u32>(1)?,
                    r.get::<_, Vec<u8>>(2)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut page_texts = Vec::with_capacity(raw_pages.len());
        for (file_id, page, blob) in raw_pages {
            page_texts.push(PageTextRow {
                file_id,
                page,
                value: serde_json::from_slice(&unseal(&blob)?)?,
            });
        }

        let raw_links = self
            .conn
            .prepare("SELECT id,source_id,target_id,active,payload,kind_hash FROM document_links ORDER BY id")?
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, bool>(3)?,
                    r.get::<_, Vec<u8>>(4)?,
                    r.get::<_, Vec<u8>>(5)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut document_links = Vec::with_capacity(raw_links.len());
        for (id, source_id, target_id, active, blob, kind_hash) in raw_links {
            document_links.push(LinkRow {
                id,
                source_id,
                target_id,
                active,
                payload: serde_json::from_slice(&unseal(&blob)?)?,
                kind_hash,
            });
        }

        let trash = self
            .conn
            .prepare("SELECT kind,item_id,document_id,deleted_at FROM trash ORDER BY kind,item_id")?
            .query_map([], |r| {
                Ok(TrashRow {
                    kind: r.get(0)?,
                    item_id: r.get(1)?,
                    document_id: r.get(2)?,
                    deleted_at: r.get(3)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;

        let capture_refs = self
            .conn
            .prepare("SELECT capture_id,owner_kind,owner_id,owner_document FROM capture_refs ORDER BY capture_id,owner_kind,owner_id")?
            .query_map([], |r| {
                Ok(CaptureRefRow {
                    capture_id: r.get(0)?,
                    owner_kind: r.get(1)?,
                    owner_id: r.get(2)?,
                    owner_document: r.get(3)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;

        let raw_versions = self
            .conn
            .prepare(
                // A version row of an item that is gone never travels: the
                // next item given that id would inherit it.
                &format!(
                    "SELECT kind,item_id,version,payload FROM item_versions WHERE NOT ({}) ORDER BY kind,item_id",
                    orphan_version_condition()
                ),
            )?
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, Vec<u8>>(3)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut item_versions = Vec::with_capacity(raw_versions.len());
        for (kind, item_id, version, blob) in raw_versions {
            let mut meta: VersionMeta = serde_json::from_slice(&unseal(&blob)?)?;
            meta.version = version;
            item_versions.push((kind, item_id, meta));
        }

        let raw_attachments = self
            .conn
            .prepare(
                "SELECT id,owner_kind,owner_id,document_id,metadata FROM attachments ORDER BY id",
            )?
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, Option<i64>>(3)?,
                    r.get::<_, Vec<u8>>(4)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut attachments = Vec::with_capacity(raw_attachments.len());
        for (id, owner_kind, owner_id, document_id, blob) in raw_attachments {
            let mut meta: crate::attachments::AttachmentMeta =
                serde_json::from_slice(&unseal(&blob)?)?;
            meta.id = id;
            attachments.push(AttachmentRow {
                id,
                owner_kind,
                owner_id,
                document_id,
                meta,
            });
        }

        let team_events = self.list_team_events(MAX_TEAM_EVENTS as usize)?;
        let saiop_batches = self.list_saiop_batches()?;
        let mut saiop_attendances = Vec::new();
        for att in self.list_saiop_attendances()? {
            let raw_import = self.load_saiop_raw_row(att.id)?;
            let updated_at = att.updated_at.clone();
            saiop_attendances.push(SaiopAttendanceRow {
                attendance: att,
                raw_import,
                updated_at,
            });
        }

        Ok(CabinetSnapshot {
            revision,
            documents,
            captures,
            requests,
            notes,
            drafts,
            analyses,
            tasks,
            work_contexts,
            files_meta,
            page_texts,
            document_links,
            trash,
            capture_refs,
            item_versions,
            team_events,
            saiop_batches,
            saiop_attendances,
            attachments,
            templates: self.export_templates()?,
            resources: self.export_resources()?,
            categories: self.export_categories()?,
            settings: self.export_library_settings()?,
            projects: self.export_projects()?,
            schema_version: crate::storage::FOLDER_CONTENT_SCHEMA,
            generation: String::new(),
            idents: Vec::new(),
            ident_epoch: String::new(),
            id_high: BTreeMap::new(),
        })
    }

    /// Replaces this library with a snapshot of the main computer (or of a
    /// shared folder). PDFs and attachments missing here are fetched through
    /// the two closures and checked by hash; those already present are kept.
    /// This is the way to fill a scratch library (the temporary one of an
    /// exchange): it records no renumber notice, which only a library the
    /// person works in gets (see [`Store::apply_snapshot_and`]).
    pub fn apply_snapshot<F, G>(
        &mut self,
        snapshot: &CabinetSnapshot,
        fetch_pdf: F,
        fetch_attachment: G,
    ) -> Result<()>
    where
        F: Fn(i64, i64) -> Result<Vec<u8>>,
        G: Fn(i64) -> Result<Vec<u8>>,
    {
        self.apply_snapshot_core(
            snapshot,
            fetch_pdf,
            fetch_attachment,
            |_| Ok(()),
            |_| Ok(()),
            false,
            false,
        )
    }

    /// [`Store::apply_snapshot_and`] for a library that has just been created
    /// and is empty (the one mounted from a portable copy in streaming, E4):
    /// the PDFs and attachments are not gathered before the transaction. Each
    /// one is fetched, checked by its hash and sealed at the moment its row
    /// is written, so only one is in memory at a time (the closures are
    /// called in the order the rows are written: the PDFs by id, then the
    /// attachments by id). A failure leaves nothing to keep: the caller
    /// throws the whole library away.
    pub(crate) fn apply_snapshot_streamed<F, G, H>(
        &mut self,
        snapshot: &CabinetSnapshot,
        fetch_pdf: F,
        fetch_attachment: G,
        finish: H,
    ) -> Result<()>
    where
        F: Fn(i64, i64) -> Result<Vec<u8>>,
        G: Fn(i64) -> Result<Vec<u8>>,
        H: FnOnce(&rusqlite::Transaction) -> Result<()>,
    {
        self.apply_snapshot_core(
            snapshot,
            fetch_pdf,
            fetch_attachment,
            |_| Ok(()),
            finish,
            true,
            true,
        )
    }

    /// For each row of `kind` of `snapshot` (its number in the copy), the
    /// number here of the row that holds its identity, when this library
    /// numbers `kind` on its own (it is mapped and adopts the rows of the
    /// kind by identity: [`crate::mapper::plan`]); `None` when it numbers the
    /// kind as the copy does, so the copy's number is the number here. The
    /// bytes of a PDF or an attachment already here are found through it
    /// before the mapping exists (review F3.3, `revisao-f3-0b-ii.md` #4).
    fn rows_by_identity(
        &self,
        snapshot: &CabinetSnapshot,
        kind: &str,
        notices: bool,
    ) -> Result<Option<std::collections::HashMap<i64, i64>>> {
        if !notices || !crate::mapper::addressed(kind) || !crate::idents::is_mapped(&self.conn)? {
            return Ok(None);
        }
        let mut found = std::collections::HashMap::new();
        let epoch = crate::idents::origin(&self.conn)?.2;
        if snapshot.ident_epoch.is_empty() || epoch.as_deref() != Some(&*snapshot.ident_epoch) {
            // Another epoch: no row here is a row of the copy by number.
            return Ok(Some(found));
        }
        let own: std::collections::HashMap<String, i64> = self
            .conn
            .prepare("SELECT ident,row_id FROM item_ident WHERE kind=?1")?
            .query_map([kind], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let bound: std::collections::HashMap<String, i64> =
            crate::idents::bound_rows(&self.conn, kind)?
                .into_iter()
                .collect();
        for crate::idents::IdentRow(k, row, ident) in &snapshot.idents {
            if k != kind {
                continue;
            }
            if let Some(here) = own.get(ident).or_else(|| bound.get(ident)) {
                found.insert(*row, *here);
            }
        }
        Ok(Some(found))
    }

    /// [`Store::apply_snapshot`] plus `finish`, run in the same transaction
    /// after the copy is in place: whatever must change together with the
    /// library (the queue that was sent, its conflicts) does. For the library
    /// the person works in: a manual record that this library showed under
    /// one number and the copy gives another gets a renumber notice, written
    /// in the same transaction.
    pub(crate) fn apply_snapshot_and<F, G, H>(
        &mut self,
        snapshot: &CabinetSnapshot,
        fetch_pdf: F,
        fetch_attachment: G,
        finish: H,
    ) -> Result<()>
    where
        F: Fn(i64, i64) -> Result<Vec<u8>>,
        G: Fn(i64) -> Result<Vec<u8>>,
        H: FnOnce(&rusqlite::Transaction) -> Result<()>,
    {
        self.apply_snapshot_staged(snapshot, fetch_pdf, fetch_attachment, |_| Ok(()), finish)
    }

    /// [`Store::apply_snapshot_and`] with `staged`, run once everything that
    /// comes from outside has arrived and checked (the PDFs and attachments)
    /// and nothing of this library has been touched yet: the last point where
    /// the library can still be kept as it is.
    pub(crate) fn apply_snapshot_staged<F, G, S, H>(
        &mut self,
        snapshot: &CabinetSnapshot,
        fetch_pdf: F,
        fetch_attachment: G,
        staged: S,
        finish: H,
    ) -> Result<()>
    where
        F: Fn(i64, i64) -> Result<Vec<u8>>,
        G: Fn(i64) -> Result<Vec<u8>>,
        S: FnOnce(&Store) -> Result<()>,
        H: FnOnce(&rusqlite::Transaction) -> Result<()>,
    {
        self.apply_snapshot_core(
            snapshot,
            fetch_pdf,
            fetch_attachment,
            staged,
            finish,
            true,
            false,
        )
    }

    /// The adoption of a snapshot. `notices`: whether this is the library
    /// the person works in (and so tells them about a renumbered record), not
    /// a scratch one. `lazy`: the PDFs and attachments are fetched as their
    /// rows are written, not gathered first (see
    /// [`Store::apply_snapshot_streamed`]).
    #[allow(clippy::too_many_arguments)]
    fn apply_snapshot_core<F, G, S, H>(
        &mut self,
        snapshot: &CabinetSnapshot,
        fetch_pdf: F,
        fetch_attachment: G,
        staged: S,
        finish: H,
        notices: bool,
        lazy: bool,
    ) -> Result<()>
    where
        F: Fn(i64, i64) -> Result<Vec<u8>>,
        G: Fn(i64) -> Result<Vec<u8>>,
        S: FnOnce(&Store) -> Result<()>,
        H: FnOnce(&rusqlite::Transaction) -> Result<()>,
    {
        // A copy without identities is what Ponte 0.51 shows: what it shows
        // as current stays current here (review F3.1a-i, finding 4).
        let kept;
        let snapshot = match crate::idents::keep_shown_in_copy(snapshot) {
            Some(copy) => {
                kept = copy;
                &kept
            }
            None => snapshot,
        };
        // Attachments already here with the same content are kept; the rest
        // are transferred from the main computer and checked by hash.
        let existing_attachments = self
            .conn
            .prepare("SELECT id,metadata,payload FROM attachments")?
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, Vec<u8>>(1)?,
                    r.get::<_, Vec<u8>>(2)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut attachment_blobs = BTreeMap::<i64, (String, Vec<u8>)>::new();
        for (id, meta_blob, payload_blob) in existing_attachments {
            if let Ok(plain) = unseal(&meta_blob) {
                if let Ok(meta) =
                    serde_json::from_slice::<crate::attachments::AttachmentMeta>(&plain)
                {
                    attachment_blobs.insert(id, (meta.sha256, payload_blob));
                }
            }
        }
        let attachment_rows = self.rows_by_identity(snapshot, "attachment", notices)?;
        let mut prepared_attachment_blobs = BTreeMap::<i64, Vec<u8>>::new();
        for row in snapshot.attachments.iter().filter(|_| !lazy) {
            if let Some(blob) = reusable_blob(
                &attachment_blobs,
                attachment_rows.as_ref(),
                row.id,
                &row.meta.sha256,
            ) {
                prepared_attachment_blobs.insert(row.id, blob);
                continue;
            }
            prepared_attachment_blobs
                .insert(row.id, sealed_attachment(row, &fetch_attachment(row.id)?)?);
        }
        let existing_files = self
            .conn
            .prepare("SELECT id,metadata,payload FROM files")?
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, Vec<u8>>(1)?,
                    r.get::<_, Vec<u8>>(2)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut file_blobs = BTreeMap::<i64, (String, Vec<u8>)>::new();
        for (id, meta_blob, payload_blob) in existing_files {
            if let Ok(plain) = unseal(&meta_blob) {
                if let Ok(summary) = serde_json::from_slice::<FileSummary>(&plain) {
                    file_blobs.insert(id, (summary.sha256, payload_blob));
                }
            }
        }
        let file_rows = self.rows_by_identity(snapshot, "file", notices)?;
        let mut prepared_file_blobs = BTreeMap::<i64, Vec<u8>>::new();
        for meta in snapshot.files_meta.iter().filter(|_| !lazy) {
            if let Some(blob) = reusable_blob(
                &file_blobs,
                file_rows.as_ref(),
                meta.id,
                &meta.summary.sha256,
            ) {
                prepared_file_blobs.insert(meta.id, blob);
                continue;
            }
            prepared_file_blobs.insert(
                meta.id,
                sealed_pdf(meta, &fetch_pdf(meta.id, meta.capture_id)?)?,
            );
        }

        // An unreadable archived row cannot be represented in a snapshot. Refuse
        // replacement rather than silently deleting it with the old library.
        {
            let mut statement = self.conn.prepare("SELECT id,payload FROM tasks")?;
            let rows =
                statement.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?)))?;
            for row in rows {
                let (id, bytes) = row?;
                if crate::tasks::decode_task_or_skip_trashed(&self.conn, id, &bytes)?.is_none() {
                    anyhow::bail!("Não é possível substituir a cópia enquanto a tarefa {id} na lixeira estiver ilegível.");
                }
            }
        }
        let old_tasks = if snapshot.schema_version < PROJECTS_SCHEMA {
            let mut statement = self.conn.prepare("SELECT id,payload FROM tasks")?;
            let rows =
                statement.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?)))?;
            let mut tasks = std::collections::BTreeMap::new();
            for row in rows {
                let (id, bytes) = row?;
                let task: Task = serde_json::from_slice(&unseal(&bytes)?)?;
                tasks.insert(id, task);
            }
            tasks
        } else {
            std::collections::BTreeMap::new()
        };
        staged(&*self)?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        // The id floor of each table, before anything is removed (adendo §4).
        let floor = crate::idents::id_floor(&tx)?;
        // What the space of numbers and a proof of deletion compare with.
        let before = if notices {
            Some(crate::phoneops::before_adoption(&tx)?)
        } else {
            None
        };
        // A mapped library gives the copy's rows of the mapped kinds numbers
        // of its own (adendo §4); any other adoption stays verbatim.
        let mapping = if notices {
            crate::mapper::plan(&tx, snapshot, &floor)?
        } else {
            Default::default()
        };
        // The streamed adoption fetches by the copy's own numbers, so it
        // never renumbers (a library just created has nothing to map to).
        ensure!(
            !lazy || mapping.is_empty(),
            "O acervo novo não podia receber os números do retrato como estão. Nada foi criado."
        );
        let mapped;
        let snapshot = if mapping.is_empty() {
            snapshot
        } else {
            prepared_file_blobs = mapping.rekey("file", prepared_file_blobs);
            prepared_attachment_blobs = mapping.rekey("attachment", prepared_attachment_blobs);
            mapped = crate::mapper::apply(snapshot, &mapping);
            &mapped
        };
        // The numbers this library shows, to compare with the copy's.
        let presented = if notices {
            crate::renumber::Presented::read(&tx)
        } else {
            Default::default()
        };
        // A copy from a Ponte before the recursos says nothing about them:
        // this library keeps its own (and their links to documents, which
        // the deletion of the documents below would otherwise clear).
        let keep_resources = snapshot.schema_version < RESOURCES_SCHEMA;
        // A copy from a Ponte before schema 16 knows nothing of the facts,
        // proposals and run of an analysis, nor of the proposal ids of tasks,
        // uses and atendimentos: what this library holds of them is put back
        // on the same rows of the copy (same number and same content), so
        // an exchange with an older main computer never wipes them.
        let kept_proposals = if snapshot.schema_version < PROPOSALS_SCHEMA {
            KeptProposals::read(&tx)
        } else {
            KeptProposals::default()
        };
        // The same for the categories: a copy from a Ponte before them says
        // nothing about them, so this library keeps its own.
        let keep_categories = snapshot.schema_version < CATEGORIES_SCHEMA;
        if !keep_categories {
            tx.execute_batch("DELETE FROM categories;")?;
        }
        // And the library settings.
        let keep_settings = snapshot.schema_version < SETTINGS_SCHEMA;
        if !keep_settings {
            tx.execute_batch("DELETE FROM library_settings;")?;
        }
        // And the projects (their tasks keep the uid through
        // `carry_old_task_fields`).
        let keep_projects = snapshot.schema_version < PROJECTS_SCHEMA;
        if !keep_projects {
            tx.execute_batch("DELETE FROM projects;")?;
        }
        let mut kept_links: Vec<(String, i64)> = Vec::new();
        if keep_resources {
            kept_links = tx
                .prepare("SELECT uid,document_id FROM resource_uses WHERE document_id IS NOT NULL")?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
        } else {
            tx.execute_batch("DELETE FROM resource_uses; DELETE FROM resources;")?;
        }
        // Clear `trash` first so active-record triggers never block re-inserting archived items.
        tx.execute_batch(
            "DELETE FROM attachment_texts;
             DELETE FROM draft_generations;
             DELETE FROM template_examples;
             DELETE FROM work_template_versions;
             DELETE FROM work_templates;
             DELETE FROM instruction_block_versions;
             DELETE FROM instruction_blocks;
             DELETE FROM trash;
             DELETE FROM attachments;
             DELETE FROM saiop_attendances;
             DELETE FROM saiop_batches;
             DELETE FROM capture_refs;
             DELETE FROM document_links;
             DELETE FROM page_text;
             DELETE FROM files;
             DELETE FROM work_context;
             DELETE FROM tasks;
             DELETE FROM analyses;
             DELETE FROM drafts;
             DELETE FROM notes;
             DELETE FROM requests;
             DELETE FROM captures;
             DELETE FROM ai_consent;
             DELETE FROM draft_conferences;
             DELETE FROM documents;
             DELETE FROM item_versions;
             DELETE FROM team_events;",
        )?;

        for doc in &snapshot.documents {
            tx.execute(
                "INSERT INTO documents(id,identity_hash,latest_capture_id,last_seen_at) VALUES(?1,?2,NULL,?3)",
                params![doc.id, doc.identity_hash, doc.last_seen_at],
            )?;
        }
        for cap in &snapshot.captures {
            tx.execute(
                "INSERT INTO captures(id,document_id,content_hash,payload,created_at) VALUES(?1,?2,?3,?4,?5)",
                params![
                    cap.id,
                    cap.document_id,
                    cap.content_hash,
                    seal(&serde_json::to_vec(&cap.capture)?)?,
                    cap.created_at
                ],
            )?;
        }
        for doc in &snapshot.documents {
            tx.execute(
                "UPDATE documents SET latest_capture_id=?1 WHERE id=?2",
                params![doc.latest_capture_id, doc.id],
            )?;
        }
        for (uid, document_id) in &kept_links {
            tx.execute(
                "UPDATE resource_uses SET document_id=?1 WHERE uid=?2 AND EXISTS(SELECT 1 FROM documents WHERE id=?1)",
                params![document_id, uid],
            )?;
        }
        for req in &snapshot.requests {
            tx.execute(
                "INSERT INTO requests(request_id,document_id,capture_id) VALUES(?1,?2,?3)",
                params![req.request_id, req.document_id, req.capture_id],
            )?;
        }
        for note in &snapshot.notes {
            tx.execute(
                "INSERT INTO notes(id,document_id,payload,created_at) VALUES(?1,?2,?3,?4)",
                params![
                    note.id,
                    note.document_id,
                    seal(&serde_json::to_vec(&note.note)?)?,
                    note.created_at
                ],
            )?;
        }
        for draft in &snapshot.drafts {
            let payload = StoredDraftPayload {
                materials: draft.materials.clone(),
                kind: draft.kind.clone(),
                body: draft.body.clone(),
                provenance: draft.provenance.clone(),
            };
            tx.execute(
                "INSERT INTO drafts(id,document_id,capture_id,payload,created_at) VALUES(?1,?2,?3,?4,?5)",
                params![
                    draft.id,
                    draft.document_id,
                    draft.capture_id,
                    seal(&serde_json::to_vec(&payload)?)?,
                    draft.created_at
                ],
            )?;
        }
        for analysis in &snapshot.analyses {
            let mut value = analysis.analysis.clone();
            kept_proposals.restore_analysis(analysis.id, &mut value);
            tx.execute(
                "INSERT INTO analyses(id,document_id,capture_id,payload,created_at) VALUES(?1,?2,?3,?4,?5)",
                params![
                    analysis.id,
                    analysis.document_id,
                    analysis.capture_id,
                    seal(&serde_json::to_vec(&value)?)?,
                    analysis.created_at
                ],
            )?;
        }
        for task in &snapshot.tasks {
            let mut value = task.clone();
            kept_proposals.restore_task(&mut value);
            if let Some(old) = old_tasks
                .get(&value.id)
                .filter(|old| old.document_id == value.document_id)
            {
                carry_old_task_fields(old, &mut value, snapshot.schema_version);
            }
            if value.uid.is_empty() {
                value.uid = derived_task_uid(&snapshot.generation, &value);
            }
            tx.execute(
                "INSERT INTO tasks(id,document_id,payload,uid) VALUES(?1,?2,?3,?4)",
                params![
                    value.id,
                    value.document_id,
                    seal(&serde_json::to_vec(&value)?)?,
                    value.uid
                ],
            )?;
        }
        for (doc_id, ctx) in &snapshot.work_contexts {
            tx.execute(
                "INSERT INTO work_context(document_id,payload) VALUES(?1,?2)",
                params![doc_id, seal(&serde_json::to_vec(ctx)?)?],
            )?;
        }
        for meta in &snapshot.files_meta {
            let streamed;
            let payload_blob = if lazy {
                // Only a portable copy is read this way.
                streamed = sealed_pdf(meta, &fetch_pdf(meta.id, meta.capture_id)?)
                    .context("A cópia portátil traz um PDF que não confere com o registro dele. Nada foi criado.")?;
                &streamed
            } else {
                prepared_file_blobs
                    .get(&meta.id)
                    .context("O PDF não veio completo na sincronização. Sincronize de novo.")?
            };
            tx.execute(
                "INSERT INTO files(id,capture_id,metadata,payload) VALUES(?1,?2,?3,?4)",
                params![
                    meta.id,
                    meta.capture_id,
                    seal(&serde_json::to_vec(&meta.summary)?)?,
                    payload_blob
                ],
            )?;
        }
        for page in &snapshot.page_texts {
            tx.execute(
                "INSERT INTO page_text(file_id,page,payload) VALUES(?1,?2,?3)",
                params![
                    page.file_id,
                    page.page,
                    seal(&serde_json::to_vec(&page.value)?)?
                ],
            )?;
        }
        for link in &snapshot.document_links {
            tx.execute(
                "INSERT INTO document_links(id,source_id,target_id,active,payload,kind_hash) VALUES(?1,?2,?3,?4,?5,?6)",
                params![
                    link.id,
                    link.source_id,
                    link.target_id,
                    link.active,
                    seal(&serde_json::to_vec(&link.payload)?)?,
                    link.kind_hash
                ],
            )?;
        }
        for r in &snapshot.capture_refs {
            tx.execute(
                "INSERT INTO capture_refs(capture_id,owner_kind,owner_id,owner_document) VALUES(?1,?2,?3,?4)",
                params![r.capture_id, r.owner_kind, r.owner_id, r.owner_document],
            )?;
        }
        for (kind, item_id, meta) in &snapshot.item_versions {
            tx.execute(
                "INSERT INTO item_versions(kind,item_id,version,payload) VALUES(?1,?2,?3,?4)",
                params![
                    kind,
                    item_id,
                    meta.version,
                    seal(&serde_json::to_vec(meta)?)?
                ],
            )?;
        }
        for event in snapshot.team_events.iter().rev() {
            tx.execute(
                "INSERT INTO team_events(id,created_at,payload) VALUES(?1,?2,?3)",
                params![
                    event.id,
                    event.created_at,
                    seal(&serde_json::to_vec(event)?)?
                ],
            )?;
        }
        for batch in &snapshot.saiop_batches {
            tx.execute(
                "INSERT INTO saiop_batches(id,file_sha256,payload,imported_at) VALUES(?1,?2,?3,?4)",
                params![
                    batch.id,
                    batch.file_sha256,
                    seal(&serde_json::to_vec(batch)?)?,
                    batch.imported_at
                ],
            )?;
        }
        for row in &snapshot.saiop_attendances {
            let mut row = row.clone();
            kept_proposals.restore_attendance(&mut row.attendance);
            let row = &row;
            let raw_blob = match &row.raw_import {
                Some(raw) => Some(seal(&serde_json::to_vec(raw)?)?),
                None => None,
            };
            tx.execute(
                "INSERT INTO saiop_attendances(id,batch_id,source_row,document_id,reference_norm,payload,raw_import,updated_at)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
                params![
                    row.attendance.id,
                    row.attendance.batch_id,
                    row.attendance.source_row.map(|r| r as i64),
                    row.attendance.document_id,
                    crate::saiop::reference_key(&row.attendance.reference_norm),
                    seal(&serde_json::to_vec(&row.attendance)?)?,
                    raw_blob,
                    row.updated_at
                ],
            )?;
        }
        for row in &snapshot.attachments {
            let streamed;
            let payload_blob = if lazy {
                streamed = sealed_attachment(row, &fetch_attachment(row.id)?)
                    .context("A cópia portátil traz um anexo que não confere com o registro dele. Nada foi criado.")?;
                &streamed
            } else {
                prepared_attachment_blobs
                    .get(&row.id)
                    .context("O anexo não veio completo na sincronização. Sincronize de novo.")?
            };
            tx.execute(
                "INSERT INTO attachments(id,owner_kind,owner_id,document_id,metadata,payload) VALUES(?1,?2,?3,?4,?5,?6)",
                params![
                    row.id,
                    row.owner_kind,
                    row.owner_id,
                    row.document_id,
                    seal(&serde_json::to_vec(&row.meta)?)?,
                    payload_blob
                ],
            )?;
        }
        // Populate `trash` last so active-item triggers remain satisfied throughout the batch.
        crate::work_templates::apply_templates(&tx, &snapshot.templates)?;
        if !keep_categories {
            crate::categories::apply_categories(&tx, &snapshot.categories)?;
        }
        if !keep_settings {
            crate::library_settings::apply_settings(&tx, &snapshot.settings)?;
        }
        if !keep_projects {
            crate::projects::apply_projects(&tx, &snapshot.projects)?;
        }
        if !keep_resources {
            let mut resources = snapshot.resources.clone();
            for row in &mut resources.uses {
                kept_proposals.restore_use(&mut row.value);
            }
            crate::resources::apply_resources(&tx, &resources)?;
        }
        // A row that arrives without a passage (the snapshots of 9/2 do not
        // carry it) gets the passage of legacy, from the identity the
        // snapshot gives its item: the value the update gives the same row.
        let idents: BTreeMap<(&str, i64), &str> = snapshot
            .idents
            .iter()
            .map(|crate::idents::IdentRow(kind, row, ident)| {
                ((kind.as_str(), *row), ident.as_str())
            })
            .collect();
        for t in &snapshot.trash {
            let key = idents
                .get(&(t.kind.as_str(), t.item_id))
                .map_or_else(|| format!("sem-ident:{}", t.item_id), |i| (*i).to_owned());
            tx.execute(
                "INSERT INTO trash(kind,item_id,document_id,deleted_at,passage) VALUES(?1,?2,?3,?4,?5)",
                params![
                    t.kind,
                    t.item_id,
                    t.document_id,
                    t.deleted_at,
                    crate::storage::legacy_passage(&t.kind, &key, &t.deleted_at)
                ],
            )?;
        }

        if let Some(blob) = tx
            .query_row("SELECT payload FROM intranet_config WHERE id=1", [], |r| {
                r.get::<_, Vec<u8>>(0)
            })
            .optional()?
        {
            if let Ok(plain) = unseal(&blob) {
                if let Ok(mut cfg) = serde_json::from_slice::<IntranetConfig>(&plain) {
                    cfg.synced_revision = snapshot.revision;
                    cfg.last_sync_at = now_iso();
                    // This library is now the main computer's copy.
                    cfg.join_replaces_items = false;
                    if !snapshot.generation.is_empty() {
                        cfg.host_generation = snapshot.generation.clone();
                    }
                    tx.execute(
                        "UPDATE intranet_config SET payload=?1 WHERE id=1",
                        [seal(&serde_json::to_vec(&cfg)?)?],
                    )?;
                }
            }
        }
        // What kind of copy this library now is (see `projects_cache_stale`).
        record_cache_schema(&tx, snapshot.schema_version)?;
        // This library now numbers its items as the copy it received.
        crate::idmap::reset_frame(&tx, true)?;
        // The state adopted names the event, so the same one is never told
        // twice.
        presented.record_changes(
            &tx,
            &format!("{}\n{}", snapshot.revision, snapshot.generation),
        );
        // The identities the copy carries (format 9, team V2) go with its rows.
        crate::idents::adopt_triples(&tx, snapshot)?;
        // A copy that carries no identities (format 8) gave the passages of
        // its rows a provisional key: the identity this library now gives
        // the item is the key of the passage of legacy, as the update's.
        if snapshot.idents.is_empty() && !snapshot.trash.is_empty() {
            tx.execute(
                "UPDATE trash SET passage=legacy_passage(kind,coalesce((SELECT i.ident FROM item_ident i WHERE i.kind=trash.kind AND i.row_id=trash.item_id),'sem-ident:'||item_id),deleted_at)",
                [],
            )?;
        }
        // Never below a number given before, here or in the copy.
        crate::idents::keep_id_floor(&tx, &floor, &snapshot.id_high)?;
        finish(&tx)?;
        if let Some(before) = before {
            crate::phoneops::after_adoption(&tx, before, &snapshot.ident_epoch)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Applies one change here, as `actor`, without forwarding it anywhere.
    /// Used by the main computer for its clients and when replaying the
    /// offline queue or a shared folder.
    pub fn execute_mutation(
        &mut self,
        actor: &str,
        mutation: IntranetMutation,
    ) -> Result<MutationReply> {
        self.execute_bound(actor, mutation, None)
    }

    /// [`Store::execute_mutation`], a numbered manual edit written only to
    /// the record `target` names (adendo §9 rule 3: every executor).
    pub(crate) fn execute_bound(
        &mut self,
        actor: &str,
        mutation: IntranetMutation,
        target: Option<&crate::idrefs::ManualTarget>,
    ) -> Result<MutationReply> {
        self.execute_prepared(actor, mutation, target, None, false)
    }

    /// An attachment already present on the record joined in this exchange.
    pub(crate) fn matching_replayed_attachment(
        &self,
        mutation: &IntranetMutation,
    ) -> Result<Option<i64>> {
        let IntranetMutation::AddAttachment {
            owner_kind,
            owner_id,
            name,
            description,
            data_base64,
        } = mutation
        else {
            return Ok(None);
        };
        if owner_kind != "document" || !crate::idents::joined_record(&self.conn, *owner_id)? {
            return Ok(None);
        }
        let sha256 = format!("{:x}", Sha256::digest(STANDARD.decode(data_base64.trim())?));
        Ok(self
            .list_attachments(crate::attachments::Owner::Document(*owner_id))?
            .into_iter()
            .find(|a| {
                a.sha256 == sha256 && a.name == name.trim() && a.description == description.trim()
            })
            .map(|a| a.id))
    }

    /// Executes a change already made on another computer. Its pending
    /// manual creation must match any record that already holds the request.
    pub(crate) fn execute_replayed(
        &mut self,
        actor: &str,
        mutation: IntranetMutation,
        target: Option<&crate::idrefs::ManualTarget>,
    ) -> Result<MutationReply> {
        self.execute_prepared(actor, mutation, target, None, true)
    }

    /// [`Store::execute_bound`] with the slow part of the change already
    /// done (`prepared`, see [`Store::prepare_slow_part`]).
    fn execute_prepared(
        &mut self,
        actor: &str,
        mutation: IntranetMutation,
        target: Option<&crate::idrefs::ManualTarget>,
        prepared: Option<Prepared>,
        replayed: bool,
    ) -> Result<MutationReply> {
        let prev_suppress = self.suppress_remote;
        let prev_actor = std::mem::replace(&mut self.actor_override, actor.trim().to_owned());
        self.suppress_remote = true;
        let result = match mutation {
            IntranetMutation::ImportCapture { capture } if replayed => self
                .import_capture_core(&capture, &[], None, target, true)
                .map(|(receipt, _)| MutationReply::Receipt(receipt)),
            IntranetMutation::ImportCapture { capture } => self
                .import_capture_to(&capture, target)
                .map(MutationReply::Receipt),
            IntranetMutation::ImportBundle { capture, files } => match prepared {
                Some(Prepared::Bundle(bundle)) => {
                    self.import_capture_with_files(&bundle.capture, &bundle.files, target)
                }
                _ => self.import_bundle_to(&capture, &files, target),
            }
            .map(MutationReply::Receipt),
            IntranetMutation::SaveNote {
                document_id,
                note,
                expected_version,
            } => self
                .save_note_checked(document_id, &note, expected_version)
                .map(|()| MutationReply::Unit),
            IntranetMutation::SaveDraft {
                document_id,
                capture_id,
                kind,
                body,
                materials,
                provenance,
            } => self
                .save_draft_full(
                    document_id,
                    capture_id,
                    &kind,
                    &body,
                    &materials,
                    provenance.as_ref(),
                )
                .map(MutationReply::Id),
            IntranetMutation::SaveTemplate {
                template,
                expected_version,
            } => self
                .save_template(&template, expected_version)
                .map(|_| MutationReply::Unit),
            IntranetMutation::SetTemplateStatus {
                uid,
                status,
                plan,
                expected_version,
            } => self
                .set_template_status_with(&uid, status, plan, expected_version)
                .map(|_| MutationReply::Unit),
            IntranetMutation::DeleteTemplate { uid } => {
                self.delete_template(&uid).map(|()| MutationReply::Unit)
            }
            IntranetMutation::SaveInstructionBlock {
                block,
                expected_version,
            } => self
                .save_block(&block, expected_version)
                .map(|_| MutationReply::Unit),
            IntranetMutation::SetBlockStatus {
                uid,
                status,
                expected_version,
            } => self
                .set_block_status(&uid, status, expected_version)
                .map(|_| MutationReply::Unit),
            IntranetMutation::DeleteBlock { uid } => {
                self.delete_block(&uid).map(|()| MutationReply::Unit)
            }
            IntranetMutation::SaveExample {
                example,
                expected_version,
            } => self
                .save_example(&example, expected_version)
                .map(|e| MutationReply::Id(e.id)),
            IntranetMutation::DeleteExample { uid } => {
                self.delete_example(&uid).map(|()| MutationReply::Unit)
            }
            IntranetMutation::SaveResource {
                resource,
                expected_version,
            } => self
                .save_resource(&resource, expected_version)
                .map(|_| MutationReply::Unit),
            IntranetMutation::DeleteResource {
                uid,
                expected_version,
            } => self
                .delete_resource(&uid, expected_version)
                .map(|()| MutationReply::Unit),
            IntranetMutation::SaveResourceUse {
                item,
                expected_version,
            } => self
                .save_resource_use(&item, expected_version)
                .map(|_| MutationReply::Unit),
            IntranetMutation::DeleteResourceUse {
                uid,
                expected_version,
            } => self
                .delete_resource_use(&uid, expected_version)
                .map(|()| MutationReply::Unit),
            IntranetMutation::SaveCategory {
                category,
                expected_version,
            } => self
                .save_category_applied(&category, expected_version)
                .map(|_| MutationReply::Unit),
            // Deleted already (two computers deleted it offline): nothing to do.
            IntranetMutation::DeleteCategory { uid, .. } if !self.category_exists(&uid) => {
                Ok(MutationReply::Unit)
            }
            IntranetMutation::DeleteCategory {
                uid,
                expected_version,
            } => self
                .delete_category_checked(&uid, expected_version)
                .map(|()| MutationReply::Unit),
            IntranetMutation::SaveProject {
                project,
                expected_version,
            } => self
                .save_project_applied(&project, expected_version)
                .map(|_| MutationReply::Unit),
            // Deleted already (two computers deleted it offline): nothing to do.
            IntranetMutation::DeleteProject { uid, .. } if !self.project_exists(&uid) => {
                Ok(MutationReply::Unit)
            }
            IntranetMutation::DeleteProject {
                uid,
                expected_version,
            } => self
                .delete_project_checked(&uid, expected_version)
                .map(|()| MutationReply::Unit),
            IntranetMutation::SaveSetting { key, value, seed } => self
                .save_setting_applied(&key, &value, seed)
                .map(|()| MutationReply::Unit),
            IntranetMutation::RecordGeneration { record } => self
                .record_generation(&record)
                .map(|()| MutationReply::Unit),
            IntranetMutation::ExtractAttachmentText { attachment_id } => match prepared {
                Some(Prepared::Text(value)) if value.attachment_id == attachment_id => {
                    self.store_attachment_text(value)
                }
                _ => self.extract_attachment_text(attachment_id),
            }
            .map(|_| MutationReply::Unit),
            IntranetMutation::ReviewAttachmentText {
                attachment_id,
                text,
            } => self
                .review_attachment_text(attachment_id, &text)
                .map(|_| MutationReply::Unit),
            IntranetMutation::SaveAnalysis {
                document_id,
                analysis,
            } => self
                .save_analysis(document_id, &analysis)
                .map(|()| MutationReply::Unit),
            IntranetMutation::SaveTask {
                task,
                expected_version,
                no_project,
            } => (|| -> Result<MutationReply> {
                let existing = if task.id == 0 && !task.uid.is_empty() {
                    // Two rows with the uid: neither is the task (v2 §2.9).
                    match crate::tasks::task_by_uid(&self.conn, &task.uid)? {
                        Some((id, _)) => {
                            self.list_tasks()?.into_iter().find(|value| value.id == id)
                        }
                        None => None,
                    }
                } else {
                    None
                };
                if let Some(existing) = existing {
                    let mut retried = task.clone();
                    retried.id = existing.id;
                    // A repeated create never changes the project the first
                    // one gave the task (what a person or another computer
                    // did with it since is not undone by the retry).
                    retried.project_uid = existing.project_uid.clone();
                    if retried == existing {
                        Ok(MutationReply::Id(existing.id))
                    } else {
                        let merged = self.build_merged_mutation(
                            actor,
                            IntranetMutation::SaveTask {
                                task: retried,
                                expected_version: None,
                                no_project: false,
                            },
                            None,
                        )?;
                        if let IntranetMutation::SaveTask {
                            task,
                            expected_version,
                            ..
                        } = merged
                        {
                            self.save_task_checked(&task, expected_version)
                                .map(MutationReply::Id)
                        } else {
                            unreachable!()
                        }
                    }
                } else {
                    self.save_task_inner(&task, expected_version, no_project)
                        .map(MutationReply::Id)
                }
            })(),
            IntranetMutation::RelinkTask {
                task_id,
                document_id,
                expected_version,
            } => self
                .relink_task(task_id, document_id, expected_version)
                .map(MutationReply::Id),
            IntranetMutation::SaveWorkContext {
                document_id,
                value,
                expected_version,
            } => self
                .save_work_context_checked(document_id, &value, expected_version)
                .map(|()| MutationReply::Unit),
            IntranetMutation::SavePageText {
                file_id,
                page,
                value,
            } => self
                .save_page_text(file_id, page, &value)
                .map(|()| MutationReply::Unit),
            IntranetMutation::AddDocumentLink {
                source,
                target,
                kind,
                reason,
            } => self
                .add_document_link(source, target, &kind, &reason)
                .map(|()| MutationReply::Unit),
            IntranetMutation::SetLinkActive { id, active } => self
                .set_link_active(id, active)
                .map(|()| MutationReply::Unit),
            IntranetMutation::TrashItem { kind, id } => {
                let parsed = TrashKind::parse(&kind)?;
                self.trash_item(TrashTarget { kind: parsed, id })
                    .map(|document| MutationReply::Id(document.unwrap_or(0)))
            }
            IntranetMutation::RestoreItem { kind, id } => {
                let parsed = TrashKind::parse(&kind)?;
                self.restore_item(TrashTarget { kind: parsed, id })
                    .map(|document| MutationReply::Id(document.unwrap_or(0)))
            }
            IntranetMutation::AddAttachment {
                owner_kind,
                owner_id,
                name,
                description,
                data_base64,
            } => {
                let owner = crate::attachments::Owner::parse(&owner_kind, owner_id)?;
                ensure!(
                    data_base64.len() <= crate::attachments::MAX_ATTACHMENT_BYTES.div_ceil(3) * 4,
                    "{}",
                    crate::attachments::size_message(&name, data_base64.len() / 4 * 3)
                );
                let data = STANDARD
                    .decode(data_base64.trim())
                    .context("O anexo recebido está danificado.")?;
                self.add_attachment(owner, &name, &description, &data)
                    .map(MutationReply::Id)
            }
            IntranetMutation::UpdateAttachment { id, description } => self
                .update_attachment_description(id, &description)
                .map(|()| MutationReply::Unit),
            IntranetMutation::DeleteAttachment { id } => {
                self.delete_attachment(id).map(|()| MutationReply::Unit)
            }
            IntranetMutation::PurgeTrash { kind, id } => {
                let parsed = TrashKind::parse(&kind)?;
                // A purge replayed or sent from another device: its effect
                // already holds when the item is gone (purged here too, or a
                // record `Refs::resolve` proved gone: id 0), and it never
                // deletes an item that is no longer in the Lixeira.
                match crate::trash::purge_finds(&self.conn, parsed, id)? {
                    crate::trash::PurgeFinds::InTrash => self
                        .purge_trash_item(TrashTarget { kind: parsed, id })
                        .map(|document| MutationReply::Id(document.unwrap_or(0))),
                    crate::trash::PurgeFinds::Gone => Ok(MutationReply::Id(0)),
                    crate::trash::PurgeFinds::Live => {
                        Err(anyhow::anyhow!("{}", crate::trash::PURGE_RESTORED))
                    }
                    crate::trash::PurgeFinds::UnderTrashed => {
                        Err(anyhow::anyhow!("{}", crate::trash::PURGE_UNDER_TRASHED))
                    }
                }
            }
            IntranetMutation::DeleteDocument { id } => {
                self.delete_document(id).map(|()| MutationReply::Unit)
            }
            IntranetMutation::SaveSaiopAttendance {
                attendance,
                expected_version,
            } => self
                .save_saiop_attendance(&attendance, expected_version)
                .map(MutationReply::Id),
            IntranetMutation::ImportSaiopBatch {
                file_name,
                file_sha256,
                sheet_name,
                items,
            } => self
                .commit_saiop_import_raw(&file_name, &file_sha256, &sheet_name, &items)
                .map(MutationReply::SaiopBatch),
            IntranetMutation::UndoSaiopBatch { batch_id } => self
                .undo_saiop_batch(batch_id)
                .map(|(r, k)| MutationReply::Counts(r, k)),
            IntranetMutation::DeleteSaiopAttendance { id } => self
                .delete_saiop_attendance(id)
                .map(|()| MutationReply::Unit),
            IntranetMutation::CreateTaskForSaiop {
                attendance_id,
                task,
                title,
                expected_version,
            } => self
                .write_task_for_saiop(attendance_id, task.as_ref(), &title, expected_version)
                .map(|id| MutationReply::Id(id.unwrap_or(0))),
        };
        self.suppress_remote = prev_suppress;
        self.actor_override = prev_actor;
        result
    }

    pub fn sync_from_host(&mut self, force_full: bool) -> Result<bool> {
        self.sync_from_host_confirmed(force_full, false)
    }

    /// Whether the history of the main computer breaks with the one this
    /// copy was taken from: its revision went back (a restored backup) or
    /// its generation is another one (see `Store::host_generation`). The
    /// answer is the notice to show, started by the tag that asks the person
    /// to confirm.
    fn host_history_notice(
        &self,
        cfg: &IntranetConfig,
        revision: i64,
        generation: &str,
    ) -> Option<String> {
        let cause = if cfg.synced_revision > 0 && revision < cfg.synced_revision {
            format!(
                "O computador principal voltou a uma cópia mais antiga do acervo (revisão {revision}; este computador já tinha recebido a {})",
                cfg.synced_revision
            )
        } else if !generation.is_empty()
            && !cfg.host_generation.is_empty()
            && generation != cfg.host_generation
        {
            "O acervo do computador principal foi trocado por outro (uma cópia de segurança restaurada, por exemplo), com uma história diferente da que este computador recebeu".to_owned()
        } else {
            return None;
        };
        let where_ = self
            .conn
            .path()
            .filter(|p| !p.is_empty())
            .and_then(|db| {
                std::path::Path::new(db)
                    .parent()
                    .map(|d| d.display().to_string())
            })
            .map(|dir| format!(" na pasta {dir}\\copias-antes-da-substituicao"))
            .unwrap_or_default();
        Some(format!(
            "{CONFIRM_REPLACE} {cause}. Nada foi enviado nem substituído aqui: as alterações deste computador continuam guardadas. Se você confirmar, uma cópia do acervo daqui é guardada primeiro{where_}; depois o acervo daqui passa a ser o do computador principal e as alterações que esperavam envio ficam em Conflitos de edição, para você refazer ou descartar."
        ))
    }

    /// What this library holds, in words ("2 documentos, 3 tarefas e 1
    /// projeto"), or `None` when it holds nothing: what a first exchange with
    /// a folder or a main computer would replace. Every table an incoming
    /// copy replaces is counted ([`LIBRARY_INVENTORY`], which a test keeps in
    /// step with the snapshot); the text names the main kinds.
    pub fn local_items_summary(&self) -> Result<Option<String>> {
        let mut parts = Vec::new();
        let mut others = 0i64;
        // A genuine seed (this computer's own local holidays, handed to the
        // library and still waiting in the queue as a seed) is settled by
        // design on the first exchange: the folder's value wins without a
        // conflict, or the seed is shared. Only that is left out; any other
        // saved setting, queued or not, is replaced and is counted.
        let seeds: std::collections::BTreeSet<String> = self
            .list_offline_outbox()?
            .into_iter()
            .filter_map(|entry| match entry.mutation {
                IntranetMutation::SaveSetting {
                    key, seed: true, ..
                } => Some(key),
                _ => None,
            })
            .collect();
        for (_, table, one, many, shown) in LIBRARY_INVENTORY {
            let exists: bool = self.conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
                [table],
                |r| r.get(0),
            )?;
            if !exists {
                continue;
            }
            let count: i64 = if *table == "library_settings" {
                self.conn
                    .prepare("SELECT key FROM library_settings")?
                    .query_map([], |r| r.get::<_, String>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()?
                    .iter()
                    .filter(|key| !seeds.contains(*key))
                    .count() as i64
            } else {
                self.conn
                    .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))?
            };
            if count == 0 {
                continue;
            }
            if *shown {
                parts.push(plural(count as usize, one, many));
            } else {
                others += count;
            }
        }
        if parts.is_empty() && others > 0 {
            parts.push(plural(others as usize, "registro", "registros"));
        }
        Ok(match parts.len() {
            0 => None,
            1 => parts.pop(),
            _ => {
                let last = parts.pop().unwrap_or_default();
                Some(format!("{} e {last}", parts.join(", ")))
            }
        })
    }

    /// A library restored from a copy or imported from a portable copy (its
    /// folder has the marker of a recovery library): its first exchange with
    /// a folder or a main computer is a pure replacement.
    pub(crate) fn is_recovery_library(&self) -> bool {
        self.conn
            .path()
            .filter(|p| !p.is_empty())
            .and_then(|db| std::path::Path::new(db).parent().map(|d| d.to_path_buf()))
            .is_some_and(|dir| crate::recovery::read_marker(&dir).is_some())
    }

    /// The folder of the copies made before a replacement: beside the library
    /// file (the library's own, local folder), in a folder of its own.
    fn replacement_backup_dir(&self) -> Option<PathBuf> {
        let db = std::path::Path::new(self.conn.path().filter(|p| !p.is_empty())?);
        Some(db.parent()?.join("copias-antes-da-substituicao"))
    }

    /// Identity of the library as it is now (content and queue): the same
    /// library state gives the same copy, however many times it is asked.
    fn library_state_identity(&self) -> Result<String> {
        let mut text = crate::sharedfolder::snapshot_identity(&self.export_snapshot()?);
        for (id, uid) in queued_identities(&self.conn)? {
            text.push_str(&format!("|{id}:{uid}"));
        }
        Ok(format!("{:x}", Sha256::digest(text.as_bytes()))[..16].to_owned())
    }

    /// Keeps the library as it is, whole and verified, in a copy named by its
    /// state: a replacement tried again with the library unchanged finds the
    /// copy it made and reuses it. Nothing is replaced if the copy cannot be
    /// made or does not check out. `Ok(None)` when there is no file to keep it
    /// beside.
    fn backup_before_replacement(&self) -> Result<Option<PathBuf>> {
        let Some(dir) = self.replacement_backup_dir() else {
            return Ok(None);
        };
        let stem = std::path::Path::new(self.conn.path().unwrap_or_default())
            .file_name()
            .map_or_else(|| "acervo".to_owned(), |n| n.to_string_lossy().into_owned());
        let fail = "Não foi possível guardar uma cópia do acervo antes de substituí-lo; nada foi substituído.";
        std::fs::create_dir_all(&dir).context(fail)?;
        let path = dir.join(format!("{stem}-{}.sqlite3", self.library_state_identity()?));
        if path.is_file() && backup_checks_out(&path) {
            self.note_copy_quality(&path)?;
            return Ok(Some(path));
        }
        let _ = std::fs::remove_file(&path);
        let part = dir.join(format!("{stem}.parte-{}", uuid::Uuid::new_v4().simple()));
        let made = self.backup(&part).context(fail).and_then(|()| {
            ensure!(backup_checks_out(&part), "{fail}");
            std::fs::rename(&part, &path).context(fail)
        });
        if let Err(error) = made {
            let _ = std::fs::remove_file(&part);
            return Err(error);
        }
        self.note_copy_quality(&path)?;
        Ok(Some(path))
    }

    /// [`Store::sync_from_host_confirmed`] and, with it, the sentence that
    /// tells the person which of their records the main computer numbered
    /// differently (empty when none): the summary of a synchronization with
    /// the main computer.
    pub fn sync_from_host_with_summary(
        &mut self,
        force_full: bool,
        accept_host_history: bool,
    ) -> Result<(bool, String)> {
        let last = self.last_renumber_notice_id();
        let changed = self.sync_from_host_confirmed(force_full, accept_host_history)?;
        let found = self.renumber_notices_after(last).unwrap_or_default();
        Ok((
            changed,
            crate::renumber::summarize(&found).unwrap_or_default(),
        ))
    }

    /// The check a restore requires, on the copy kept before a replacement
    /// (kept either way). When it is not a good copy, the replacement stops,
    /// saying what could not be read and where the copy is, unless the person
    /// chose "Substituir mesmo assim" (then it goes on and the person is
    /// told again).
    fn note_copy_quality(&self, path: &std::path::Path) -> Result<()> {
        let Some(problem) = crate::auto_backup::copy_problem(path) else {
            return Ok(());
        };
        ensure!(
            self.accept_bad_safety_copy,
            "{CONFIRM_BAD_COPY} A cópia de segurança do acervo deste computador foi guardada em {}, mas não conta como cópia boa: {problem} Uma restauração dela seria recusada. Nada foi substituído. Se você continuar com «Substituir mesmo assim», o acervo daqui é substituído mesmo sem uma cópia restaurável; antes disso, você pode corrigir esse item (ou levá-lo para a Lixeira e excluí-lo) e tentar de novo.",
            path.display()
        );
        self.replacement_notes.borrow_mut().push(format!(
            "O acervo foi substituído como você pediu, mas a cópia guardada antes ({}) não conta como cópia boa: {problem}",
            path.display()
        ));
        Ok(())
    }

    /// [`Store::sync_from_host`]; `accept_host_history` is the person's
    /// confirmation that the main computer's history replaces this copy
    /// (see `host_history_notice`). Without it, a main computer whose history
    /// broke with this copy gets nothing sent and replaces nothing.
    pub fn sync_from_host_confirmed(
        &mut self,
        force_full: bool,
        accept_host_history: bool,
    ) -> Result<bool> {
        let changed = self.sync_from_host_inner(force_full, accept_host_history)?;
        #[cfg(test)]
        crate::idents::test_support::check_f1_step(&self.conn, "uma troca com o principal");
        Ok(changed)
    }

    fn sync_from_host_inner(
        &mut self,
        force_full: bool,
        accept_host_history: bool,
    ) -> Result<bool> {
        self.refuse_in_consult()?;
        ensure!(!self.transport_off, TRANSPORT_OFF);
        let cfg = self.load_intranet_config()?;
        ensure!(
            cfg.mode == IntranetMode::Client,
            "Este computador não está conectado ao computador principal."
        );
        cfg.validate()?;

        // A library that never exchanged with a main computer and already has
        // something (a restored library, a computer that worked alone): the
        // main computer's library replaces it, so the person confirms first,
        // nothing is sent before that, and it is kept whole beforehand.
        // The gate is the persisted pending state itself, whatever the
        // inventory counts now (an edit of the only saved holiday, queued,
        // must not open it).
        let joining_with_items = if cfg.join_pending() {
            Some(
                self.local_items_summary()?
                    .unwrap_or_else(|| "alterações feitas aqui".to_owned()),
            )
        } else {
            None
        };
        if let Some(items) = &joining_with_items {
            ensure!(
                accept_host_history,
                "{CONFIRM_REPLACE} Este computador ainda não sincronizou com este computador principal e tem {items} no acervo. Ao sincronizar pela primeira vez, o acervo daqui será substituído pelo do computador principal; o que só existe aqui deixa de aparecer. Nada foi enviado nem substituído. Se você confirmar, uma cópia do acervo daqui é guardada primeiro{}.",
                self.replacement_backup_dir()
                    .map(|dir| format!(" em {}", dir.display()))
                    .unwrap_or_default()
            );
        }
        let joining_with_items = joining_with_items.is_some();
        // A restored or imported library: a pure replacement, even by a main
        // computer of an older schema (which would otherwise let this library
        // keep what that schema cannot hold).
        let pure = joining_with_items && self.is_recovery_library();

        // 1. Se houver alterações feitas offline nesta estação cliente, sincroniza mutuamente com o anfitrião:
        let outbox = self.list_offline_outbox()?;
        let mut pushed_offline = false;
        // The person confirmed that the main computer's history replaces this
        // copy: the queued changes then wait here, untouched, until the
        // replacement itself is applied (they move to the conflicts in that
        // same step, never before it).
        let mut replacing = false;
        let mut replaced_queue: Vec<OutboxEntry> = Vec::new();
        if !outbox.is_empty() {
            let host_frame_now = |store: &mut Store| -> Result<Option<Box<CabinetSnapshot>>> {
                match send_rpc_classified(
                    &cfg,
                    &RpcRequest::Sync {
                        since_revision: None,
                        known_epoch: String::new(),
                    },
                ) {
                    Ok(RpcResponse::Snapshot(snap)) => {
                        // Checked before anything is translated against it.
                        crate::idents::check(&snap, None)?;
                        Ok(Some(snap))
                    }
                    Ok(RpcResponse::Error { message }) => bail!("{message}"),
                    Ok(_) => Ok(None),
                    Err(RpcError::Unreachable(msg)) => {
                        store.note_host_reachability(false);
                        bail!("{msg}");
                    }
                    Err(RpcError::Rejected(msg)) => bail!("{msg}"),
                }
            };
            let host_snapshot = host_frame_now(self)?;
            self.note_host_reachability(true);

            // Before anything is sent: is this still the history the queue
            // was made against? A restored backup may number new items like
            // the old ones, and a change would land on the wrong one.
            let mut rolled_back = joining_with_items;
            replacing |= joining_with_items;
            if let Some(snapshot) = host_snapshot.as_deref() {
                if let Some(notice) =
                    self.host_history_notice(&cfg, snapshot.revision, &snapshot.generation)
                {
                    ensure!(accept_host_history, "{notice}");
                    rolled_back = true;
                    replacing = true;
                }
            }
            // Never sent to a history they were not made against.
            let outbox = if rolled_back {
                replaced_queue = outbox;
                Vec::new()
            } else {
                outbox
            };

            // Numbers of items created here are translated into the ones the
            // main computer gives them, change by change. The translation is
            // stored, so a connection that drops halfway loses nothing.
            let mut ids = crate::idmap::load(&self.conn)?;
            let mut host_frame = host_snapshot;
            // What became of each creation sent in this drain, by the document
            // (here) it made; an earlier, interrupted drain left its own in
            // `ids`.
            let mut creation_results: BTreeMap<i64, crate::renumber::CreationOutcome> =
                BTreeMap::new();
            // The items an entry of this drain was carded for (whether that
            // card was unresolved): every later entry of the same item is
            // carded too, never applied over another device's version.
            let mut carded: BTreeMap<String, bool> = BTreeMap::new();
            let mapped = crate::idents::is_mapped(&self.conn)?;
            for mut entry in outbox {
                let item = mutation_target_key(&entry.mutation);
                let carded_now = |carded: &mut BTreeMap<String, bool>, conflict: &SyncConflict| {
                    if let Some(item) = &item {
                        *carded.entry(item.clone()).or_default() |= conflict.unresolved;
                    }
                };
                // A change that may already be there is asked about first,
                // before anything of it is checked or resolved (adendo §6):
                // only one never applied goes on.
                if entry.attempted && !valid_mutation_uid(&entry.uid) {
                    // Sent by an older Ponte under no identity of its own:
                    // nothing tells whether it was applied there. It is
                    // kept as a card, never sent again, and the queue goes
                    // on (review F3.0a2, finding 6).
                    let learned = ids.learn(&entry.created, None);
                    let mut conflict = build_sync_conflict(
                        &entry,
                        UNCERTAIN_STATE,
                        host_frame.as_deref(),
                        Named::Here(&self.conn),
                    );
                    conflict.unresolved = true;
                    carded_now(&mut carded, &conflict);
                    self.finish_outbox_entry(entry.id, &entry.uid, &learned, Some(&conflict))?;
                    pushed_offline = true;
                    continue;
                }
                if entry.attempted {
                    let mut reached = false;
                    let asked = RpcRequest::ReceiptOf {
                        mutation_uid: entry.uid.clone(),
                        idents: entry.idents.clone(),
                    };
                    match send_rpc_tracked(&cfg, &asked, &mut reached) {
                        Ok(RpcResponse::Mutated {
                            reply,
                            snapshot,
                            created,
                            idents,
                            proof,
                            ..
                        }) => {
                            crate::idents::check(&snapshot, None)?;
                            // Its rows there kept their own identities: what
                            // depends here on the ones they had here follows
                            // them (review F3.0a2, finding 3); a duplicate
                            // import inserted none.
                            if idents.is_empty() && !duplicate_import(&reply) {
                                crate::idents::learn_bindings(
                                    &self.conn,
                                    &entry.idents,
                                    created.as_deref().unwrap_or_default(),
                                    &proof,
                                )?;
                            }
                            let learned = ids.learn(&entry.created, created.as_deref());
                            self.finish_outbox_entry(entry.id, &entry.uid, &learned, None)?;
                            host_frame = Some(snapshot);
                            pushed_offline = true;
                            continue;
                        }
                        Ok(RpcResponse::AlreadyApplied { bound, .. }) => {
                            crate::idents::keep_bound(&self.conn, &bound)?;
                            let learned = ids.learn(&entry.created, None);
                            self.finish_outbox_entry(entry.id, &entry.uid, &learned, None)?;
                            // What its completion gave (identities) is in
                            // the main computer's copy from now on.
                            host_frame = host_frame_now(self)?;
                            pushed_offline = true;
                            continue;
                        }
                        Ok(RpcResponse::NotApplied) => {}
                        Ok(RpcResponse::Error { message })
                        | Err(RpcError::Rejected(message) | RpcError::Unreachable(message)) => {
                            bail!("{message}")
                        }
                        Ok(_) => bail!(
                            "Resposta inesperada do computador principal ao enviar as alterações."
                        ),
                    }
                }
                let edit_source = crate::renumber::EditSource {
                    records: &*self,
                    written: crate::renumber::Written::Here,
                    creations: &creation_results,
                    receipt_doc: crate::renumber::receipt_document(&entry.created),
                };
                let identity = crate::renumber::edit_identity(&entry.mutation, &edit_source);
                // An earlier entry of the same item became a card here: this
                // one expects the version that entry would have left.
                if let Some(unresolved) = item.as_ref().and_then(|i| carded.get(i)).copied() {
                    let learned = ids.learn(&entry.created, None);
                    let mut conflict = build_sync_conflict(
                        &entry,
                        AFTER_A_CARD,
                        host_frame.as_deref(),
                        Named::Here(&self.conn),
                    );
                    conflict.unresolved = unresolved;
                    conflict.identity = identity;
                    self.finish_outbox_entry(entry.id, &entry.uid, &learned, Some(&conflict))?;
                    pushed_offline = true;
                    continue;
                }
                // Level 2: each site by its proof, in the main computer's
                // frame, base included; an older Ponte's entry through the
                // translation of numbers, as before.
                let host = host_frame.as_deref();
                let tag = host.map(|s| crate::idrefs::FrameTag {
                    epoch: s.ident_epoch.clone(),
                    revision: s.revision,
                });
                let holds = entry
                    .refs
                    .as_ref()
                    .is_some_and(|r| Some(&r.frame) == tag.as_ref());
                let aliased = host.map(|s| crate::idrefs::Aliased {
                    frame: s,
                    aliases: &self.conn,
                });
                let routed = route_change(
                    (&entry.mutation, entry.base.as_ref()),
                    entry.refs.as_ref(),
                    // Once mapped, a change without proofs is damaged (rule 4).
                    !mapped,
                    aliased
                        .as_ref()
                        .map(|a| (a as &dyn crate::idrefs::IdentFrame, holds)),
                    tag.as_ref().map(|t| t.epoch.as_str()),
                    (&ids, &*self, host.map(|s| s as &dyn crate::idmap::Frame)),
                )
                .and_then(|routed| {
                    // An edit of a manual record goes to the record it names
                    // (by its number only when it names none: legacy), in
                    // the main computer's numbers, before anything is sent.
                    crate::renumber::route_manual_edit(
                        routed,
                        &edit_source,
                        &ids,
                        host.map(|s| s as &dyn crate::renumber::Records),
                        host.map_or("", |s| s.ident_epoch.as_str()),
                    )
                });
                // An edit without a version of its own is not sent over a
                // newer value the main computer already holds.
                let stale = match (&routed, host_frame.as_deref()) {
                    (Ok((mutation, base, _)), Some(frame)) => {
                        plain_edit_conflict(mutation, base.as_ref(), frame).err()
                    }
                    _ => None,
                };
                if let Some(reason) = stale {
                    let learned = ids.learn(&entry.created, None);
                    let sent = OutboxEntry {
                        mutation: routed
                            .map(|(mutation, ..)| mutation)
                            .unwrap_or_else(|_| entry.mutation.clone()),
                        ..entry.clone()
                    };
                    let mut conflict =
                        card_of(&entry, &sent, &reason, host_frame.as_deref(), Named::InCopy);
                    conflict.identity = identity;
                    carded_now(&mut carded, &conflict);
                    self.finish_outbox_entry(entry.id, &entry.uid, &learned, Some(&conflict))?;
                    pushed_offline = true;
                    continue;
                }
                let creation = crate::renumber::creation_document(&entry.mutation, &entry.created);
                let mut sent = match routed {
                    Ok((mutation, base, refs)) => OutboxEntry {
                        mutation,
                        base,
                        refs,
                        ..entry.clone()
                    },
                    Err(reason) => {
                        let learned = ids.learn(&entry.created, None);
                        if let Some(doc) = creation {
                            creation_results.insert(doc, crate::renumber::CreationOutcome::Refused);
                        }
                        let mut conflict = build_sync_conflict(
                            &entry,
                            &reason,
                            host_frame.as_deref(),
                            Named::Here(&self.conn),
                        );
                        conflict.unresolved = true;
                        conflict.identity = identity;
                        carded_now(&mut carded, &conflict);
                        self.finish_outbox_entry(entry.id, &entry.uid, &learned, Some(&conflict))?;
                        pushed_offline = true;
                        continue;
                    }
                };
                // Before anything leaves: an identity of its own (an older
                // Ponte's entry has none) and the attempt itself, both kept
                // here, so a crash or a lost answer from now on is settled by
                // its receipt (review F3.0a2, findings 2 and 6).
                if !valid_mutation_uid(&sent.uid) {
                    sent.uid = uuid::Uuid::new_v4().simple().to_string();
                }
                self.set_outbox_attempt(entry.id, &entry.uid, &sent.uid, true)?;
                entry.uid = sent.uid.clone();
                let mut reached = false;
                match send_rpc_tracked(
                    &cfg,
                    &RpcRequest::Mutate {
                        actor: sent.actor.clone(),
                        mutation: sent.mutation.clone(),
                        client_schema: crate::storage::FOLDER_CONTENT_SCHEMA,
                        expected_generation: cfg.host_generation.clone(),
                        mutation_uid: sent.uid.clone(),
                        // The rows it inserts there take the identities they
                        // have here: the proof of what depends on them.
                        idents: sent.idents.clone(),
                        refs: sent.refs.clone().map(crate::idrefs::Refs::without_base),
                        // Several saves merged into it: the main computer
                        // leaves the item at the version they left here.
                        leaves: sent.leaves,
                    },
                    &mut reached,
                ) {
                    Ok(RpcResponse::Mutated {
                        reply,
                        snapshot,
                        created,
                        ..
                    }) => {
                        // The answer is used only once its snapshot checks:
                        // otherwise nothing is learned, no frame is kept and
                        // the entry stays queued (it may be applied there:
                        // it keeps its identity for the next send).
                        if let Err(error) = crate::idents::check(&snapshot, None) {
                            self.mark_outbox_attempted(entry.id)?;
                            return Err(error);
                        }
                        let there = match created {
                            Some(there) => there,
                            None => crate::idmap::created_ids(&*snapshot, &sent.mutation, &reply)?,
                        };
                        let learned = ids.learn(&entry.created, Some(&there));
                        if let (Some(doc), Some(outcome)) =
                            (creation, crate::renumber::creation_outcome(Some(&there)))
                        {
                            creation_results.insert(doc, outcome);
                        }
                        self.finish_outbox_entry(entry.id, &entry.uid, &learned, None)?;
                        host_frame = Some(snapshot);
                        pushed_offline = true;
                    }
                    Ok(RpcResponse::AlreadyApplied { bound, .. }) => {
                        crate::idents::keep_bound(&self.conn, &bound)?;
                        // It is there already (its answer was lost, and the
                        // main computer no longer keeps it): the entry goes,
                        // never sent again. What it created is known there
                        // only by its own numbers, so later changes that
                        // depend on those wait as conflicts.
                        let learned = ids.learn(&entry.created, None);
                        self.finish_outbox_entry(entry.id, &entry.uid, &learned, None)?;
                        pushed_offline = true;
                    }
                    // One of its items could not be proven there: a card of
                    // the change as it was made, never applied again by
                    // number (review F3.0a2, finding 7).
                    Ok(RpcResponse::ProofRefused { message }) => {
                        let learned = ids.learn(&entry.created, None);
                        if let Some(doc) = creation {
                            creation_results.insert(doc, crate::renumber::CreationOutcome::Refused);
                        }
                        let mut conflict = build_sync_conflict(
                            &entry,
                            &message,
                            host_frame.as_deref(),
                            Named::Here(&self.conn),
                        );
                        conflict.unresolved = true;
                        conflict.identity = identity;
                        carded_now(&mut carded, &conflict);
                        self.finish_outbox_entry(entry.id, &entry.uid, &learned, Some(&conflict))?;
                        pushed_offline = true;
                    }
                    Ok(RpcResponse::Error { message }) | Err(RpcError::Rejected(message)) => {
                        let learned = ids.learn(&entry.created, None);
                        if let Some(doc) = creation {
                            creation_results.insert(doc, crate::renumber::CreationOutcome::Refused);
                        }
                        let mut conflict = card_of(
                            &entry,
                            &sent,
                            &message,
                            host_frame.as_deref(),
                            Named::InCopy,
                        );
                        conflict.identity = identity;
                        carded_now(&mut carded, &conflict);
                        self.finish_outbox_entry(entry.id, &entry.uid, &learned, Some(&conflict))?;
                        pushed_offline = true;
                    }
                    Ok(_) => {
                        bail!(
                            "Resposta inesperada do computador principal ao enviar as alterações."
                        );
                    }
                    Err(RpcError::Unreachable(msg)) => {
                        if !reached {
                            // It never left: not attempted, as before.
                            self.set_outbox_attempt(entry.id, &entry.uid, &entry.uid, false)?;
                        }
                        // Otherwise it may have been applied: it keeps its
                        // identity and stands alone until the next exchange.
                        bail!("{msg}");
                    }
                }
            }
        }

        // A pending translation means this library still uses its own
        // numbers: only a full copy of the main one settles it.
        // The same for a library upgraded while it held a copy taken before
        // the projects: the main computer may still be at that revision.
        // Only the projects (and the links of the tasks to them) can be
        // missing from such a copy: when the revision turns out to be the
        // same, nothing else of this library is replaced (it may hold work
        // that no queue protects, made in Local mode).
        let numbers_pending = crate::idmap::has_pending(&self.conn)?;
        replacing |= joining_with_items;
        let projects_only = !force_full
            && !replacing
            && !pushed_offline
            && !numbers_pending
            && self.projects_cache_stale();
        // A quiet library not mapped yet (nothing queued or translated)
        // asks the whole snapshot once per revision: at the same revision
        // it takes the identities and settles (adendo §2 rule 3). The try
        // is spent only where the snapshot is compared with this library
        // (`take_identities_from`): a main computer out of reach, or an
        // answer at another revision, leaves it for the next exchange. A
        // library left at schema 21 has no identities to take.
        let settling = !force_full
            && !replacing
            && !pushed_offline
            && !numbers_pending
            && crate::idents::has_idents(&self.conn)?
            && !crate::idents::is_mapped(&self.conn)?
            && self.list_offline_outbox()?.iter().all(|e| e.refs.is_some())
            && crate::idents::meta(&self.conn, "settle_tried_revision")?
                != Some(cfg.synced_revision);
        let since = if force_full
            || replacing
            || pushed_offline
            || numbers_pending
            || projects_only
            || settling
        {
            None
        } else {
            Some(cfg.synced_revision)
        };
        let known_epoch = self.known_host_epoch();
        let ask = |store: &mut Store, since_revision: Option<i64>| match send_rpc_classified(
            &cfg,
            &RpcRequest::Sync {
                since_revision,
                known_epoch: known_epoch.clone(),
            },
        ) {
            Ok(response) => {
                store.note_host_reachability(true);
                Ok(response)
            }
            Err(RpcError::Unreachable(msg)) => {
                store.note_host_reachability(false);
                bail!("{msg}");
            }
            Err(RpcError::Rejected(msg)) => bail!("{msg}"),
        };
        let mut response = ask(&mut *self, since)?;
        if let RpcResponse::Snapshot(snapshot) = &response {
            crate::idents::check(snapshot, None)?;
        }
        let broken = match &response {
            RpcResponse::UpToDate {
                revision,
                generation,
                ..
            } => self.host_history_notice(&cfg, *revision, generation),
            RpcResponse::Snapshot(snapshot) => {
                self.host_history_notice(&cfg, snapshot.revision, &snapshot.generation)
            }
            _ => None,
        };
        if let Some(notice) = broken {
            ensure!(accept_host_history, "{notice}");
            // Confirmed: this copy becomes the main computer's, whole.
            replacing = true;
            if matches!(response, RpcResponse::UpToDate { .. }) {
                response = ask(&mut *self, None)?;
                if let RpcResponse::Snapshot(snapshot) = &response {
                    crate::idents::check(snapshot, None)?;
                }
            }
        }
        match response {
            RpcResponse::UpToDate { generation, .. } => {
                if cfg.host_generation.is_empty() && !generation.is_empty() {
                    let mut known = cfg.clone();
                    known.host_generation = generation;
                    write_intranet_config(&self.conn, &known)?;
                }
                Ok(pushed_offline)
            }
            RpcResponse::Snapshot(snapshot) => {
                if projects_only && snapshot.revision == cfg.synced_revision {
                    let changed = self.take_projects_from(&snapshot)?;
                    // With the projects taken, this library may now be the
                    // main computer's, row for row: settling, the same
                    // snapshot settles it in this exchange.
                    if settling {
                        self.take_identities_from(&snapshot, true)?;
                    }
                    return Ok(changed);
                }
                // At the revision this copy already holds, the main computer
                // answers with its snapshot only because this library never
                // took its identities (V2): before F2b the answer was "up to
                // date" and this library stayed as it is (work kept here at
                // that revision included). Only the identities are taken,
                // and only when the content is the same (and, settling, the
                // mapping with them).
                if !replacing
                    && (since == Some(cfg.synced_revision) || settling)
                    && snapshot.revision == cfg.synced_revision
                {
                    return self.take_identities_from(&snapshot, settling);
                }
                #[cfg(any(test, feature = "test-support"))]
                if crate::idents::hooks::FAIL_TEAM_ADOPTION.with(|c| c.replace(false)) {
                    bail!("falha injetada antes da adoção (teste)");
                }
                let cfg_clone = cfg.clone();
                let epoch = snapshot.ident_epoch.clone();
                if !replacing {
                    self.apply_snapshot_and(
                        &snapshot,
                        |file_id, capture_id| fetch_remote_pdf(&cfg_clone, file_id, capture_id),
                        |id| fetch_remote_attachment(&cfg_clone, id),
                        |tx| {
                            ensure_queue_settled(tx, &[])?;
                            adopted_from_host(tx, &epoch)?;
                            settle_mapping(tx, !epoch.is_empty())
                        },
                    )?;
                    return Ok(true);
                }
                // What comes from outside is fetched and checked first; only
                // then is the library kept, whole and verified (one copy per
                // library state, reused by a retry), and only then replaced.
                // The queued changes become conflicts in the very transaction
                // that adopts the replacement: a failure anywhere before it
                // (a file that does not come, a dropped connection) leaves the
                // library and the queue exactly as they were.
                let backup: std::cell::RefCell<Option<PathBuf>> = Default::default();
                let original_schema = snapshot.schema_version;
                let snapshot =
                    if pure && snapshot.schema_version < crate::storage::FOLDER_CONTENT_SCHEMA {
                        let mut whole = snapshot;
                        whole.schema_version = crate::storage::FOLDER_CONTENT_SCHEMA;
                        whole
                    } else {
                        snapshot
                    };
                let moved: Vec<(i64, String)> = replaced_queue
                    .iter()
                    .map(|entry| (entry.id, entry.uid.clone()))
                    .collect();
                self.apply_snapshot_staged(
                    &snapshot,
                    |file_id, capture_id| fetch_remote_pdf(&cfg_clone, file_id, capture_id),
                    |id| fetch_remote_attachment(&cfg_clone, id),
                    |store| {
                        *backup.borrow_mut() = store.backup_before_replacement()?;
                        Ok(())
                    },
                    |tx| {
                        let kept = backup.borrow().as_ref().map_or_else(
                            || "(sem arquivo)".to_owned(),
                            |p| p.display().to_string(),
                        );
                        let reason = if joining_with_items {
                            format!("Este computador entrou na equipe com um acervo próprio, que foi substituído pelo do computador principal; esta alteração não foi enviada. Uma cópia do acervo anterior a esta substituição ficou em {kept}.")
                        } else {
                            format!("O computador principal voltou a uma história anterior; esta alteração não foi enviada. Uma cópia do acervo anterior a esta substituição ficou em {kept}.")
                        };
                        ensure_queue_settled(tx, &moved)?;
                        adopted_from_host(tx, &epoch)?;
                        // What kind of copy this library really holds.
                        record_cache_schema(tx, original_schema)?;
                        for entry in &replaced_queue {
                            let mut conflict =
                                build_sync_conflict(entry, &reason, Some(&snapshot), Named::Gone);
                            conflict.unresolved = true;
                            insert_conflict(tx, &conflict)?;
                        }
                        delete_sent_outboxes(tx, &moved)?;
                        settle_mapping(tx, !epoch.is_empty())
                    },
                )?;
                Ok(true)
            }
            RpcResponse::Error { message } => bail!("{message}"),
            _ => bail!("Resposta inesperada do computador principal durante a sincronização."),
        }
    }

    /// The snapshot of the main computer at the revision this library
    /// already holds (see `sync_from_host_inner`): when its content is this
    /// library's, row for row, this library takes its identities and its
    /// epoch; otherwise nothing changes. `settling`: this is the one try of
    /// that revision (adendo §2 rule 3), recorded with the comparison.
    /// Answers whether anything visible changed (never).
    pub(crate) fn take_identities_from(
        &mut self,
        snapshot: &CabinetSnapshot,
        settling: bool,
    ) -> Result<bool> {
        let content = |snapshot: &CabinetSnapshot| -> Result<serde_json::Value> {
            let mut plain = snapshot.clone();
            plain.idents.clear();
            plain.ident_epoch.clear();
            plain.generation.clear();
            Ok(serde_json::to_value(plain)?)
        };
        // One state of this library: read and, when equal, rekeyed in the
        // same transaction.
        let tx = self.conn.unchecked_transaction()?;
        // A mapped library numbers the mapped kinds its own way and already
        // holds their identities: a comparison by number proves nothing
        // there (F3.1a), so nothing is taken.
        let numbered_here = crate::idents::is_mapped(&tx)?
            && crate::idents::KINDS
                .iter()
                .any(|(kind, _)| crate::mapper::addressed(kind));
        let here = {
            let mut mine = self.export_snapshot()?;
            mine.revision = snapshot.revision;
            content(&mine)?
        };
        if !numbered_here && here == content(snapshot)? && crate::idents::has_idents(&tx)? {
            crate::idents::adopt_triples(&tx, snapshot)?;
            adopted_from_host(&tx, &snapshot.ident_epoch)?;
            settle_mapping(&tx, !snapshot.ident_epoch.is_empty())?;
        }
        if settling {
            crate::idents::set_meta(&tx, "settle_tried_revision", snapshot.revision)?;
        }
        tx.commit()?;
        Ok(false)
    }

    /// The copy this library holds is at the revision of the main computer
    /// but predates the projects: takes from `snapshot` only what that copy
    /// could not carry (the projects, the versions kept for them, deleted
    /// ones included, and the link of the tasks to them) and records that the
    /// copy now knows them. Whatever this library already has stays as it
    /// is: tasks, edits made in Local mode, projects made here.
    pub(crate) fn take_projects_from(&mut self, snapshot: &CabinetSnapshot) -> Result<bool> {
        // A main computer that cannot carry projects has nothing to give.
        if snapshot.schema_version < PROJECTS_SCHEMA {
            return Ok(false);
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut changed = false;
        let known: std::collections::BTreeSet<String> = tx
            .prepare("SELECT uid FROM projects")?
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<_>>()?;
        let missing: Vec<crate::projects::Project> = snapshot
            .projects
            .iter()
            .filter(|p| !known.contains(&p.uid))
            .cloned()
            .collect();
        if !missing.is_empty() {
            crate::projects::apply_projects(&tx, &missing)?;
            changed = true;
        }
        for (kind, item_id, meta) in snapshot
            .item_versions
            .iter()
            .filter(|(k, _, _)| k == "project")
        {
            changed |= tx.execute(
                "INSERT OR IGNORE INTO item_versions(kind,item_id,version,payload) VALUES(?1,?2,?3,?4)",
                params![
                    kind,
                    item_id,
                    meta.version,
                    seal(&serde_json::to_vec(meta)?)?
                ],
            )? > 0;
        }
        for task in snapshot
            .tasks
            .iter()
            .filter(|t| !t.uid.is_empty() && !t.project_uid.is_empty())
        {
            let row: Option<Vec<u8>> = tx
                .query_row("SELECT payload FROM tasks WHERE id=?1", [task.id], |r| {
                    r.get(0)
                })
                .optional()?;
            let Some(mut mine) = row
                .and_then(|blob| unseal(&blob).ok())
                .and_then(|plain| serde_json::from_slice::<Task>(&plain).ok())
            else {
                continue;
            };
            let exists = tx
                .query_row(
                    "SELECT 1 FROM projects WHERE uid=?1",
                    [&task.project_uid],
                    |_| Ok(()),
                )
                .optional()?
                .is_some();
            if mine.uid == task.uid
                && mine.document_id == task.document_id
                && mine.project_uid.is_empty()
                && exists
            {
                mine.project_uid = task.project_uid.clone();
                tx.execute(
                    "UPDATE tasks SET payload=?1 WHERE id=?2",
                    params![seal(&serde_json::to_vec(&mine)?)?, task.id],
                )?;
                changed = true;
            }
        }
        // Done once: the next polls are the usual cheap ones.
        record_cache_schema(&tx, snapshot.schema_version)?;
        tx.commit()?;
        Ok(changed)
    }

    /// Exchange with the transport files of the shared-folder mode. Reads
    /// every reachable folder, reconciles on a temporary library (newest
    /// copy as base, then changes from other copies that it lacks, then this
    /// computer's queue), writes the result to every reachable folder and
    /// only then updates the local library. Conflicts go to the same screen
    /// as in the connected mode. `allow_replace` confirms, on a computer
    /// joining with its own documents, that they will be replaced.
    pub fn sync_with_folders(
        &mut self,
        cfg: &IntranetConfig,
        key: &str,
        allow_replace: bool,
        reporter: &crate::ai::Reporter,
    ) -> Result<FolderSyncReport> {
        let report = self.sync_with_folders_inner(cfg, key, allow_replace, reporter)?;
        #[cfg(test)]
        crate::idents::test_support::check_f1_step(&self.conn, "uma troca pela pasta");
        Ok(report)
    }

    fn sync_with_folders_inner(
        &mut self,
        cfg: &IntranetConfig,
        key: &str,
        allow_replace: bool,
        reporter: &crate::ai::Reporter,
    ) -> Result<FolderSyncReport> {
        use crate::sharedfolder::{self, Found, JournalEntry};
        // Open only to be looked at: before anything is listed or read.
        self.refuse_in_consult()?;
        ensure!(!self.transport_off, TRANSPORT_OFF);
        ensure!(
            cfg.mode == IntranetMode::SharedFolder,
            "A pasta compartilhada não está ativa neste computador."
        );
        cfg.validate()?;
        ensure!(
            !key.is_empty(),
            "Informe a senha de sincronização em Ajustes ▸ Equipe e sincronização."
        );
        let phone = self.folder_role == crate::formatfloor::FolderRole::Phone;
        let paths = cfg.folder_paths();
        let mut report = FolderSyncReport::default();
        reporter.step("Lendo as pastas…");
        // What each file read starts with (magic and header, salt and nonce
        // included): a writer compares it, byte for byte, right before it
        // replaces the file (design F2b §3.2).
        let mut expected: BTreeMap<PathBuf, Option<Vec<u8>>> = BTreeMap::new();
        // Copies of format 8 at a configured path, files of format 9 (at a
        // configured path or beside one), stubs and paths with nothing.
        let mut copies = Vec::new();
        let mut nines: Vec<sharedfolder::Copy> = Vec::new();
        let mut stubs: Vec<(PathBuf, sharedfolder::Header, String)> = Vec::new();
        let mut absent = Vec::new();
        // The lineages the configured paths hold, in the order of the list.
        let mut seen_lineages: Vec<String> = Vec::new();
        // First the configured paths themselves.
        let mut reachable: Vec<(PathBuf, bool)> = Vec::new();
        for path in &paths {
            let folder = path.parent().context("Caminho de pasta inválido.")?;
            if !folder.is_dir() {
                report.unreachable.push(path.display().to_string());
                continue;
            }
            expected.insert(path.clone(), sharedfolder::header_line(path)?);
            let mut is_nine = false;
            let read = sharedfolder::read_any(path, key);
            // Recorded as soon as it is read (a later path that cannot be
            // read must not make this device forget a 9 it saw), with the
            // level of the file read: never more than was seen.
            let observed = match &read {
                Ok(Some(Found::Copy(c))) if c.header.format >= sharedfolder::FORMAT_9 => {
                    Some((c.header.lineage.clone(), c.header.level))
                }
                Ok(Some(Found::Moved { header, .. })) => {
                    Some((header.lineage.clone(), header.level))
                }
                _ => None,
            };
            if let Some((seen, level)) = observed {
                // The lineage this exchange takes: the configured one, else
                // the first one a configured path holds (this one, when no
                // path before it held any: the first link).
                let selected = if cfg.folder_lineage.trim().is_empty() {
                    seen_lineages.first().unwrap_or(&seen)
                } else {
                    &cfg.folder_lineage
                };
                if seen == *selected {
                    self.raise_floor(&seen, nine_floor(level))?;
                }
            }
            match read {
                Ok(Some(Found::Copy(copy))) => {
                    seen_lineages.push(copy.header.lineage.clone());
                    if copy.header.format >= sharedfolder::FORMAT_9 {
                        is_nine = true;
                        nines.push(copy);
                    } else {
                        copies.push(copy);
                    }
                }
                Ok(Some(Found::Moved { header, moved_to })) => {
                    seen_lineages.push(header.lineage.clone());
                    stubs.push((path.clone(), header, moved_to))
                }
                Ok(None) => absent.push(path.clone()),
                Err(error) => bail!("{}: {error}", path.display()),
            }
            reachable.push((path.clone(), is_nine));
        }
        // The lineage of this folder: the one this computer knows, else the
        // one the first configured path holds (list order), else the one of
        // the first file of format 9 beside a configured path (the old name
        // gone), else a new one.
        let mut lineage = if !cfg.folder_lineage.trim().is_empty() {
            Some(cfg.folder_lineage.clone())
        } else {
            seen_lineages.first().cloned()
        };
        // On a computer, for each configured path that is not itself a file
        // of format 9: (the path, its file of format 9, whether that one is
        // a 9 of this folder). Classified by what the file says, never by
        // its name.
        let mut entries: Vec<(PathBuf, PathBuf, bool)> = Vec::new();
        // A name of format 9 taken by something that is not a 9 of this
        // folder: it postpones the promotion, never the exchange.
        let mut nine_blocked: Vec<String> = Vec::new();
        for (path, is_nine) in &reachable {
            if phone || *is_nine {
                continue;
            }
            let nine = sharedfolder::nine_path(path);
            expected.insert(
                nine.clone(),
                sharedfolder::header_line(&nine).unwrap_or(None),
            );
            let read = if nine.exists() {
                sharedfolder::read_any(&nine, key)
            } else {
                Ok(None)
            };
            let name = nine
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let mut good = false;
            match read {
                Ok(Some(Found::Copy(copy)))
                    if copy.header.format >= sharedfolder::FORMAT_9
                        && lineage.as_ref().is_none_or(|l| *l == copy.header.lineage) =>
                {
                    lineage.get_or_insert_with(|| copy.header.lineage.clone());
                    good = true;
                    nines.push(copy);
                }
                Ok(None) => {}
                _ => nine_blocked.push(format!(
                    "Já existe {name} nesta pasta e não é do formato novo deste acervo; renomeie-o ou retire-o para continuar a atualização"
                )),
            }
            entries.push((path.clone(), nine, good));
        }
        ensure!(
            !(copies.is_empty() && nines.is_empty() && stubs.is_empty() && absent.is_empty()),
            "Nenhuma pasta está acessível agora ({}). Conecte o pendrive ou espere a nuvem ficar disponível.",
            report.unreachable.join("; ")
        );
        let lineage = lineage.unwrap_or_else(|| uuid::Uuid::new_v4().simple().to_string());
        // This computer's own last written copy, kept beside the library:
        // if another member overwrites the folder copy from an old base
        // (a phone whose Drive app served a cached file, two computers
        // writing at once), what this computer wrote comes back from here.
        let guard_path = self.guard_copy_path();
        let mut guard_header = guard_path
            .as_ref()
            .and_then(|path| sharedfolder::read_header(path).ok().flatten());
        // The minimum format this device has seen of this folder: every 9
        // or stub of it read now raises it at once, before anything else can
        // stop the exchange (it never goes down). Its level is the highest
        // of the authenticated files read (the guard's header alone is not
        // authenticated: it says format 9, never a level).
        let guard_is_nine = guard_header
            .as_ref()
            .is_some_and(|h| h.lineage == lineage && h.format >= sharedfolder::FORMAT_9);
        let seen_level = nines
            .iter()
            .map(|c| &c.header)
            .chain(stubs.iter().map(|(_, h, _)| h))
            .filter(|h| h.lineage == lineage)
            .map(|h| h.level)
            .max();
        // The guard counts too, read authenticated, when its header says a
        // level that would raise the floor: before any copy is taken as the
        // base, so no 9 below it is one.
        let guard_level = match (&guard_path, &guard_header) {
            (Some(path), Some(header))
                if guard_is_nine
                    && header.level > seen_level.unwrap_or(0)
                    && header.level > self.floor(&lineage)?.level =>
            {
                sharedfolder::read(path, key)
                    .ok()
                    .flatten()
                    .filter(|c| {
                        c.header.lineage == lineage && c.header.format >= sharedfolder::FORMAT_9
                    })
                    .map(|c| c.header.level)
            }
            _ => None,
        };
        let seen_level = seen_level.max(guard_level);
        if seen_level.is_some() || guard_is_nine {
            self.raise_floor(&lineage, nine_floor(seen_level.unwrap_or(0)))?;
        }
        // Once this device has seen a 9 of this folder, a file of format 8
        // of ANOTHER lineage at a configured path is what an older Ponte
        // wrote there (an empty name looks like a new folder to it): it is
        // kept aside and named, and the stub goes back (never an error).
        let mut strangers: Vec<PathBuf> = Vec::new();
        if self.floor(&lineage)?.format >= sharedfolder::FORMAT_9 {
            copies.retain(|c| {
                let stranger = c.header.lineage != lineage;
                if stranger {
                    strangers.push(c.path.clone());
                }
                !stranger
            });
        }
        for (path, header) in nines
            .iter()
            .chain(copies.iter())
            .map(|c| (&c.path, &c.header))
            .chain(stubs.iter().map(|(p, h, _)| (p, h)))
        {
            ensure!(
                header.lineage == lineage,
                "A pasta {} contém outro acervo, não o deste computador. Retire-a da lista ou escolha outro arquivo.",
                path.display()
            );
            ensure!(
                sharedfolder::schema_readable(header),
                "A cópia em {} foi gravada por um Ponte mais novo; atualize o Ponte neste computador.",
                path.display()
            );
        }
        // Every file of format 9 is checked before it is chosen or used.
        for copy in &nines {
            crate::idents::check(&copy.payload.snapshot, Some(&copy.header))
                .with_context(|| copy.path.display().to_string())?;
        }
        let floor = self.floor(&lineage)?;
        let nine_mode = floor.format >= sharedfolder::FORMAT_9;
        // Whether this library already cut or took a 9 of this folder.
        let (origin, origin_lineage, _) = crate::idents::origin(&self.conn)?;
        let cut_here = matches!(origin.as_str(), "stamped" | "adopted")
            && origin_lineage.as_deref() == Some(lineage.as_str());
        // Taking the first 9 of this folder: until every configured mirror
        // holds it (a promotion stopped half-way), nothing is adopted and no
        // old name gets its stub.
        let completing = nine_mode && !cut_here;
        if completing && !phone && !report.unreachable.is_empty() {
            bail!(
                "A atualização do arquivo da pasta ainda não terminou: {} não {} acessível agora. Conecte ou retire da lista e sincronize de novo; até lá nada é substituído.",
                report.unreachable.join(", "),
                if report.unreachable.len() == 1 { "está" } else { "estão" }
            );
        }
        if phone && (!stubs.is_empty() || (nine_mode && nines.is_empty())) {
            // The phone never follows a stub by itself: the person picks
            // the new file once (its Drive permission is per file).
            let name = stubs
                .first()
                .map(|(_, _, to)| to.clone())
                .unwrap_or_else(|| format!("ponte-sync{}.ponte", sharedfolder::NINE_SUFFIX));
            bail!("O arquivo da pasta foi atualizado. Escolha em Ajustes o arquivo {name}, na mesma pasta do Drive.");
        }
        // The copies this exchange works with, and the old ones it only
        // takes changes from (design §3.5).
        let mut donors: Vec<sharedfolder::Copy> = Vec::new();
        // Paths that get the stub back, pointing to their file of format 9.
        let mut stub_targets: Vec<(PathBuf, String)> = Vec::new();
        // Files of format 9 below the level of the floor (F3, adendo §1): an
        // older Ponte of format 9 wrote them, or they were restored later.
        // Never a base again: their changes are taken as an old copy's
        // (Q6), and each path is written again, kept aside first.
        let mut stale_nines: Vec<sharedfolder::Copy> = Vec::new();
        // The guard became a donor: kept aside before it is replaced.
        let mut guard_demoted = false;
        if nine_mode {
            let (fresh, stale) = std::mem::take(&mut nines)
                .into_iter()
                .partition(|c| c.header.level >= floor.level);
            nines = fresh;
            stale_nines = stale;
            if nines.is_empty() {
                let name = stale_nines
                    .first()
                    .and_then(|c| c.path.file_name())
                    .or_else(|| {
                        entries
                            .iter()
                            .find(|(_, _, good)| !good)
                            .and_then(|(_, nine, _)| nine.file_name())
                    })
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "o arquivo do formato novo".to_owned());
                bail!(
                    "A pasta foi atualizada, mas {name} ainda não chegou a este computador. Espere a nuvem sincronizar e tente de novo."
                );
            }
            if let Some(blocked) = nine_blocked.first() {
                bail!("{blocked}.");
            }
            // Every copy of format 8 read now is an old one: a donor.
            donors = std::mem::take(&mut copies);
            // The paths with nothing get their file of format 9 beside them
            // (and the stub); on the phone, a pending path with nothing is
            // simply not there.
            absent.clear();
            for (path, nine, good) in &entries {
                let name = nine
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                if !good {
                    absent.push(nine.clone());
                }
                let stub_ok = stubs
                    .iter()
                    .any(|(p, _, to)| p == path && to.eq_ignore_ascii_case(&name));
                if !stub_ok {
                    stub_targets.push((path.clone(), name));
                }
            }
            for stale in &stale_nines {
                absent.push(stale.path.clone());
            }
            // The guard is this computer's last write; one of format 8, or
            // a 9 below the floor's level, is an old copy now (kept aside
            // before it is rewritten, readable or not).
            if let (Some(path), Some(header)) = (&guard_path, &guard_header) {
                if header.lineage == lineage
                    && (header.format < sharedfolder::FORMAT_9 || header.level < floor.level)
                {
                    if let Ok(Some(copy)) = sharedfolder::read(path, key) {
                        donors.push(copy);
                    }
                    guard_header = None;
                    guard_demoted = true;
                }
            }
            copies = std::mem::take(&mut nines);
        }
        let stale_paths: Vec<PathBuf> = stale_nines.iter().map(|c| c.path.clone()).collect();
        donors.extend(stale_nines);
        // The guard copy counts only as this computer's last write: same
        // library, written by this computer, not older than the last
        // exchange (a guard whose write failed is stale and would roll
        // changes back). Anything else is removed and written again; in a
        // folder of format 9, an old one is kept aside instead.
        let guard_trusted = guard_header.as_ref().is_some_and(|h| {
            h.lineage == lineage
                && h.writer == cfg.folder_writer
                && h.revision >= cfg.synced_revision
                && sharedfolder::schema_readable(h)
                && (h.format >= sharedfolder::FORMAT_9) == nine_mode
        });
        if guard_header.is_some() && !guard_trusted && !nine_mode {
            if let Some(path) = &guard_path {
                let _ = std::fs::remove_file(path);
            }
        }
        sharedfolder::sort_newest_first(&mut copies);
        let outbox = self.list_offline_outbox()?;
        // Its body is read only when someone wrote after it (the newest
        // folder copy is not this very copy): the usual exchange with
        // nothing new pays for the header alone.
        let guard: Option<sharedfolder::Copy> = match (&guard_path, &guard_header) {
            (Some(path), Some(header)) if guard_trusted => {
                let same = copies.first().is_some_and(|best| {
                    best.header.revision == header.revision
                        && best.header.writer == header.writer
                        && best.header.written_at == header.written_at
                });
                if same || copies.is_empty() {
                    None
                } else {
                    sharedfolder::read(path, key).ok().flatten()
                }
            }
            _ => None,
        };
        let first_write = copies.is_empty();
        let mut joining = false;
        let mut pure = false;
        if let Some(best) = copies.first() {
            // Older than what this computer last wrote: either the cloud has
            // not delivered that write yet (the folder copy is part of what
            // this computer wrote: wait), or someone wrote over it from an
            // old base (it carries changes this computer never saw: merge,
            // the guard copy brings back what was lost).
            let overwritten = guard.as_ref().is_some_and(|g| {
                best.payload
                    .applied
                    .iter()
                    .any(|uid| !g.payload.applied.contains(uid))
            });
            // The first file of format 9 this library takes may carry a
            // lower revision than the last 8 it exchanged (another device
            // went on in 8 for a while): the format decides then, not the
            // revision (design F2b §3.5).
            // Only before this library took any 9 of this folder: after that,
            // an older 9 (of another epoch too) is refused like any older copy.
            let first_nine = completing;
            // Nor a base of a higher level than the copy this library last
            // matched (a proven move from 9/1 to 9/2, adendo §1): the 9/1
            // copies went on in revisions of their own, and are donors now
            // (Q6). The level is the one recorded with the revision; for a
            // library a Ponte before F3 matched, its guard proves it, read
            // authenticated, at the very revision and content recorded.
            let matched_level = if cfg.synced_level > 0 {
                Some(cfg.synced_level)
            } else {
                donors
                    .iter()
                    .find(|c| {
                        guard_path.as_deref() == Some(c.path.as_path())
                            && c.header.format >= sharedfolder::FORMAT_9
                            && c.header.lineage == lineage
                            && c.header.writer == cfg.folder_writer
                            && c.header.revision == cfg.synced_revision
                            && !cfg.folder_identity.is_empty()
                            && c.content_identity() == cfg.folder_identity
                    })
                    .map(|c| c.header.level)
            };
            let level_up = nine_mode && matched_level.is_some_and(|l| best.header.level > l);
            ensure!(
                best.header.revision >= cfg.synced_revision
                    || overwritten
                    || first_nine
                    || level_up,
                "A pasta ainda não recebeu a versão mais recente (revisão {} na pasta, {} neste computador). Espere a nuvem terminar de sincronizar e tente de novo.",
                best.header.revision,
                cfg.synced_revision
            );
            // Joining: this computer never exchanged with this lineage. A copy
            // this very computer wrote proves otherwise, even when the local
            // bookkeeping was lost (a window of 0.18.0 overwrote it).
            let wrote_a_copy = copies.iter().any(|c| c.header.writer == cfg.folder_writer);
            joining =
                cfg.synced_revision == 0 && cfg.folder_lineage.trim().is_empty() && !wrote_a_copy;
            // Anything in the library counts (not only documents: tasks,
            // projects, resources, templates, the Lixeira…): it is all
            // replaced by the folder's library.
            let local_items = if joining {
                self.local_items_summary()?
            } else {
                None
            };
            // A restored or imported library joins as a pure replacement,
            // whatever the inventory counts now.
            let restored = joining && self.is_recovery_library();
            let local_items = match local_items {
                None if restored => Some("conteúdo próprio (é um acervo restaurado)".to_owned()),
                other => other,
            };
            if let Some(items) = &local_items {
                ensure!(
                    allow_replace,
                    "{CONFIRM_REPLACE} Este computador ainda não sincronizou com esta pasta e tem {items} no acervo. Ao sincronizar pela primeira vez, o acervo daqui será substituído pelo da pasta ({}); o que só existe aqui deixa de aparecer. Nada foi gravado na pasta nem substituído aqui. Se você confirmar, uma cópia do acervo daqui é guardada primeiro{}.",
                    sharedfolder::describe(&best.header),
                    self.replacement_backup_dir()
                        .map(|dir| format!(" em {}", dir.display()))
                        .unwrap_or_default()
                );
                // Confirmed: kept whole and verified before anything changes.
                self.backup_before_replacement()?;
                // A restored or imported library: what the question says,
                // nothing of it goes to the folder.
                pure = restored;
            }
        }
        // The promotion of the folder to the shared file of format 9 (design
        // §3.4): attempted by a computer of this build whose identities are
        // still provisional, on a folder still at format 8. Conditions P2-P4
        // and P6 are read here; P5 after the queue was replayed.
        let mut promote: Option<Vec<(PathBuf, PathBuf)>> = None;
        // Eligibility is the state of THIS folder: identities that came from
        // another folder or served a team (origin `host`) never stop it; only
        // a library that already took or cut a 9 of this very lineage does
        // (its 9 is out there: never cut again).
        let p1 = !phone
            && !nine_mode
            && promotion_on()
            && crate::idents::has_idents(&self.conn)?
            && !cut_here;
        if p1 && !first_write && !joining && !pure {
            let reason = self.promotion_obstacle(
                key,
                &report,
                &nine_blocked,
                &copies,
                guard_header.as_ref(),
                &entries,
            )?;
            match reason {
                Some(reason) => report.promotion_wait = Some(promotion_wait_line(&reason)),
                None => {
                    promote = Some(
                        entries
                            .iter()
                            .map(|(path, nine, _)| (path.clone(), nine.clone()))
                            .collect(),
                    )
                }
            }
        }
        // The guard copy joins the copies read (never as a folder, never in
        // place of an empty folder): its changes missing from the newest
        // copy are merged like any other.
        let guard_missing = guard_path.is_some() && !guard_trusted;
        if let Some(copy) = guard {
            copies.push(copy);
            sharedfolder::sort_newest_first(&mut copies);
        }
        // Changes other copies carry that the newest one never received.
        let best_applied: std::collections::BTreeSet<String> = copies
            .first()
            .map(|c| c.payload.applied.iter().cloned().collect())
            .unwrap_or_default();
        let mut foreign: Vec<(JournalEntry, usize)> = Vec::new();
        // Copies that carry something the base cannot give back: they are
        // kept aside before the folder is rewritten (see below). A 9 below
        // the floor's level is always one of them.
        let mut preserve: Vec<PathBuf> = stale_paths;
        for (index, copy) in copies.iter().enumerate().skip(1) {
            let missing_from_journal = copy
                .payload
                .applied
                .iter()
                .filter(|uid| {
                    !best_applied.contains(*uid)
                        && !copy.payload.journal.iter().any(|e| &e.uid == *uid)
                })
                .count();
            if missing_from_journal > 0 && guard_path.as_deref() != Some(copy.path.as_path()) {
                report.notes.push(format!(
                    "{}: {} antigas não puderam ser recuperadas (o histórico dessa cópia já foi resumido).",
                    copy.path.display(),
                    plural(missing_from_journal, "alteração", "alterações")
                ));
                preserve.push(copy.path.clone());
            }
            for entry in &copy.payload.journal {
                if !best_applied.contains(&entry.uid)
                    && !foreign.iter().any(|(e, _)| e.uid == entry.uid)
                {
                    foreign.push((entry.clone(), index));
                }
            }
        }
        foreign
            .sort_by(|a, b| (a.0.revision, &a.0.created_at).cmp(&(b.0.revision, &b.0.created_at)));
        // Two copies at the same revision that took the same changes and yet
        // hold different content diverged in a way no journal explains: the
        // base wins and the other is kept aside, so every computer ends with
        // the same mirrors and nothing is only in one of them.
        if let Some(best) = copies.first() {
            let best_applied_list: std::collections::BTreeSet<&String> =
                best.payload.applied.iter().collect();
            let mut best_identity: Option<String> = None;
            for copy in copies.iter().skip(1) {
                if copy.header.revision != best.header.revision
                    || copy.header.schema_version != best.header.schema_version
                    || guard_path.as_deref() == Some(copy.path.as_path())
                    || preserve.contains(&copy.path)
                    || copy
                        .payload
                        .applied
                        .iter()
                        .collect::<std::collections::BTreeSet<_>>()
                        != best_applied_list
                {
                    continue;
                }
                let identity = best_identity.get_or_insert_with(|| best.content_identity());
                if copy.content_identity() != *identity {
                    report.notes.push(format!(
                        "{}: tem o mesmo histórico de alterações da cópia mais recente, mas conteúdo diferente.",
                        copy.path.display()
                    ));
                    preserve.push(copy.path.clone());
                }
            }
        }
        let lagging = copies
            .iter()
            .skip(1)
            .any(|c| copies[0].header.revision > c.header.revision)
            || !absent.is_empty()
            || guard_missing;
        if !first_write
            && promote.is_none()
            && donors.is_empty()
            && stub_targets.is_empty()
            && outbox.is_empty()
            && foreign.is_empty()
            && copies[0].header.revision == cfg.synced_revision
            && !lagging
            // Every 9 below the level of this build is written again, even
            // with the very same content (F3, adendo §1).
            && (!nine_mode
                || (copies.iter().all(|c| c.header.level >= sharedfolder::LEVEL)
                    && guard_header
                        .as_ref()
                        .is_none_or(|h| h.level >= sharedfolder::LEVEL)))
            && preserve.is_empty()
            // The same revision is not the same content: two computers that
            // wrote different things at one revision must not both stay
            // where they are. (Not asked of a copy this very computer wrote
            // last, which is its own content by construction.)
            && (cfg.folder_identity.is_empty()
                || (copies[0].header.writer == cfg.folder_writer
                    && !guard_missing)
                || copies[0].content_identity() == cfg.folder_identity)
            // Every other copy holds that same content: the same write, or
            // equal content (a copy at the same revision with other content
            // is merged, and kept aside if it holds what the result lacks).
            && copies.iter().skip(1).all(|c| {
                guard_path.as_deref() == Some(c.path.as_path())
                    || (c.header.revision == copies[0].header.revision
                        && c.header.writer == copies[0].header.writer
                        && c.header.written_at == copies[0].header.written_at)
                    || c.content_identity() == copies[0].content_identity()
            })
        {
            report.revision = cfg.synced_revision;
            return Ok(report);
        }

        let temp_dir = crate::paths::data_dir()?.join("temp");
        std::fs::create_dir_all(&temp_dir)?;
        let temp_path = temp_dir.join(format!("sync-{}.sqlite3", uuid::Uuid::new_v4().simple()));
        let plan = FolderPlan {
            completing,
            guard_demoted,
            strangers,
            nine: nine_mode,
            donors,
            stub_targets,
            promote,
            expected,
        };
        let result = self.reconcile_with_folders(
            cfg,
            key,
            &lineage,
            &copies,
            &absent,
            foreign,
            outbox,
            first_write,
            joining,
            pure,
            guard_path.as_deref(),
            &preserve,
            &temp_path,
            reporter,
            report,
            plan,
        );
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", temp_path.display()));
        }
        result
    }

    /// Why the folder cannot be promoted to the shared file of format 9 in
    /// this exchange (conditions P2-P4 and P6 of design §3.4), in words for
    /// the person; `None` when nothing stands in the way.
    fn promotion_obstacle(
        &self,
        key: &str,
        report: &FolderSyncReport,
        nine_blocked: &[String],
        copies: &[crate::sharedfolder::Copy],
        guard: Option<&crate::sharedfolder::Header>,
        entries: &[(PathBuf, PathBuf, bool)],
    ) -> Result<Option<String>> {
        if !report.unreachable.is_empty() {
            return Ok(Some(format!(
                "{} não {} acessível agora; conecte ou retire da lista",
                report.unreachable.join(", "),
                if report.unreachable.len() == 1 {
                    "está"
                } else {
                    "estão"
                }
            )));
        }
        if let Some(blocked) = nine_blocked.first() {
            return Ok(Some(blocked.clone()));
        }
        if let Some(best) = copies.first() {
            // No divergence: every copy at the same revision with the same
            // content (a mirror rewritten by a later exchange carries
            // another moment, never other content).
            let identity = best.content_identity();
            if !copies.iter().skip(1).all(|c| {
                c.header.revision == best.header.revision && c.content_identity() == identity
            }) {
                return Ok(Some(
                    "as cópias das pastas ainda não estão iguais; a próxima sincronização as iguala"
                        .into(),
                ));
            }
            if let Some(guard) = guard {
                // The same write, or this computer's own copy of the very
                // same content (written when it joined).
                let same_content = || {
                    self.guard_copy_path()
                        .and_then(|path| crate::sharedfolder::read(&path, key).ok().flatten())
                        .is_some_and(|copy| copy.content_identity() == identity)
                };
                if guard.lineage != best.header.lineage
                    || guard.revision != best.header.revision
                    || (guard.writer != best.header.writer && !same_content())
                {
                    return Ok(Some(
                        "a cópia de segurança deste computador não é a mesma da pasta; a próxima sincronização as iguala"
                            .into(),
                    ));
                }
            }
        }
        if crate::idmap::has_pending(&self.conn)? {
            return Ok(Some(
                "há itens criados neste computador que ainda não receberam o número da pasta"
                    .into(),
            ));
        }
        // P6: the same rule as the folder card of 0.51 (`folder_health`), for
        // the old name and for its file of format 9.
        for (path, _, _) in entries {
            let found = crate::folder_health::conflict_copy_names(path);
            if !found.is_empty() {
                return Ok(Some(format!(
                    "a pasta tem cópias em conflito da nuvem ({}); junte o que for preciso e apague-as",
                    found.join(", ")
                )));
            }
        }
        Ok(None)
    }

    #[allow(clippy::too_many_arguments)]
    fn reconcile_with_folders(
        &mut self,
        cfg: &IntranetConfig,
        key: &str,
        lineage: &str,
        copies: &[crate::sharedfolder::Copy],
        absent: &[PathBuf],
        foreign: Vec<(crate::sharedfolder::JournalEntry, usize)>,
        outbox: Vec<OutboxEntry>,
        first_write: bool,
        joining: bool,
        pure: bool,
        guard_path: Option<&std::path::Path>,
        preserve: &[PathBuf],
        temp_path: &std::path::Path,
        reporter: &crate::ai::Reporter,
        mut report: FolderSyncReport,
        plan: FolderPlan,
    ) -> Result<FolderSyncReport> {
        use crate::sharedfolder::{self, JournalEntry, Payload, WriteRequest};
        let FolderPlan {
            completing,
            guard_demoted,
            strangers,
            nine: nine_mode,
            donors,
            stub_targets,
            mut promote,
            expected,
        } = plan;
        // Where this device keeps the floor of the folders: read again
        // right before an 8 is written and inside the adoption of an 8.
        let floor_file = self.floor_file();
        let floor_is_nine = || -> Result<bool> {
            Ok(match &floor_file {
                Some(file) => {
                    crate::formatfloor::read(file, lineage)?.format >= sharedfolder::FORMAT_9
                }
                None => false,
            })
        };
        let mut applied: std::collections::BTreeSet<String> = Default::default();
        let mut journal: Vec<JournalEntry> = Vec::new();
        let mut processed_outbox: Vec<(i64, String)> = Vec::new();
        // Recorded only once the exchange succeeds: until then they refer to
        // a copy that may never be written.
        let mut conflicts: Vec<SyncConflict> = Vec::new();
        let mut temp: Option<Store> = None;
        let mut carried_old_fields = false;
        // The changes the copy that carries the projects had applied, when
        // the base is one that cannot.
        let mut donor_applied: std::collections::BTreeSet<String> = Default::default();
        let base_snapshot = copies.first().map(|c| &c.payload.snapshot);
        // What refused changes created, kept in their conflict cards: here
        // (this computer's own changes) and by the copy they came from.
        let mut cards_here = crate::coverage::Removed::default();
        let mut cards_from: BTreeMap<usize, crate::coverage::Removed> = BTreeMap::new();
        // The items a replayed change was carded for in this exchange (by
        // the copy it came from; `None`: this library's queue), and whether
        // that card was unresolved: every later change of the same item
        // from there is carded too, never applied over another version.
        let mut carded_items: BTreeMap<(Option<usize>, String), bool> = BTreeMap::new();
        // What the replays made of this library's items and of each copy's.
        let mut replayed_here = crate::coverage::Replayed::default();
        let mut replayed_from: BTreeMap<usize, crate::coverage::Replayed> = BTreeMap::new();
        // Which copies hold each change of their journals, and what it
        // created there, with that copy's numbers.
        let mut holders_of: BTreeMap<String, Vec<(usize, Vec<crate::idmap::CreatedId>)>> =
            BTreeMap::new();
        for (index, copy) in copies.iter().enumerate() {
            for entry in &copy.payload.journal {
                holders_of
                    .entry(entry.uid.clone())
                    .or_default()
                    .push((index, entry.created.clone()));
            }
        }
        if first_write {
            reporter.step("Preparando a primeira cópia a partir do acervo deste computador…");
            for entry in &outbox {
                applied.insert(entry.uid.clone());
                journal.push(JournalEntry {
                    uid: entry.uid.clone(),
                    created_at: entry.created_at.clone(),
                    actor: entry.actor.clone(),
                    writer: cfg.folder_writer.clone(),
                    label: entry.label.clone(),
                    mutation: entry.mutation.clone(),
                    base: entry.base.clone(),
                    revision: 0,
                    created: entry.created.clone(),
                    idents: entry.idents.clone(),
                    refs: entry.refs.clone(),
                    legacy: entry.refs.is_none(),
                    leaves: entry.leaves,
                });
                processed_outbox.push((entry.id, entry.uid.clone()));
            }
            report.created = true;
        } else {
            let best = &copies[0];
            reporter.step(format!(
                "Carregando a cópia mais recente ({})…",
                sharedfolder::describe(&best.header)
            ));
            let mut store = Store::open(temp_path)
                .context("Não foi possível preparar o acervo temporário da sincronização.")?;
            let mut incoming = best.payload.snapshot.clone();
            // A pure replacement (the first exchange of a restored library)
            // carries nothing of this library into the copy: none of the
            // compatibility steps below, which keep what an older copy cannot
            // hold, applies to it.
            if best.header.schema_version < SCHEDULE_SCHEMA && !pure {
                let watermark: i64 = self.conn.query_row(
                    "SELECT coalesce((SELECT max_id FROM offline_watermark WHERE kind='task'),0)",
                    [],
                    |r| r.get(0),
                )?;
                let pending: std::collections::BTreeSet<i64> = outbox
                    .iter()
                    .flat_map(|entry| entry.created.iter())
                    .filter(|created| created.kind == crate::idmap::IdKind::Task)
                    .map(|created| created.id)
                    .collect();
                let mut statement = self
                    .conn
                    .prepare("SELECT id, payload FROM tasks WHERE id<=?1")?;
                let rows = statement.query_map([watermark], |row| {
                    Ok((row.get::<_, i64>(0)?, row.get::<_, Vec<u8>>(1)?))
                })?;
                let mut old = Vec::new();
                for row in rows {
                    let (id, bytes) = row?;
                    if pending.contains(&id) {
                        continue;
                    }
                    if let Some(mut task) =
                        crate::tasks::decode_task_or_skip_trashed(&self.conn, id, &bytes)?
                    {
                        task.id = id;
                        old.push(task);
                    }
                }
                for task in &mut incoming.tasks {
                    if let Some(local) = old.iter().find(|t| {
                        t.id == task.id
                            && t.document_id == task.document_id
                            && t.title == task.title
                    }) {
                        let before = task.clone();
                        carry_old_task_fields(local, task, best.header.schema_version);
                        carried_old_fields |= *task != before;
                    }
                }
                if best.header.schema_version < CATEGORIES_SCHEMA {
                    incoming.categories = self.export_categories()?;
                }
                if best.header.schema_version < PROPOSALS_SCHEMA {
                    let kept = KeptProposals::read(&self.conn);
                    for row in &mut incoming.analyses {
                        kept.restore_analysis(row.id, &mut row.analysis);
                    }
                    for row in &mut incoming.saiop_attendances {
                        kept.restore_attendance(&mut row.attendance);
                    }
                    for row in &mut incoming.resources.uses {
                        kept.restore_use(&mut row.value);
                    }
                }
            }
            // A copy from a Ponte before the projects says nothing about
            // them: the projects of this library go into the copy being
            // built, and so does the project of each of its tasks (copies
            // before the planning fields were handled with the tasks above).
            // But a copy that does carry them (another folder, or the copy
            // this computer wrote) is the better source: a base that cannot
            // hold projects never means "there are none", and this
            // library's own may be the older or the empty one.
            if best.header.schema_version < PROJECTS_SCHEMA && !pure {
                let donor = copies
                    .iter()
                    .find(|c| c.header.schema_version >= PROJECTS_SCHEMA);
                let mut links: BTreeMap<String, String> = BTreeMap::new();
                let project_versions = if let Some(donor) = donor {
                    let snapshot = &donor.payload.snapshot;
                    incoming.projects = snapshot.projects.clone();
                    let versions = snapshot
                        .item_versions
                        .iter()
                        .filter(|(kind, _, _)| kind == "project")
                        .cloned()
                        .collect();
                    for task in &snapshot.tasks {
                        if !task.uid.is_empty() {
                            links.insert(task.uid.clone(), task.project_uid.clone());
                        }
                    }
                    versions
                } else {
                    incoming.projects = self.export_projects()?;
                    self.project_item_versions()?
                };
                // A project this library deleted after the donor's version of
                // it (a deletion still waiting in the queue included) stays
                // deleted: the donor's older copy of it must not bring it back
                // (the deletion would then expect a version that is gone).
                let mut project_versions: Vec<(String, i64, VersionMeta)> = project_versions;
                let mut gone: std::collections::BTreeSet<String> = Default::default();
                if donor.is_some() && !joining {
                    for project in &incoming.projects {
                        if self.project_exists(&project.uid) {
                            continue;
                        }
                        let key = crate::work_templates::version_key(&project.uid);
                        let mine = self.item_version("project", key)?;
                        let theirs = project_versions
                            .iter()
                            .find(|(_, id, _)| *id == key)
                            .map_or(0, |(_, _, meta)| meta.version);
                        if mine.version > theirs {
                            gone.insert(project.uid.clone());
                            project_versions.retain(|(_, id, _)| *id != key);
                            project_versions.push(("project".to_owned(), key, mine));
                        }
                    }
                    incoming.projects.retain(|p| !gone.contains(&p.uid));
                }
                incoming
                    .item_versions
                    .retain(|(kind, _, _)| kind != "project");
                incoming.item_versions.extend(project_versions);
                carried_old_fields |= !incoming.projects.is_empty() || !gone.is_empty();
                if donor.is_none() && best.header.schema_version >= SCHEDULE_SCHEMA {
                    let mut statement = self.conn.prepare("SELECT id, payload FROM tasks")?;
                    let rows = statement.query_map([], |row| {
                        Ok((row.get::<_, i64>(0)?, row.get::<_, Vec<u8>>(1)?))
                    })?;
                    for row in rows {
                        let (id, bytes) = row?;
                        if let Some(task) =
                            crate::tasks::decode_task_or_skip_trashed(&self.conn, id, &bytes)?
                        {
                            if !task.project_uid.is_empty() && !task.uid.is_empty() {
                                links.insert(task.uid, task.project_uid);
                            }
                        }
                    }
                }
                for task in &mut incoming.tasks {
                    if let Some(project) = links.get(&task.uid) {
                        if task.project_uid != *project {
                            task.project_uid = project.clone();
                            carried_old_fields = true;
                        }
                    }
                    if gone.contains(&task.project_uid) {
                        task.project_uid.clear();
                    }
                }
                // Only what the donor applied SUCCESSFULLY is inside its
                // projects: a change it refused is also in `applied` (so it
                // is not offered again) but not in its journal, and replayed
                // here it either applies or becomes a conflict to decide,
                // never a silent loss. (A change old enough to have left the
                // journal is replayed too: at worst a conflict, never a loss.)
                donor_applied = donor
                    .map(|d| d.payload.journal.iter().map(|e| e.uid.clone()).collect())
                    .unwrap_or_default();
            }
            store.apply_snapshot(
                &incoming,
                |file_id, _| {
                    best.blobs
                        .pdfs
                        .get(&file_id)
                        .cloned()
                        .context("PDF ausente no arquivo de sincronização.")
                },
                |id| {
                    best.blobs
                        .attachments
                        .get(&id)
                        .cloned()
                        .context("Anexo ausente no arquivo de sincronização.")
                },
            )?;
            if best.header.schema_version < CATEGORIES_SCHEMA {
                crate::categories::apply_categories(&store.conn, &incoming.categories)?;
            }
            if best.header.schema_version < PROJECTS_SCHEMA {
                crate::projects::apply_projects(&store.conn, &incoming.projects)?;
            }
            // A copy from a Ponte before the settings says nothing about
            // them: the ones this library has go into the copy being built.
            if best.header.schema_version < SETTINGS_SCHEMA && !pure {
                crate::library_settings::apply_settings(
                    &store.conn,
                    &self.export_library_settings()?,
                )?;
            }
            applied = best.payload.applied.iter().cloned().collect();
            journal = best.payload.journal.clone();
            // The proofs of a change are resolved in the copy being built
            // when it carries identities (a 9): its frame is the base's epoch
            // and, for each change, the revision right before it. A 9 is
            // known by its header and its epoch, never by having triples: an
            // empty one (everything deleted) still resolves every proof
            // (review F3.0a2, finding 1).
            let use_refs = best.header.format >= sharedfolder::FORMAT_9
                && !best.payload.snapshot.ident_epoch.is_empty();
            let epoch = best.payload.snapshot.ident_epoch.clone();
            let framed = |refs: crate::idrefs::Refs, revision: i64| crate::idrefs::Refs {
                frame: crate::idrefs::FrameTag {
                    epoch: epoch.clone(),
                    revision,
                },
                ..refs
            };
            // What each change created, with the numbers of the copy being
            // built (`None` when it was refused here), by change uid.
            let mut resolved: BTreeMap<String, Option<Vec<crate::idmap::CreatedId>>> = journal
                .iter()
                .map(|e| (e.uid.clone(), Some(e.created.clone())))
                .collect();
            if !foreign.is_empty() {
                reporter.step(format!(
                    "Reunindo {} vindas de outras pastas…",
                    plural(foreign.len(), "alteração", "alterações")
                ));
            }
            for (entry, index) in foreign {
                if applied.contains(&entry.uid) {
                    continue;
                }
                // A project change the copy that carries the projects has
                // already applied is inside the projects taken from it:
                // replayed, it would only clash with its own result.
                if is_project_mutation(&entry.mutation) && donor_applied.contains(&entry.uid) {
                    let revision = store.cabinet_revision()?;
                    applied.insert(entry.uid.clone());
                    resolved.insert(entry.uid.clone(), Some(entry.created.clone()));
                    journal.push(JournalEntry { revision, ..entry });
                    continue;
                }
                let source = &copies[index];
                let from = if guard_path == Some(source.path.as_path()) {
                    "deste computador".to_owned()
                } else {
                    format!("da pasta {}", source.path.display())
                };
                // That copy may have numbered new items differently.
                let ids = crate::idmap::IdMap::from_journal(
                    source
                        .payload
                        .journal
                        .iter()
                        .map(|e| (e.uid.as_str(), e.created.as_slice())),
                    &resolved,
                    &applied,
                );
                // What became of the creations of that copy's journal, each by
                // its own entry (the receipt of an edit says nothing of them).
                let creations: BTreeMap<i64, crate::renumber::CreationOutcome> = source
                    .payload
                    .journal
                    .iter()
                    .filter_map(|e| {
                        let doc = crate::renumber::creation_document(&e.mutation, &e.created)?;
                        let known = resolved.get(&e.uid)?;
                        Some((doc, crate::renumber::creation_outcome(known.as_deref())?))
                    })
                    .collect();
                let edit_source = crate::renumber::EditSource {
                    records: &source.payload.snapshot,
                    written: crate::renumber::Written::InCopy,
                    creations: &creations,
                    receipt_doc: crate::renumber::receipt_document(&entry.created),
                };
                let identity = crate::renumber::edit_identity(&entry.mutation, &edit_source);
                let item = mutation_target_key(&entry.mutation).map(|k| (Some(index), k));
                if let Some(unresolved) = item.as_ref().and_then(|i| carded_items.get(i)).copied() {
                    resolved.insert(entry.uid.clone(), None);
                    cards_from
                        .entry(index)
                        .or_default()
                        .kept_in_card(&entry.mutation, &entry.created);
                    let as_entry = OutboxEntry {
                        id: 0,
                        created_at: entry.created_at.clone(),
                        actor: entry.actor.clone(),
                        label: format!("[{}] {}", from, entry.label),
                        mutation: entry.mutation.clone(),
                        base: entry.base.clone(),
                        uid: entry.uid.clone(),
                        created: Vec::new(),
                        attempted: false,
                        idents: Vec::new(),
                        refs: entry.refs.clone(),
                        leaves: None,
                    };
                    let mut conflict = conflict_for(
                        &as_entry,
                        &format!("{AFTER_A_CARD} (alteração vinda de {from})"),
                        base_snapshot,
                        unresolved,
                        Named::InOther(&source.payload.snapshot),
                    );
                    conflict.identity = identity;
                    conflicts.push(conflict);
                    // Not incorporated either (see the refusal below).
                    report.conflicts += 1;
                    continue;
                }
                // Without proofs, only a legacy change takes the translation
                // of numbers (adendo §3 rule 1); one written above the
                // lineage's `refs_since` is damaged. Another copy's `Frame`
                // number never holds here: its frame is not this one.
                let legacy = entry.legacy
                    || !use_refs
                    || source.header.level < sharedfolder::LEVEL
                    || source
                        .payload
                        .refs_since
                        .is_some_and(|since| entry.revision <= since);
                let before = store.cabinet_revision()?;
                let routed = route_change(
                    (&entry.mutation, entry.base.as_ref()),
                    entry.refs.as_ref().filter(|_| use_refs),
                    legacy,
                    Some((&store.conn, false)),
                    Some(epoch.as_str()),
                    (&ids, &source.payload.snapshot, Some(&store)),
                )
                .and_then(|routed| {
                    // That copy's own record of the edit says which
                    // document of its library the edit landed on.
                    crate::renumber::route_manual_edit(
                        routed,
                        &edit_source,
                        &ids,
                        Some(&store),
                        // The epoch of the copy being built (its base),
                        // never the temporary library's, which has none.
                        &epoch,
                    )
                });
                let (base, refs) = match &routed {
                    Ok((_, base, refs)) => (base.clone(), refs.clone()),
                    Err(_) => (None, None),
                };
                let remapped = routed.map(|(mutation, ..)| mutation).and_then(|mutation| {
                    store
                        .keep_unseen_fields(mutation, source.header.schema_version)
                        .map_err(|e| e.to_string())
                });
                // The rows it inserts take the identities it carries (a
                // copy of format 9); a failure of the identities after the
                // change may have been applied stops the whole exchange.
                let mut broken: Option<anyhow::Error> = None;
                // A creation the same creation already made there (see
                // `idents::bind_converged`): what it made is what it found.
                let mut converged = false;
                let outcome = match &remapped {
                    Ok(mutation) => {
                        plain_edit_conflict(mutation, base.as_ref(), &store).and_then(|_| {
                            // Saves merged into it leave the item where
                            // they left it where they were made.
                            match replaying_to(mutation, entry.leaves, || {
                                store.execute_carrying(
                                    &entry.actor,
                                    mutation.clone(),
                                    &entry.idents,
                                    refs.as_ref()
                                        .and_then(crate::idrefs::ManualTarget::of)
                                        .as_ref(),
                                )
                            }) {
                                Ok(crate::idents::Carried::Applied(reply, rekeyed)) => {
                                    converged = rekeyed.bound > 0;
                                    Ok(reply)
                                }
                                // Made there too: it changes nothing.
                                Ok(crate::idents::Carried::Refused(error))
                                    if already_holds(&store, mutation, &error) =>
                                {
                                    Ok(MutationReply::Unit)
                                }
                                Ok(crate::idents::Carried::Refused(error)) => {
                                    Err(error.to_string())
                                }
                                Err(error) => {
                                    broken = Some(error);
                                    Err(String::new())
                                }
                            }
                        })
                    }
                    Err(reason) => Err(reason.clone()),
                };
                if let Some(error) = broken {
                    return Err(error.context(format!(
                        "A sincronização parou antes de gravar qualquer coisa: a alteração «{}» foi reaplicada, mas as identidades dos itens dela não puderam ser registradas. Nada foi enviado nem adotado; tente de novo.",
                        entry.label
                    )));
                }
                match (remapped, outcome) {
                    (Ok(mutation), Ok(reply)) => {
                        let created = crate::idmap::created_ids(&store, &mutation, &reply)?;
                        // An import that landed on a record already there
                        // (another one with the same request) proves nothing,
                        // unless it is the very record replayed (converged).
                        // Every copy that holds this change: what it created
                        // there is what it created here.
                        if converged || !matches!(&reply, MutationReply::Receipt(r) if r.duplicate)
                        {
                            for (holder, there) in holders_of.get(&entry.uid).into_iter().flatten()
                            {
                                replayed_from
                                    .entry(*holder)
                                    .or_default()
                                    .learn(there, &created);
                            }
                        }
                        report.merged_foreign += 1;
                        let revision = store.cabinet_revision()?;
                        applied.insert(entry.uid.clone());
                        resolved.insert(entry.uid.clone(), Some(created.clone()));
                        // Republished in this copy's numbers, with the proofs
                        // rewritten to them (frozen rule 8).
                        journal.push(JournalEntry {
                            revision,
                            mutation,
                            base,
                            created,
                            legacy: refs.is_none(),
                            refs: refs.map(|refs| framed(refs, before)),
                            ..entry
                        });
                    }
                    (remapped, outcome) => {
                        let unresolved = remapped.is_err();
                        if let Some(item) = item {
                            *carded_items.entry(item).or_default() |= unresolved;
                        }
                        let error = outcome.err().unwrap_or_default();
                        resolved.insert(entry.uid.clone(), None);
                        cards_from
                            .entry(index)
                            .or_default()
                            .kept_in_card(&entry.mutation, &entry.created);
                        // The change, its base and its proofs from ONE
                        // frame: as resolved here (the proofs' rows
                        // rewritten to these numbers), or, when it did not
                        // resolve, as the journal holds them.
                        let named = if unresolved {
                            Named::InOther(&source.payload.snapshot)
                        } else {
                            Named::InCopy
                        };
                        let (mutation, base, refs) = match remapped {
                            Ok(mutation) => (mutation, base, refs),
                            Err(_) => (
                                entry.mutation.clone(),
                                entry.base.clone(),
                                entry.refs.clone(),
                            ),
                        };
                        let as_entry = OutboxEntry {
                            id: 0,
                            created_at: entry.created_at.clone(),
                            actor: entry.actor.clone(),
                            label: format!("[{}] {}", from, entry.label),
                            mutation,
                            base,
                            uid: entry.uid.clone(),
                            created: Vec::new(),
                            attempted: false,
                            idents: Vec::new(),
                            refs,
                            leaves: None,
                        };
                        let mut conflict = conflict_for(
                            &as_entry,
                            &format!("{error} (alteração vinda de {from})"),
                            base_snapshot,
                            unresolved,
                            named,
                        );
                        conflict.identity = identity;
                        conflicts.push(conflict);
                        // Refused here: NOT marked as incorporated. The
                        // computer that made the change keeps, in its guard
                        // copy, the copy it last wrote; seeing that the change
                        // is not incorporated, it replays it at its next
                        // exchange, and there the refusal becomes a conflict
                        // card of its own author (once: its guard is then
                        // rewritten without it). Marked as applied, the author
                        // would skip it and never learn it was refused.
                        report.conflicts += 1;
                    }
                }
            }
            // Old copies (format 8) read after the folder moved to format 9
            // (design §3.5): their changes are taken only when every row
            // they name was created by the same copy's earlier changes.
            if !donors.is_empty() {
                let carded = carded_uids(&self.conn)?;
                for donor in &donors {
                    self.take_from_old_copy(
                        &mut store,
                        donor,
                        &mut applied,
                        &mut journal,
                        &carded,
                        &mut conflicts,
                        &mut report,
                    )?;
                }
            }
            if !outbox.is_empty() {
                reporter.step(format!(
                    "Aplicando {} deste computador…",
                    plural(outbox.len(), "alteração", "alterações")
                ));
            }
            // This computer's numbers, translated into the copy's. This
            // library matches the copy it last exchanged with; when the copy
            // being built diverged from that one, the items created there are
            // found through the journal kept from it.
            let mut ids = crate::idmap::load(&self.conn)?;
            let frame = crate::idmap::load_frame_journal(&self.conn)?;
            ids.absorb(crate::idmap::IdMap::from_journal(
                frame
                    .iter()
                    .map(|(uid, created)| (uid.as_str(), created.as_slice())),
                &resolved,
                &applied,
            ));
            let mut creation_results: BTreeMap<i64, crate::renumber::CreationOutcome> =
                BTreeMap::new();
            // This library's own queue keeps its `Frame` numbers only on the
            // very copy it last matched, with nothing else replayed on it
            // yet (frozen rule 6: its own queue in its own frame).
            let own_tag = crate::idrefs::FrameTag {
                epoch: epoch.clone(),
                revision: best.payload.snapshot.revision,
            };
            let own_frame = store.cabinet_revision()? == own_tag.revision
                && best.content_identity() == cfg.folder_identity;
            for entry in &outbox {
                processed_outbox.push((entry.id, entry.uid.clone()));
                if applied.contains(&entry.uid) {
                    // Already in the copy (an exchange that could not finish
                    // here): what it created there is in the journal.
                    // Without it in the journal (compacted), it is shared
                    // history: same numbers.
                    if let Some(Some(there)) = resolved.get(&entry.uid) {
                        ids.learn(&entry.created, Some(there));
                        // A creation joined to the very record the same
                        // creation made there: what it found is what it
                        // made, as when it was replayed (review of
                        // `723fcc6`, finding 3).
                        if crate::idents::same_creation_here(&store.conn, &entry.mutation) {
                            replayed_here.learn(&entry.created, there);
                        }
                    }
                    if let (Some(doc), Some(known)) = (
                        crate::renumber::creation_document(&entry.mutation, &entry.created),
                        resolved.get(&entry.uid),
                    ) {
                        if let Some(outcome) = crate::renumber::creation_outcome(known.as_deref()) {
                            creation_results.insert(doc, outcome);
                        }
                    }
                    continue;
                }
                if joining {
                    // Made on a library that the folder's one has replaced:
                    // its numbers mean nothing there.
                    ids.learn(&entry.created, None);
                    if let IntranetMutation::SaveSetting { key, seed, .. } = &entry.mutation {
                        // A setting has no numbers and is never a conflict: the
                        // folder's own value wins, and this computer's file
                        // is only a cache of it. Except a seed (what this
                        // computer kept before the setting lived in the
                        // library) for a key the folder has no value for:
                        // it is kept and goes to the folder from here.
                        if *seed && !pure && store.library_setting(key)?.is_none() {
                            store.execute_mutation(&entry.actor, entry.mutation.clone())?;
                            report.pushed += 1;
                            let revision = store.cabinet_revision()?;
                            journal.push(JournalEntry {
                                uid: entry.uid.clone(),
                                created_at: entry.created_at.clone(),
                                actor: entry.actor.clone(),
                                writer: cfg.folder_writer.clone(),
                                label: entry.label.clone(),
                                mutation: entry.mutation.clone(),
                                base: None,
                                revision,
                                created: Vec::new(),
                                idents: Vec::new(),
                                refs: entry.refs.clone().map(crate::idrefs::Refs::without_base),
                                legacy: entry.refs.is_none(),
                                leaves: None,
                            });
                        }
                        applied.insert(entry.uid.clone());
                        continue;
                    }
                    conflicts.push(conflict_for(
                        entry,
                        "Alteração feita antes de este computador entrar na pasta; o acervo daqui foi substituído pelo da pasta.",
                        base_snapshot,
                        true,
                        Named::Gone,
                    ));
                    applied.insert(entry.uid.clone());
                    report.conflicts += 1;
                    continue;
                }
                // A change queued before the upgrade (or from a copy that
                // never saw the projects) does not clear the link it did not
                // touch.
                let edit_source = crate::renumber::EditSource {
                    records: &*self,
                    written: crate::renumber::Written::Here,
                    creations: &creation_results,
                    receipt_doc: crate::renumber::receipt_document(&entry.created),
                };
                let identity = crate::renumber::edit_identity(&entry.mutation, &edit_source);
                let item = mutation_target_key(&entry.mutation).map(|k| (None, k));
                if let Some(unresolved) = item.as_ref().and_then(|i| carded_items.get(i)).copied() {
                    ids.learn(&entry.created, None);
                    cards_here.kept_in_card(&entry.mutation, &entry.created);
                    let mut conflict = conflict_for(
                        entry,
                        AFTER_A_CARD,
                        base_snapshot,
                        unresolved,
                        Named::Here(&self.conn),
                    );
                    conflict.identity = identity;
                    conflicts.push(conflict);
                    applied.insert(entry.uid.clone());
                    report.conflicts += 1;
                    continue;
                }
                // Level 2: each site by its proof; a `Frame` number holds
                // only in the frame it was captured in. An older Ponte's
                // entry through the translation of numbers, as before.
                let before = store.cabinet_revision()?;
                let holds = own_frame && entry.refs.as_ref().is_some_and(|r| r.frame == own_tag);
                let routed = route_change(
                    (&entry.mutation, entry.base.as_ref()),
                    entry.refs.as_ref().filter(|_| use_refs),
                    !use_refs || !crate::idents::is_mapped(&self.conn)?,
                    Some((&store.conn, holds)),
                    Some(epoch.as_str()),
                    (&ids, &*self, Some(&store)),
                )
                .and_then(|routed| {
                    // The edit was written here, against a record of this
                    // library.
                    crate::renumber::route_manual_edit(
                        routed,
                        &edit_source,
                        &ids,
                        Some(&store),
                        // The epoch of the copy being built (its base),
                        // never the temporary library's, which has none.
                        &epoch,
                    )
                });
                let (base, refs) = match &routed {
                    Ok((_, base, refs)) => (base.clone(), refs.clone()),
                    Err(_) => (None, None),
                };
                let remapped = routed.map(|(mutation, ..)| mutation).and_then(|mutation| {
                    store
                        .keep_unseen_fields(mutation, crate::storage::FOLDER_CONTENT_SCHEMA)
                        .map_err(|e| e.to_string())
                });
                // A failure of the identities after the change may have been
                // applied in the temporary library is not a refusal of the
                // change: the whole exchange stops here, before anything is
                // written or adopted, and the queue stays as it is.
                let mut broken: Option<anyhow::Error> = None;
                // A creation the same creation already made there (see
                // `idents::bind_converged`): what it made is what it found.
                let mut converged = false;
                let outcome = match &remapped {
                    Ok(mutation) => {
                        plain_edit_conflict(mutation, base.as_ref(), &store).and_then(|_| {
                            // The rows it inserts there take the identities
                            // it gave its rows here.
                            // Saves merged into it leave the item where
                            // they left it where they were made.
                            match replaying_to(mutation, entry.leaves, || {
                                store.execute_carrying(
                                    &entry.actor,
                                    mutation.clone(),
                                    &entry.idents,
                                    refs.as_ref()
                                        .and_then(crate::idrefs::ManualTarget::of)
                                        .as_ref(),
                                )
                            }) {
                                Ok(crate::idents::Carried::Applied(reply, rekeyed)) => {
                                    converged = rekeyed.bound > 0;
                                    Ok(reply)
                                }
                                // Made there too: it changes nothing.
                                Ok(crate::idents::Carried::Refused(error))
                                    if already_holds(&store, mutation, &error) =>
                                {
                                    Ok(MutationReply::Unit)
                                }
                                Ok(crate::idents::Carried::Refused(error)) => {
                                    Err(error.to_string())
                                }
                                Err(error) => {
                                    broken = Some(error);
                                    Err(String::new())
                                }
                            }
                        })
                    }
                    Err(reason) => Err(reason.clone()),
                };
                if let Some(error) = broken {
                    return Err(error.context(format!(
                        "A sincronização parou antes de gravar qualquer coisa: a alteração «{}» foi reaplicada, mas as identidades dos itens dela não puderam ser registradas. Nada foi enviado nem adotado; tente de novo.",
                        entry.label
                    )));
                }
                match (remapped, outcome) {
                    (Ok(mutation), Ok(reply)) => {
                        let created = crate::idmap::created_ids(&store, &mutation, &reply)?;
                        if converged || !matches!(&reply, MutationReply::Receipt(r) if r.duplicate)
                        {
                            replayed_here.learn(&entry.created, &created);
                        }
                        ids.learn(&entry.created, Some(&created));
                        if let (Some(doc), Some(outcome)) = (
                            crate::renumber::creation_document(&entry.mutation, &entry.created),
                            crate::renumber::creation_outcome(Some(&created)),
                        ) {
                            creation_results.insert(doc, outcome);
                        }
                        report.pushed += 1;
                        let revision = store.cabinet_revision()?;
                        applied.insert(entry.uid.clone());
                        // What another copy says is republished only when sound.
                        let leaves = sound_leaves(&mutation, entry.leaves);
                        journal.push(JournalEntry {
                            uid: entry.uid.clone(),
                            created_at: entry.created_at.clone(),
                            actor: entry.actor.clone(),
                            writer: cfg.folder_writer.clone(),
                            label: entry.label.clone(),
                            mutation,
                            base,
                            revision,
                            created,
                            idents: entry.idents.clone(),
                            // Republished in this copy's numbers (rule 8); a
                            // legacy entry stays legacy above `refs_since`.
                            legacy: refs.is_none(),
                            refs: refs.map(|refs| framed(refs, before)),
                            leaves,
                        });
                    }
                    (remapped, outcome) => {
                        ids.learn(&entry.created, None);
                        cards_here.kept_in_card(&entry.mutation, &entry.created);
                        if let Some(doc) =
                            crate::renumber::creation_document(&entry.mutation, &entry.created)
                        {
                            creation_results.insert(doc, crate::renumber::CreationOutcome::Refused);
                        }
                        let unresolved = remapped.is_err();
                        if let Some(item) = item {
                            *carded_items.entry(item).or_default() |= unresolved;
                        }
                        let error = outcome.err().unwrap_or_default();
                        let sent = OutboxEntry {
                            mutation: remapped.unwrap_or_else(|_| entry.mutation.clone()),
                            base: entry.base.as_ref().map(|base| {
                                ids.remap(base, &*self, None)
                                    .unwrap_or_else(|_| base.clone())
                            }),
                            ..entry.clone()
                        };
                        // `sent` is in the copy's numbers when it resolved.
                        let named = if unresolved {
                            Named::Here(&self.conn)
                        } else {
                            Named::InCopy
                        };
                        let mut conflict = card_of(entry, &sent, &error, base_snapshot, named);
                        conflict.unresolved = unresolved;
                        conflict.identity = identity;
                        conflicts.push(conflict);
                        applied.insert(entry.uid.clone());
                        report.conflicts += 1;
                    }
                }
            }
            temp = Some(store);
        }
        // P5: every change of the queue replayed without a refusal.
        if promote.is_some() && report.conflicts > 0 {
            promote = None;
            report.promotion_wait = Some(promotion_wait_line(
                "uma alteração deste computador não pôde ser aplicada; resolva o aviso dela",
            ));
        }
        let mut nine_out = nine_mode || promote.is_some();

        reporter.step("Reunindo PDFs e anexos…");
        let (mut final_snapshot, source): (_, &Store) = match &temp {
            Some(store) => {
                #[cfg(any(test, feature = "test-support"))]
                crate::idents::hooks::PEEK_TEMP.with(|h| {
                    if let Some(peek) = h.borrow_mut().as_mut() {
                        peek(store);
                    }
                });
                let mut snapshot = store.export_snapshot()?;
                if nine_out {
                    // The cut (design §3.4): the epoch is what the result
                    // holds, and every row of it gets the identity derived
                    // from it, in the temporary library alone. Otherwise the
                    // epoch of the file of format 9 the result was built on.
                    let epoch = if promote.is_some() {
                        let epoch = sharedfolder::snapshot_identity(&snapshot);
                        crate::idents::stamp(&store.conn, lineage, &epoch)?;
                        epoch
                    } else {
                        copies
                            .first()
                            .map(|c| c.payload.snapshot.ident_epoch.clone())
                            .unwrap_or_default()
                    };
                    crate::idents::attach(&store.conn, &mut snapshot, &epoch)?;
                    // The highest number each table of the copy ever gave,
                    // the replay included (adendo §4 rule 2).
                    snapshot.id_high = crate::idents::id_floor(&store.conn)?;
                }
                (snapshot, store)
            }
            None => {
                let mut snapshot = self.export_snapshot()?;
                if nine_out {
                    snapshot.id_high = crate::idents::id_floor(&self.conn)?;
                }
                (snapshot, &*self)
            }
        };
        // What the PDFs and attachments alone take is known from the
        // snapshot: a library already over the limit is refused here, without
        // reading them, and nothing is built or written (see below).
        let bound = crate::folder_health::blob_bound(&final_snapshot);
        let mut too_big_early = (bound > sharedfolder::write_limit())
            .then(|| crate::folder_health::too_big_message(Some(bound)));
        let blobs = if too_big_early.is_some() {
            sharedfolder::Blobs::default()
        } else {
            collect_blobs(source, &final_snapshot)?
        };
        let revision = final_snapshot.revision;
        // The removals the result records, read before its journal is
        // summarized (what is summarized away no longer explains anything).
        let mut removed = crate::coverage::Removed::default();
        for entry in &journal {
            removed.note(&entry.mutation, entry.refs.as_ref());
        }
        let mut result_index = crate::coverage::ResultIndex::of(&final_snapshot);
        let mut final_identity = sharedfolder::snapshot_identity(&final_snapshot);
        // The identity of each copy's content, computed once.
        let identities: BTreeMap<PathBuf, String> = copies
            .iter()
            .map(|c| (c.path.clone(), c.content_identity()))
            .collect();
        sharedfolder::trim_journal(&mut journal);
        if !nine_out {
            // A file of format 8 carries no identity, nor the proofs.
            for entry in journal.iter_mut() {
                entry.idents.clear();
                entry.refs = None;
                entry.legacy = false;
            }
        }
        // From which revision this lineage carries the proofs: kept from the
        // copies read, else set by this first write of level 2 (adendo §3).
        let refs_since = nine_out.then(|| {
            copies
                .iter()
                .filter_map(|c| c.payload.refs_since)
                .min()
                .unwrap_or(revision)
        });
        let mut payload = Payload {
            snapshot: final_snapshot.clone(),
            applied: applied.into_iter().collect(),
            journal,
            refs_since,
        };
        // One moment for every file this exchange writes: copies written
        // together say so (the same revision, writer and moment).
        let written_at = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let mut format = if nine_out {
            sharedfolder::FORMAT_9
        } else {
            sharedfolder::FORMAT
        };
        let mut request = WriteRequest {
            lineage,
            revision,
            writer: &cfg.folder_writer,
            writer_name: cfg.member_name.trim(),
            schema_version: if nine_out {
                crate::storage::FOLDER_HEADER_SCHEMA
            } else {
                crate::storage::FOLDER_CONTENT_SCHEMA
            },
        };
        // The very object about to be published is checked before any
        // destination is touched.
        if nine_out {
            let shape = sharedfolder::Header {
                format,
                schema_version: request.schema_version,
                lineage: lineage.to_owned(),
                revision,
                writer: String::new(),
                writer_name: String::new(),
                written_at: String::new(),
                salt: String::new(),
                nonce: String::new(),
                level: sharedfolder::LEVEL,
                points_to: String::new(),
            };
            crate::idents::check(&payload.snapshot, Some(&shape))?;
        }
        // The exact size is known too, before any folder is touched: what
        // the blobs alone left standing (the library's own data, the framing
        // and the seal can still push it over) is refused here, so that no
        // copy is kept aside for a rewrite that is not going to happen.
        if too_big_early.is_none() {
            let mut exact = sharedfolder::exact_len(&request, format, &payload, &blobs)?;
            if exact > sharedfolder::write_limit() && promote.is_some() {
                // The promotion would write a file that does not fit (the
                // file of format 9 carries the identities and the level): it
                // waits, like any other unmet condition, and this exchange
                // goes on in format 8, which may still fit. Nothing of the
                // cut leaves the temporary library: the result of format 8
                // carries no identity, epoch or highest numbers, its journal
                // no proof, and its index and identity are taken again.
                promote = None;
                nine_out = false;
                report.promotion_wait = Some(promotion_wait_line(&format!(
                    "o acervo não cabe no arquivo novo da pasta (daria {}; o limite é {}). {}",
                    crate::folder_health::format_size(exact),
                    crate::folder_health::format_size(sharedfolder::MAX_FILE_BYTES),
                    crate::folder_health::ADVICE.trim_end_matches('.')
                )));
                final_snapshot.idents.clear();
                final_snapshot.ident_epoch.clear();
                final_snapshot.id_high.clear();
                for entry in payload.journal.iter_mut() {
                    entry.idents.clear();
                    entry.refs = None;
                    entry.legacy = false;
                }
                payload.snapshot = final_snapshot.clone();
                payload.refs_since = None;
                result_index = crate::coverage::ResultIndex::of(&final_snapshot);
                final_identity = sharedfolder::snapshot_identity(&final_snapshot);
                format = sharedfolder::FORMAT;
                request.schema_version = crate::storage::FOLDER_CONTENT_SCHEMA;
                exact = sharedfolder::exact_len(&request, format, &payload, &blobs)?;
            }
            if exact > sharedfolder::write_limit() {
                too_big_early = Some(crate::folder_health::too_big_message(Some(exact)));
            }
        }
        let changed_content = first_write
            || carried_old_fields
            || report.pushed > 0
            || report.merged_foreign > 0
            || report.conflicts > 0;
        let mut targets: Vec<PathBuf> = absent.to_vec();
        for copy in copies {
            if guard_path == Some(copy.path.as_path()) || promote.is_some() {
                // A promotion leaves the copies of format 8 where they are
                // (each is kept aside before its stub replaces it).
                continue;
            }
            // A copy already at this exact state is left alone; one at the
            // same revision with other content is rewritten (after the
            // check below keeps aside what it alone holds).
            if changed_content
                || copy.header.revision < revision
                || preserve.contains(&copy.path)
                || identities.get(&copy.path) != Some(&final_identity)
                // A 9 below the level of this build, even with the very
                // same content: it counts as updated only once read back.
                || (nine_out && copy.header.level < sharedfolder::LEVEL)
            {
                targets.push(copy.path.clone());
            }
        }
        if let Some(entries) = &promote {
            targets = entries.iter().map(|(_, nine)| nine.clone()).collect();
        }
        if !targets.is_empty() {
            reporter.step(format!(
                "Gravando em {}…",
                plural(targets.len(), "pasta", "pastas")
            ));
        }
        // Nothing that a copy about to be rewritten, the guard copy or this
        // library holds goes without a copy kept aside first, unless the
        // result has it (see `coverage` for what proves that) or a removal
        // the result records explains its absence. Numbers count only for a
        // copy proved to use the result's numbering: it took changes, all of
        // which the result has (a copy that took none, like the first
        // publication of a forked library, proves nothing).
        let result_applied: std::collections::BTreeSet<&String> = payload.applied.iter().collect();
        let mut preserve = preserve.to_vec();
        let mut uncovered: BTreeMap<PathBuf, Vec<String>> = BTreeMap::new();
        let removed_by_uid = removed.by_uid_only();
        let no_cards = crate::coverage::Removed::default();
        for (index, copy) in copies.iter().enumerate() {
            let is_guard = guard_path == Some(copy.path.as_path());
            if !is_guard && !targets.contains(&copy.path) {
                continue;
            }
            let same_numbering = !copy.payload.applied.is_empty()
                && copy
                    .payload
                    .applied
                    .iter()
                    .all(|uid| result_applied.contains(uid));
            let by_journal = if same_numbering {
                &removed
            } else {
                &removed_by_uid
            };
            let cards = cards_from.get(&index).unwrap_or(&no_cards);
            let lost = crate::coverage::dropped(
                &crate::coverage::SnapshotHolder(&copy.payload.snapshot),
                &crate::coverage::Check {
                    result: &result_index,
                    explained: &[by_journal, cards],
                    same_numbering,
                    replayed: replayed_from.get(&index),
                },
            )?;
            if !lost.is_empty() {
                if !is_guard && !preserve.contains(&copy.path) {
                    preserve.push(copy.path.clone());
                }
                uncovered.insert(copy.path.clone(), lost);
            }
        }
        // The guard copy holds what only it may have: it is kept aside,
        // verified, BEFORE anything is written or adopted. If that cannot be
        // done the exchange stops here, so the guard stays as it is, still
        // trusted (the recorded revision does not move), for the next one.
        if let Some((path, lost)) = guard_path.and_then(|p| uncovered.get(p).map(|l| (p, l))) {
            match sharedfolder::keep_aside(path) {
                Ok(aside) => report.notes.push(format!(
                    "A cópia de segurança deste computador tinha {} que não {} no resultado desta sincronização: {}. Ela foi guardada em {}; nada foi reinserido no acervo.",
                    plural(lost.len(), "item", "itens"),
                    if lost.len() == 1 { "está" } else { "estão" },
                    crate::coverage::describe(lost),
                    aside.display()
                )),
                Err(error) => bail!(
                    "A cópia de segurança deste computador tem {} que não {} no resultado desta sincronização ({}), e não foi possível guardá-la à parte ({error:#}). {} Nada foi gravado nem substituído; a próxima sincronização tenta de novo.",
                    plural(lost.len(), "item", "itens"),
                    if lost.len() == 1 { "está" } else { "estão" },
                    crate::coverage::describe(lost),
                    archive_advice(&error, path)
                ),
            }
        }
        if temp.is_some() && !joining && !pure {
            // This library numbers like the copy it adopted last (the one
            // whose content it recorded, or the guard it wrote): what the
            // replays of that copy's changes made of them counts here too.
            for (index, copy) in copies.iter().enumerate() {
                let adopted = guard_path == Some(copy.path.as_path())
                    || (!cfg.folder_identity.is_empty()
                        && identities.get(&copy.path) == Some(&cfg.folder_identity));
                if let (true, Some(made)) = (adopted, replayed_from.get(&index)) {
                    replayed_here.absorb(made, &self.conn)?;
                }
            }
            // Read with narrow queries, not a whole export of the library.
            let lost = crate::coverage::dropped(
                &crate::coverage::LibraryHolder::new(&self.conn)?,
                &crate::coverage::Check {
                    result: &result_index,
                    explained: &[&removed, &cards_here],
                    same_numbering: true,
                    replayed: Some(&replayed_here),
                },
            )?;
            if !lost.is_empty() {
                let kept = self.backup_before_replacement()?.context(
                    "Este computador tem itens que não estão no resultado da sincronização, e não há onde guardar uma cópia do acervo antes de substituí-lo. Nada foi gravado nem substituído.",
                )?;
                report.notes.push(format!(
                    "{} deste computador não {} no resultado desta sincronização e nenhuma alteração registrada explica a falta: {}. Uma cópia do acervo daqui, de antes da sincronização, foi guardada em {}; nada foi reinserido.",
                    plural(lost.len(), "item", "itens"),
                    if lost.len() == 1 { "está" } else { "estão" },
                    crate::coverage::describe(&lost),
                    kept.display()
                ));
            }
        }
        let mut failures = Vec::new();
        let mut archived: Vec<PathBuf> = Vec::new();
        #[cfg(any(test, feature = "test-support"))]
        if let Some(hook) =
            crate::idents::hooks::BEFORE_FOLDER_WRITE.with(|h| h.borrow_mut().take())
        {
            hook();
        }
        // 1. The copies. A file of format 9 at a new name is published
        //    without replacing anything (another promoter's 9 is never
        //    overwritten) and read back; an 8 is written only under the
        //    floor's lock, the floor read again right before it.
        let mut published_nine = false;
        for path in &targets {
            // Does not fit: no folder is rewritten (nor its copy kept aside),
            // each stays as it was and the exchange says why.
            if let Some(message) = &too_big_early {
                report.unwritten.push(path.display().to_string());
                if !failures.contains(message) {
                    failures.push(message.clone());
                }
                continue;
            }
            // What the rewrite would drop is kept first, beside it; if that
            // cannot be done, the copy is left as it is.
            if preserve.contains(path) {
                archived.push(path.clone());
                match sharedfolder::keep_aside(path) {
                    Ok(aside) => report.notes.push(match uncovered.get(path) {
                        Some(lost) => format!(
                            "A cópia de {} tinha {} que não {} no resultado desta sincronização: {}. Ela foi guardada em {} antes de ser regravada; nada foi reinserido no acervo.",
                            path.display(),
                            plural(lost.len(), "item", "itens"),
                            if lost.len() == 1 { "está" } else { "estão" },
                            crate::coverage::describe(lost),
                            aside.display()
                        ),
                        None => format!(
                            "A cópia de {} tinha alterações que não puderam ser reaplicadas; ela foi guardada em {}.",
                            path.display(),
                            aside.display()
                        ),
                    }),
                    Err(error) => {
                        archived.retain(|p| p != path);
                        failures.push(format!(
                            "{} não foi regravada, para não perder o que só ela tem: {error}",
                            path.display()
                        ));
                        report.preserve_failed.push(path.display().to_string());
                        report.unwritten.push(path.display().to_string());
                        continue;
                    }
                }
            }
            let write = || {
                sharedfolder::write_checked(
                    path,
                    key,
                    &request,
                    &payload,
                    &blobs,
                    format,
                    expected.get(path),
                    Some(&written_at),
                )
            };
            let written = if nine_out {
                write().and_then(|_| {
                    // Read back, authenticated: the very result is there,
                    // at the level of this build.
                    match sharedfolder::read_any(path, key)? {
                        Some(sharedfolder::Found::Copy(copy))
                            if copy.header.revision == revision
                                && copy.content_identity() == final_identity
                                && copy.header.level == sharedfolder::LEVEL =>
                        {
                            Ok(Some(copy.header.level))
                        }
                        _ => bail!("{} não confere depois de gravado.", path.display()),
                    }
                })
            } else {
                self.under_floor_lock(lineage, write).map(|_| None)
            };
            match written {
                Ok(read_back) => {
                    report.written_to.push(path.display().to_string());
                    if let (Some(level), false) = (read_back, published_nine) {
                        // A 9 of this folder is out, at the level read back:
                        // this device never writes an 8 of it again, nor
                        // takes a 9 below that level as a base, whatever
                        // happens next.
                        published_nine = true;
                        self.raise_floor(lineage, nine_floor(level))?;
                    }
                }
                Err(error) if error.is::<sharedfolder::ChangedMeanwhile>() => {
                    // Another writer in between: stop here, adopt nothing.
                    self.keep_conflicts(&conflicts)?;
                    return Err(error);
                }
                Err(error) => {
                    if preserve.contains(path) {
                        report.preserve_failed.push(path.display().to_string());
                    }
                    report.unwritten.push(path.display().to_string());
                    failures.push(error.to_string());
                }
            }
        }
        if (promote.is_some() || completing) && !report.unwritten.is_empty() {
            // A promotion is all its files of format 9 or nothing more: it
            // stops here (the old names stay as they are, nothing is
            // adopted) and the next exchange goes on from what is there.
            self.keep_conflicts(&conflicts)?;
            bail!(
                "A atualização do arquivo da pasta parou: {}. Os arquivos antigos ficaram como estavam e as alterações continuam guardadas neste computador; a próxima sincronização continua de onde parou.",
                failures.join("; ").trim_end_matches('.')
            );
        }
        if changed_content {
            ensure!(
                !report.written_to.is_empty(),
                "Nenhuma pasta pôde ser gravada: {}. As alterações continuam guardadas neste computador.",
                failures.join("; ").trim_end_matches('.')
            );
        }
        report.notes.extend(failures);
        if promote.is_some() {
            #[cfg(any(test, feature = "test-support"))]
            {
                if let Some(hook) =
                    crate::idents::hooks::AFTER_NINE_WRITTEN.with(|h| h.borrow_mut().take())
                {
                    hook();
                }
                if crate::idents::hooks::CRASH_AFTER_NINE.with(|c| c.replace(false)) {
                    bail!("Sincronização interrompida depois de gravar o arquivo novo (teste).");
                }
            }
        }
        // 2. The cards of this exchange are recorded now, with the copies
        //    that refused them written, and before any old copy they came
        //    from is replaced. A change already carded here (waiting or
        //    resolved) is not carded or counted again.
        let carded = carded_uids(&self.conn)?;
        let before = conflicts.len();
        conflicts.retain(|c| c.mutation_uid.is_empty() || !carded.contains(&c.mutation_uid));
        report.conflicts -= before - conflicts.len();
        self.keep_conflicts(&conflicts)?;
        // 3. The old copies (format 8) this exchange took changes from: each
        //    is kept aside, verified, and then its path gets the stub (a
        //    folder), it is rewritten (the guard, below), or it is let go (a
        //    pending copy of the phone, now settled).
        let mut stub_plan: Vec<(PathBuf, String)> = stub_targets.clone();
        if let Some(entries) = &promote {
            stub_plan = entries
                .iter()
                .map(|(path, nine)| {
                    (
                        path.clone(),
                        nine.file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_default(),
                    )
                })
                .collect();
        }
        for donor in &donors {
            let at_folder = stub_plan.iter().any(|(p, _)| *p == donor.path);
            // A 9 below the floor's level was a target: kept aside (and
            // rewritten) by the step above, before it was replaced.
            let rewritten = targets.contains(&donor.path);
            if at_folder || rewritten || guard_path == Some(donor.path.as_path()) {
                continue;
            }
            let aside = sharedfolder::keep_aside(&donor.path).with_context(|| {
                format!(
                    "A cópia antiga em {} não pôde ser guardada à parte; nada foi substituído.",
                    donor.path.display()
                )
            })?;
            archived.push(donor.path.clone());
            report.notes.push(format!(
                "A cópia pendente {} era do formato anterior do Ponte. Ela foi guardada em {}; o que dela pôde ser reaplicado está no acervo, e o resto ficou em avisos.",
                donor.path.display(),
                aside.display()
            ));
        }
        // 4. The old names: each gets the stub that points to its file of
        //    format 9 (when that one is there), the file it holds moved
        //    aside first and kept; a file another writer put there meanwhile
        //    is put back (or kept aside) and taken in next time.
        let mut stubbed_all = true;
        for (path, name) in &stub_plan {
            let nine = path.with_file_name(name);
            let nine_there = sharedfolder::read_header(&nine)
                .ok()
                .flatten()
                .is_some_and(|h| h.format >= sharedfolder::FORMAT_9 && h.lineage == lineage);
            if !nine_there {
                stubbed_all = false;
                continue;
            }
            let start = expected.get(path).cloned().unwrap_or(None);
            match sharedfolder::install_stub(path, key, &request, name, &start) {
                Ok(sharedfolder::Stubbed::Installed(aside)) => {
                    archived.push(path.clone());
                    if !report.written_to.contains(&path.display().to_string()) {
                        report.written_to.push(path.display().to_string());
                    }
                    if let Some(aside) = aside {
                        report.notes.push(if strangers.contains(path) {
                            format!(
                                "{} tinha um arquivo de OUTRO acervo, gravado por uma versão anterior do Ponte (ela começa um acervo novo quando não encontra o arquivo). Ele foi guardado em {} e o aviso do formato novo voltou ao lugar; atualize o Ponte nesse aparelho.",
                                path.display(),
                                aside.display()
                            )
                        } else {
                            format!(
                                "{} agora só avisa as versões anteriores de que é preciso atualizar o Ponte (o arquivo da pasta passou para {name}). O que havia nele foi guardado em {}.",
                                path.display(),
                                aside.display()
                            )
                        });
                    }
                }
                Ok(sharedfolder::Stubbed::Changed) => {
                    stubbed_all = false;
                    report.notes.push(format!(
                        "{} mudou durante a sincronização e ficou como está; a próxima sincronização o recebe e põe de volta o aviso do formato novo.",
                        path.display()
                    ));
                }
                Err(error) => {
                    stubbed_all = false;
                    report.notes.push(format!(
                        "{} não recebeu o aviso do formato novo: {error}",
                        path.display()
                    ));
                }
            }
        }
        // What each copy read is proved to be in the result: rewritten with
        // it, equal to it, or kept aside (for the phone: only such a pending
        // copy may be deleted).
        for copy in copies {
            if guard_path == Some(copy.path.as_path()) {
                continue;
            }
            let shown = copy.path.display().to_string();
            let settled = report.written_to.contains(&shown)
                || archived.contains(&copy.path)
                || (!report.unwritten.contains(&shown)
                    && identities.get(&copy.path) == Some(&final_identity));
            if !settled {
                report.unsettled.push(shown);
            }
        }
        // 5. Only now, with the folders written, does this become this
        //    computer's last write. An old one (format 8, or a 9 demoted to
        //    a donor), readable or not, is kept aside first.
        // No 9 of this build's level confirmed in any folder (every rewrite
        // failed, with nothing new): the guard stays as it is, never above
        // what the folders hold (it would raise the floor alone).
        // (A library that does not fit has no guard copy either.)
        let unconfirmed = nine_out && self.floor(lineage)?.level < sharedfolder::LEVEL;
        if let Some(path) = guard_path.filter(|_| !unconfirmed && too_big_early.is_none()) {
            let old = guard_demoted
                || sharedfolder::read_header(path)
                    .ok()
                    .flatten()
                    .is_some_and(|h| h.format < sharedfolder::FORMAT_9);
            if nine_out && old && path.exists() {
                let aside = sharedfolder::keep_aside(path).with_context(|| {
                    "A cópia de segurança antiga deste computador não pôde ser guardada à parte; ela não foi substituída.".to_owned()
                })?;
                report.notes.push(format!(
                    "A cópia de segurança deste computador ainda era do formato anterior do Ponte; ela foi guardada em {} e agora é gravada no formato novo.",
                    aside.display()
                ));
            }
            let write = || {
                sharedfolder::write_checked(
                    path,
                    key,
                    &request,
                    &payload,
                    &blobs,
                    format,
                    None,
                    Some(&written_at),
                )
            };
            let written = if nine_out {
                write()
            } else {
                self.under_floor_lock(lineage, write)
            };
            if let Err(error) = written {
                report.notes.push(format!(
                    "A cópia de segurança deste computador não foi gravada: {error}"
                ));
            }
        }
        // Recorded above: not again with the adoption.
        let conflicts: Vec<SyncConflict> = Vec::new();

        // The library, the queue that was sent, its conflicts, the settings
        // and the journal of the copy now matched change together: an
        // interruption leaves either the old state (and the next exchange
        // finds its changes already in the copy) or the new one.
        let mut updated = cfg.clone();
        updated.synced_revision = revision;
        updated.last_sync_at = now_iso();
        updated.folder_lineage = lineage.to_owned();
        updated.folder_identity = sharedfolder::snapshot_identity(&final_snapshot);
        // The level of what the folders hold now: this build's, once a 9 of
        // it was read back; otherwise (every rewrite failed, nothing new)
        // the one of the base still there.
        updated.synced_level = match (nine_out, published_nine) {
            (false, _) => 0,
            (true, true) => sharedfolder::LEVEL,
            (true, false) => copies
                .iter()
                .find(|c| guard_path != Some(c.path.as_path()))
                .map_or(sharedfolder::LEVEL, |c| c.header.level),
        };
        let replaced = temp.is_some();
        let promoted = promote.is_some();
        let epoch = final_snapshot.ident_epoch.clone();
        let finish = |tx: &rusqlite::Transaction| -> Result<()> {
            // An 8 result is never adopted once the floor is 9.
            ensure!(
                nine_out || !floor_is_nine()?,
                "Esta pasta já foi atualizada para o formato novo do Ponte; o resultado no formato anterior não foi adotado. Sincronize de novo."
            );
            // Nor a result written below the level of the floor, read again
            // under its lock (a newer Ponte may have raised it meanwhile).
            if let (true, Some(file)) = (nine_out, &floor_file) {
                let floor = crate::formatfloor::with_lock(file, || {
                    crate::formatfloor::read(file, lineage)
                })?;
                ensure!(
                    sharedfolder::LEVEL >= floor.level,
                    "Esta pasta já foi atualizada por uma versão mais nova do Ponte; o resultado desta sincronização não foi adotado. Atualize o Ponte."
                );
            }
            if nine_out {
                crate::idents::set_origin(
                    tx,
                    if promoted { "stamped" } else { "adopted" },
                    Some(lineage),
                    Some(&epoch),
                )?;
            }
            for conflict in &conflicts {
                insert_conflict(tx, conflict)?;
            }
            ensure_queue_settled(tx, &processed_outbox)?;
            delete_sent_outboxes(tx, &processed_outbox)?;
            write_intranet_config(tx, &updated)?;
            if !replaced {
                // First copy, made from this library: its numbers are the
                // reference from now on.
                crate::idmap::reset_frame(tx, true)?;
                // And a copy of the schema of this build: its tasks carry
                // their projects (see `projects_cache_stale`).
                record_cache_schema(tx, crate::storage::FOLDER_CONTENT_SCHEMA)?;
            }
            crate::idmap::save_frame_journal(tx, &payload.journal)?;
            // Both branches: the copy adopted, or the first one published.
            settle_mapping(tx, nine_out && updated.synced_level >= sharedfolder::LEVEL)
        };
        #[cfg(any(test, feature = "test-support"))]
        if let Some(hook) = crate::idents::hooks::BEFORE_ADOPTION.with(|h| h.borrow_mut().take()) {
            hook();
        }
        if let Some(store) = &temp {
            reporter.step("Atualizando o acervo deste computador…");
            let before = self.version_map()?;
            let last_notice = self.last_renumber_notice_id();
            let applied_here = self.apply_snapshot_and(
                &final_snapshot,
                |file_id, capture_id| store.pdf_bytes(file_id, capture_id),
                |id| store.attachment_bytes(id).map(|(_, bytes)| bytes),
                finish,
            );
            if let Err(error) = applied_here {
                self.keep_conflicts(&conflicts)?;
                return Err(error);
            }
            for (key, version) in &self.version_map()? {
                if key.0 == "cabinet" {
                    continue;
                }
                match before.get(key) {
                    None => report.imported_new += 1,
                    Some(before) if before != version => report.imported_changed += 1,
                    _ => {}
                }
            }
            report.changed = true;
            // What the copy renumbered here, found in the adoption itself.
            report.renumbered = self.renumber_notices_after(last_notice).unwrap_or_default();
        } else {
            let tx = self.conn.transaction()?;
            if let Err(error) = finish(&tx) {
                drop(tx);
                self.keep_conflicts(&conflicts)?;
                return Err(error);
            }
            tx.commit()?;
        }
        report.revision = revision;
        // Promoted only when every configured path has its 9 and its stub;
        // otherwise the next exchange finishes the job.
        report.promoted = promoted && stubbed_all;
        if report.promoted {
            report.promotion_wait = None;
        } else if promoted {
            report.promotion_wait = Some(promotion_wait_line(
                "nem todas as pastas receberam o aviso do formato novo; a próxima sincronização termina a atualização",
            ));
        }
        Ok(report)
    }

    /// Takes in the changes of an old copy (format 8) read after the folder
    /// moved to format 9 (design §3.5, Q6). A change is replayed only when
    /// it is one this rule can prove safe, and anything else becomes a card
    /// with its content (never marked applied):
    ///
    /// - an import of a document whose number the base does not have (a new
    ///   document; one that finds an existing record is a card);
    /// - a new task whose uid the base does not have;
    /// - a change addressed only by row numbers (notes, drafts, analyses,
    ///   links, attachments, the Lixeira, task edits…), when every number
    ///   it names is a row INSERTED by an earlier change of the same copy in
    ///   this very replay (the insert log, never a number a receipt merely
    ///   returned; a number used again by the copy is learned again).
    ///
    /// Settings, recursos, categories, projects, templates, examples and
    /// atendimentos (addressed by uid or by spreadsheet) are always cards.
    #[allow(clippy::too_many_arguments)]
    fn take_from_old_copy(
        &self,
        store: &mut Store,
        donor: &crate::sharedfolder::Copy,
        applied: &mut std::collections::BTreeSet<String>,
        journal: &mut Vec<crate::sharedfolder::JournalEntry>,
        carded: &std::collections::BTreeSet<String>,
        conflicts: &mut Vec<SyncConflict>,
        report: &mut FolderSyncReport,
    ) -> Result<()> {
        use IntranetMutation as M;
        let mut entries: Vec<&crate::sharedfolder::JournalEntry> = donor
            .payload
            .journal
            .iter()
            .filter(|e| !applied.contains(&e.uid))
            .collect();
        if entries.is_empty() {
            return Ok(());
        }
        entries.sort_by(|a, b| (a.revision, &a.created_at).cmp(&(b.revision, &b.created_at)));
        // What the base has, read before anything of this copy is replayed.
        let base_numbers: std::collections::BTreeSet<String> = store
            .list_documents("")?
            .into_iter()
            .map(|d| d.document_number.trim().to_uppercase())
            .collect();
        let base_task_uids: std::collections::BTreeSet<String> = store
            .conn
            .prepare("SELECT uid FROM tasks WHERE uid IS NOT NULL AND uid<>''")?
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<_>>()?;
        let device = if donor.header.writer_name.trim().is_empty() {
            "outro aparelho".to_owned()
        } else {
            donor.header.writer_name.trim().to_owned()
        };
        let mut ids = crate::idmap::IdMap::strict();
        for entry in entries {
            // Which changes may be replayed at all.
            let allowed: Result<(), String> = match &entry.mutation {
                M::ImportCapture { capture } | M::ImportBundle { capture, .. } => {
                    let number = capture.document_number.trim().to_uppercase();
                    if base_numbers.contains(&number) {
                        Err(format!(
                            "o registro {} já existe na pasta e pode ter mudado desde então",
                            capture.document_number.trim()
                        ))
                    } else {
                        Ok(())
                    }
                }
                M::SaveTask { task, .. } if task.id <= 0 => {
                    if !task.uid.is_empty() && base_task_uids.contains(&task.uid) {
                        Err("a tarefa já existe na pasta".into())
                    } else {
                        Ok(())
                    }
                }
                M::SaveTask { .. }
                | M::SaveNote { .. }
                | M::SaveDraft { .. }
                | M::SaveAnalysis { .. }
                | M::RelinkTask { .. }
                | M::SaveWorkContext { .. }
                | M::SavePageText { .. }
                | M::AddDocumentLink { .. }
                | M::SetLinkActive { .. }
                | M::TrashItem { .. }
                | M::RestoreItem { .. }
                | M::DeleteDocument { .. }
                | M::AddAttachment { .. }
                | M::UpdateAttachment { .. }
                | M::DeleteAttachment { .. }
                | M::PurgeTrash { .. }
                | M::ExtractAttachmentText { .. }
                | M::ReviewAttachmentText { .. } => Ok(()),
                _ => Err(
                    "é uma alteração que só pode ser refeita conferindo o que a pasta tem hoje"
                        .into(),
                ),
            };
            let remapped = allowed
                .and_then(|_| ids.remap(&entry.mutation, &donor.payload.snapshot, Some(&*store)))
                .and_then(|mutation| {
                    store
                        .keep_unseen_fields(mutation, donor.header.schema_version)
                        .map_err(|e| e.to_string())
                });
            // A purge of an item this copy did not create, whose number names
            // nothing in the base (its numbers never name another item: the
            // floor of the copies): already purged there. It deletes nothing
            // and is no card; any item it names stays a card (unprovable).
            // A kind this build does not know stays a card, as before.
            if let (Err(reason), M::PurgeTrash { kind, id }) = (&remapped, &entry.mutation) {
                let gone = match TrashKind::parse(kind) {
                    Ok(kind) => {
                        crate::trash::purge_finds(&store.conn, kind, *id)?
                            == crate::trash::PurgeFinds::Gone
                    }
                    Err(_) => false,
                };
                if reason == crate::idmap::UNRESOLVED && gone {
                    ids.relearn(&entry.created, &[]);
                    applied.insert(entry.uid.clone());
                    continue;
                }
            }
            // Applied with the insert log open: what it inserted is the only
            // proof of what it created.
            // A failure of the log itself, once the change may be applied,
            // is not a refusal: the whole exchange stops before anything is
            // published (as for the identities of a replay, F2a).
            let mut inserted = crate::idents::Inserted::new();
            let mut broken: Option<anyhow::Error> = None;
            let outcome = match &remapped {
                Ok(mutation) => plain_edit_conflict(mutation, entry.base.as_ref(), &*store)
                    .and_then(|_| {
                        let logged = match replaying_to(mutation, entry.leaves, || {
                            store.run_logged(|s| {
                                s.execute_replayed(&entry.actor, mutation.clone(), None)
                            })
                        }) {
                            Ok(logged) => logged,
                            Err(error) => {
                                // The log did not open: nothing was applied.
                                broken = Some(error);
                                return Err(String::new());
                            }
                        };
                        let reply = logged.result.map_err(|e| e.to_string())?;
                        match logged.closed.and(logged.inserted) {
                            Ok(found) => inserted = found,
                            Err(error) => {
                                broken = Some(error);
                                return Err(String::new());
                            }
                        }
                        Ok(reply)
                    }),
                Err(reason) => Err(reason.clone()),
            };
            if let Some(error) = broken {
                return Err(error.context(format!(
                    "A sincronização parou antes de gravar qualquer coisa: uma alteração antiga («{}») foi reaplicada, mas o registro das linhas que ela inseriu falhou. Nada foi enviado nem adotado; tente de novo.",
                    entry.label
                )));
            }
            match (remapped, outcome) {
                (Ok(mutation), Ok(reply)) => {
                    let created: Vec<crate::idmap::CreatedId> =
                        crate::idmap::created_ids(&*store, &mutation, &reply)?
                            .into_iter()
                            .filter(|c| {
                                inserted.contains_key(&(
                                    crate::idents::kind_of(c.kind).to_owned(),
                                    c.id,
                                ))
                            })
                            .collect();
                    ids.relearn(&entry.created, &created);
                    applied.insert(entry.uid.clone());
                    report.merged_foreign += 1;
                    let revision = store.cabinet_revision()?;
                    journal.push(crate::sharedfolder::JournalEntry {
                        revision,
                        mutation,
                        base: None,
                        created,
                        idents: Vec::new(),
                        // Taken by the translation of numbers: legacy.
                        refs: None,
                        legacy: true,
                        ..entry.clone()
                    });
                }
                (remapped, outcome) => {
                    ids.relearn(&entry.created, &[]);
                    if carded.contains(&entry.uid) {
                        // Carded here already (an old copy read again).
                        continue;
                    }
                    let detail = match (remapped, outcome) {
                        (Err(reason), _) if reason == crate::idmap::UNRESOLVED => {
                            "ela se refere a um item que pode ser outro agora".to_owned()
                        }
                        (Err(reason), _) => reason,
                        (_, Err(error)) => error,
                        _ => String::new(),
                    };
                    let as_entry = OutboxEntry {
                        id: 0,
                        created_at: entry.created_at.clone(),
                        actor: entry.actor.clone(),
                        label: format!("[versão anterior, {device}] {}", entry.label),
                        mutation: entry.mutation.clone(),
                        base: entry.base.clone(),
                        uid: entry.uid.clone(),
                        created: Vec::new(),
                        attempted: false,
                        idents: Vec::new(),
                        refs: entry.refs.clone(),
                        leaves: None,
                    };
                    let content = old_change_content(&entry.mutation);
                    let mut reason = format!(
                        "Alteração de {device} feita numa versão anterior do Ponte depois que a pasta foi atualizada; ela não foi aplicada."
                    );
                    if !detail.is_empty() {
                        reason.push_str(&format!(" ({detail})"));
                    }
                    reason.push_str(&format!("{OLD_COPY_MARK}{content}"));
                    if self.folder_role == crate::formatfloor::FolderRole::Phone {
                        // The phone shows no cards: its words carry it.
                        report.notes.push(format!(
                            "Uma alteração de uma cópia antiga deste aparelho não foi aplicada ({}). Para refazê-la, se ainda for preciso:
{content}",
                            entry.label
                        ));
                    }
                    conflicts.push(conflict_for(&as_entry, &reason, None, true, Named::Gone));
                    report.conflicts += 1;
                }
            }
        }
        Ok(())
    }

    /// Where this library keeps its own last written transport copy: beside
    /// the library file, so every library (and every test) has its own.
    /// `None` for a library without a file (in memory).
    fn guard_copy_path(&self) -> Option<PathBuf> {
        let db = self.conn.path().filter(|p| !p.is_empty())?;
        Some(PathBuf::from(format!("{db}-guarda.ponte")))
    }

    /// Conflicts of an exchange whose last step was undone (a change made
    /// meanwhile): the copy in the folders already counts the conflicting
    /// changes as handled, so the conflicts are kept now or never shown.
    fn keep_conflicts(&mut self, conflicts: &[SyncConflict]) -> Result<()> {
        if conflicts.is_empty() {
            return Ok(());
        }
        let tx = self.conn.transaction()?;
        for conflict in conflicts {
            insert_conflict(&tx, conflict)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Removes a queued change that was sent (or refused), storing the
    /// numbers it taught and its conflict in the same transaction. A row
    /// rewritten while it was sent (a newer edit) stays queued.
    fn finish_outbox_entry(
        &mut self,
        entry_id: i64,
        entry_uid: &str,
        learned: &[(crate::idmap::IdKind, i64, Option<i64>)],
        conflict: Option<&SyncConflict>,
    ) -> Result<()> {
        let tx = self.conn.transaction()?;
        crate::idmap::save(&tx, learned)?;
        if let Some(conflict) = conflict {
            insert_conflict(&tx, conflict)?;
        }
        delete_sent_outbox(&tx, entry_id, entry_uid)?;
        tx.commit()?;
        Ok(())
    }

    /// Gives the queued change `entry_id` (still under `uid_now`, not
    /// rewritten meanwhile) the identity `uid` and the attempt `attempted`.
    fn set_outbox_attempt(
        &mut self,
        entry_id: i64,
        uid_now: &str,
        uid: &str,
        attempted: bool,
    ) -> Result<()> {
        let Some(mut entry) = self
            .list_offline_outbox()?
            .into_iter()
            .find(|e| e.id == entry_id && e.uid == uid_now)
        else {
            return Ok(());
        };
        if entry.attempted == attempted && entry.uid == uid {
            return Ok(());
        }
        entry.attempted = attempted;
        entry.uid = uid.to_owned();
        let tx = self.conn.transaction()?;
        tx.execute(
            "UPDATE offline_outbox SET payload=?1 WHERE id=?2",
            params![seal(&serde_json::to_vec(&entry)?)?, entry_id],
        )?;
        crate::phoneops::rename_outbox(&tx, uid_now, uid)?;
        tx.commit()?;
        Ok(())
    }

    /// Marks a queued change as possibly applied by the main computer.
    fn mark_outbox_attempted(&mut self, entry_id: i64) -> Result<()> {
        let Some(mut entry) = self
            .list_offline_outbox()?
            .into_iter()
            .find(|e| e.id == entry_id)
        else {
            return Ok(());
        };
        if entry.attempted {
            return Ok(());
        }
        entry.attempted = true;
        self.conn.execute(
            "UPDATE offline_outbox SET payload=?1 WHERE id=?2",
            params![seal(&serde_json::to_vec(&entry)?)?, entry_id],
        )?;
        Ok(())
    }

    /// The version of each item here, keyed by its kind and its key: for a
    /// row key of a mapped kind, the identity of the row (v2 §2.6: before
    /// and after an adoption that may give it another number), otherwise
    /// the key as it is.
    fn version_map(&self) -> Result<BTreeMap<(String, String), i64>> {
        let mut statement = self
            .conn
            .prepare("SELECT kind,item_id,version FROM item_versions")?;
        let rows = statement.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })?;
        let mut out = BTreeMap::new();
        for row in rows {
            let (kind, id, version) = row?;
            let ident = match crate::mapper::row_kind(&kind).filter(|k| crate::mapper::addressed(k))
            {
                Some(row_kind) => crate::idents::ident_of(&self.conn, row_kind, id)?,
                None => None,
            };
            out.insert((kind, ident.unwrap_or_else(|| id.to_string())), version);
        }
        Ok(out)
    }

    #[cfg(any(feature = "desktop", test))]
    /// How many changes wait to be sent and when the newest was made
    /// (RFC 3339), without opening them: cheap enough for every frame.
    pub(crate) fn offline_outbox_status(&self) -> Result<(usize, String)> {
        let (count, newest): (i64, Option<String>) = self.conn.query_row(
            "SELECT count(*),max(created_at) FROM offline_outbox",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        Ok((count as usize, newest.unwrap_or_default()))
    }

    /// Sends a change to the main computer. When it cannot be reached, or in
    /// shared-folder mode, the change is applied here and queued to be sent
    /// later. A refusal (conflict, invalid data) comes back as an error.
    pub(crate) fn remote_mutate(
        &mut self,
        cfg: &IntranetConfig,
        mutation: IntranetMutation,
    ) -> Result<MutationReply> {
        self.remote_mutate_to(cfg, mutation, None)
    }

    /// With [`Store::send_only`], the refusal of a change that would be
    /// queued here without reaching the main computer now (nothing written).
    fn refuse_unsent(&self) -> Result<()> {
        if self.send_only {
            return Err(WouldQueue.into());
        }
        Ok(())
    }

    /// [`Store::remote_mutate`] of a numbered manual edit of the record
    /// `target` names; without one, of the record its number names here
    /// now. Every proof, send, queue and local write carries that record.
    pub(crate) fn remote_mutate_to(
        &mut self,
        cfg: &IntranetConfig,
        mutation: IntranetMutation,
        target: Option<&crate::idrefs::ManualTarget>,
    ) -> Result<MutationReply> {
        self.refuse_in_consult()?;
        self.may_be_stored_there = false;
        cfg.validate()?;
        let actor = cfg.member_name.trim().to_owned();
        // What the project of a task means is settled here, where the person
        // saw it, before the change is sent or queued.
        let mutation = self.settle_project_link(mutation);
        let named = match target {
            None => crate::idrefs::ManualTarget::named(&self.conn, &mutation)?,
            Some(_) => None,
        };
        let target = target.or(named.as_ref());
        // One that names no record here could only go by its number (frozen
        // rule 23); a library whose identities were never shared still
        // queues it the legacy way, without proofs.
        ensure!(
            target.is_some()
                || !crate::renumber::is_manual_edit(&mutation)
                || crate::idrefs::proofless(&self.conn)?,
            crate::idrefs::TARGET_GONE
        );
        if cfg.mode == IntranetMode::SharedFolder {
            // There is no host to ask: every change is applied here and
            // queued for the next exchange through the folders. This is the
            // normal way of working, so nothing is announced: there is no
            // main computer to be out of reach.
            let reply = self.queue_locally_as(&actor, mutation, None, target)?;
            self.offline_queued = self.offline_queued.saturating_sub(1);
            return Ok(reply);
        }
        if self.transport_off || cfg.join_pending() {
            // Nothing leaves a library open only to be looked at, nor a
            // first-time client whose replacement was not confirmed yet:
            // the change is kept here, in the queue, exactly as when the
            // main computer is out of reach (without saying it is). After a
            // confirmed replacement it becomes a conflict to redo or discard.
            self.refuse_unsent()?;
            let reply = self.queue_locally_as(&actor, mutation, None, target)?;
            self.offline_queued = self.offline_queued.saturating_sub(1);
            return Ok(reply);
        }
        if !self.list_offline_outbox()?.is_empty() || crate::idmap::has_pending(&self.conn)? {
            // Older changes still wait (or this library still uses its own
            // numbers): this one goes after them, in order, with the next
            // synchronization.
            self.refuse_unsent()?;
            return self.queue_locally_as(&actor, mutation, None, target);
        }
        // The identity is made before the first attempt: if the answer is
        // lost, the queue sends the very same change under the same identity
        // and the main computer recognizes it. So are the proofs of the
        // items it names, in this library's frame, before it is sent.
        let uid = uuid::Uuid::new_v4().simple().to_string();
        // The sources are settled ONCE, here, and the proofs taken in the
        // same transaction, so that nothing can be purged in between (review
        // R3); the fallback below queues this very mutation (review R7). A
        // change that carries no sources takes no write lock: it reads, as
        // it always did, and reaches the main computer while another
        // connection writes (review R8).
        let (mutation, refs) = if Store::carries_sources(&mutation) {
            self.in_one_transaction(|store| {
                let mutation = store.settle_sources(mutation)?;
                let refs = crate::idrefs::Refs::capture(&store.conn, &mutation, None)?
                    .map(|refs| with_target(refs, &mutation, target));
                Ok((mutation, refs))
            })?
        } else {
            let refs = crate::idrefs::Refs::capture(&self.conn, &mutation, None)?
                .map(|refs| with_target(refs, &mutation, target));
            (mutation, refs)
        };
        let mut reached = false;
        let attempt = if self.host_known_unreachable() {
            Err(RpcError::Unreachable(
                "Computador principal fora de alcance (verificado há instantes).".into(),
            ))
        } else {
            send_rpc_tracked(
                cfg,
                &RpcRequest::Mutate {
                    actor: actor.clone(),
                    mutation: mutation.clone(),
                    client_schema: crate::storage::FOLDER_CONTENT_SCHEMA,
                    expected_generation: cfg.host_generation.clone(),
                    mutation_uid: uid.clone(),
                    idents: Vec::new(),
                    refs: refs.clone(),
                    leaves: None,
                },
                &mut reached,
            )
        };
        // A transport failure after the request reached the main computer
        // may leave the change there; an answer says (below).
        self.may_be_stored_there = reached;
        match attempt {
            Ok(RpcResponse::Mutated {
                reply, snapshot, ..
            }) if crate::idents::check(&snapshot, None).is_err() => {
                self.may_be_stored_there = true;
                // Applied there, but the answer cannot be used. The request
                // is kept as it was sent, under its identity, WITHOUT being
                // applied here first (that could fail and lose it): the next
                // synchronization sends it again, the main computer answers
                // with its receipt (never applied twice), and the change
                // arrives here with its copy.
                let _ = reply;
                let tx = self.conn.transaction()?;
                insert_outbox_row(
                    &tx,
                    &OutboxEntry {
                        id: 0,
                        created_at: now_iso(),
                        actor: actor.clone(),
                        label: mutation_label(&mutation),
                        mutation,
                        base: None,
                        uid,
                        created: Vec::new(),
                        attempted: true,
                        idents: Vec::new(),
                        // The proofs captured before the send.
                        refs,
                        leaves: None,
                    },
                )?;
                tx.commit()?;
                bail!(
                    "A alteração foi gravada no computador principal, mas a resposta dele não pôde ser conferida. Ela ficou guardada aqui e aparece depois da próxima sincronização; não a repita."
                )
            }
            Ok(RpcResponse::Mutated {
                reply,
                snapshot,
                proof,
                ..
            }) => {
                // Stored there: a failure from here on (the answer cannot be
                // applied in this copy) leaves it on the main computer.
                self.may_be_stored_there = true;
                // The change is on that computer, but is it still the history
                // this copy comes from? If it went back, its answer replaces
                // nothing here: the next synchronization asks the person.
                if self
                    .host_history_notice(cfg, snapshot.revision, &snapshot.generation)
                    .is_some()
                {
                    bail!(
                        "A alteração foi gravada no computador principal, mas ele voltou a uma cópia mais antiga do acervo (ou a outra história). Nada foi substituído aqui; na próxima sincronização o Ponte pergunta o que fazer."
                    );
                }
                let cfg_clone = cfg.clone();
                let epoch = snapshot.ident_epoch.clone();
                match self.apply_snapshot_and(
                    &snapshot,
                    |file_id, capture_id| fetch_remote_pdf(&cfg_clone, file_id, capture_id),
                    |id| fetch_remote_attachment(&cfg_clone, id),
                    |tx| {
                        ensure_queue_settled(tx, &[])?;
                        adopted_from_host(tx, &epoch)?;
                        settle_mapping(tx, !epoch.is_empty())
                    },
                ) {
                    // The change is on the main computer; this copy catches up
                    // with the next synchronization, after the queued change.
                    // A number the main computer gave does not exist in this
                    // copy yet: it is never handed back as if it did.
                    Err(error) if error.to_string() == QUEUE_GREW => match reply {
                        MutationReply::Unit => Ok(reply),
                        _ => bail!(
                            "A alteração foi gravada no computador principal e aparece aqui na próxima sincronização; não a repita."
                        ),
                    },
                    Err(error) => Err(error),
                    // Each id of the answer by its proof, never the copy's
                    // number (adendo §6, frozen rule 12).
                    Ok(()) => crate::idrefs::translate_reply(&self.conn, &mutation, reply, &proof),
                }
            }
            // One of its items could not be proven on the main computer: the
            // change, as it was made, is kept as a card, never applied there
            // or here by number (review F3.0a2, finding 7).
            Ok(RpcResponse::ProofRefused { message }) => {
                self.may_be_stored_there = false;
                let made = OutboxEntry {
                    id: 0,
                    created_at: now_iso(),
                    actor: actor.clone(),
                    label: mutation_label(&mutation),
                    mutation,
                    base: None,
                    uid,
                    created: Vec::new(),
                    attempted: false,
                    idents: Vec::new(),
                    refs,
                    leaves: None,
                };
                let mut conflict = build_sync_conflict(&made, &message, None, Named::InCopy);
                conflict.unresolved = true;
                insert_conflict(&self.conn, &conflict)?;
                bail!("{message} Ela ficou guardada em Conflitos de edição.")
            }
            // Made against another history: kept, never applied there.
            Ok(RpcResponse::Error { message }) | Err(RpcError::Rejected(message))
                if message == HISTORY_CHANGED =>
            {
                // Refused there, never applied: with `send_only` not kept.
                self.may_be_stored_there = false;
                self.refuse_unsent()?;
                self.queue_locally_as(&actor, mutation, Some((uid, false)), target)
            }
            Ok(RpcResponse::Error { message }) | Err(RpcError::Rejected(message)) => {
                self.may_be_stored_there = false;
                bail!("{message}")
            }
            Ok(_) => bail!("Resposta inesperada do computador principal ao gravar a alteração."),
            Err(RpcError::Unreachable(_)) => {
                // O computador anfitrião está desligado ou inacessível:
                // aplica a alteração localmente e enfileira na caixa de saída offline para sincronização mútua posterior!
                // Se o pedido pode ter chegado (a resposta é que se perdeu), a
                // fila guarda a mesma identidade para o envio seguinte.
                self.note_host_reachability(false);
                // Never sent: with `send_only` not kept. One that may have
                // reached it (the answer was lost) is queued under the same
                // identity whatever is asked: the main computer may hold it.
                if !reached {
                    self.refuse_unsent()?;
                }
                self.queue_locally_as(&actor, mutation, Some((uid, reached)), target)
            }
        }
    }

    /// The epoch of the main computer's identities this client holds (V2),
    /// empty when it never took them: the main computer then sends its
    /// whole snapshot, even at the same revision.
    fn known_host_epoch(&self) -> String {
        match crate::idents::origin(&self.conn) {
            Ok((origin, lineage, Some(epoch)))
                if origin == "adopted" && lineage.as_deref() == Some("principal") =>
            {
                epoch
            }
            _ => String::new(),
        }
    }

    /// The library schema of the copy this library last took from the main
    /// computer or the folders (0: none, or one taken by a Ponte that did not
    /// record it).
    pub(crate) fn cache_schema(&self) -> i64 {
        self.conn
            .query_row("SELECT schema FROM client_cache WHERE id=1", [], |r| {
                r.get(0)
            })
            .optional()
            .ok()
            .flatten()
            .unwrap_or(0)
    }

    /// Whether what this library holds of the main computer predates the
    /// projects: its tasks never carried the link, and only a full copy
    /// settles it (the revision may be the same).
    pub(crate) fn projects_cache_stale(&self) -> bool {
        self.cache_schema() < PROJECTS_SCHEMA
    }

    /// Says, on the side that saw the screen, what the project of a task
    /// change means: a task that names a project is in it; an empty one is the
    /// explicit removal only when this library knew the link and the person
    /// took it off; a new subtask carries the project it just took from its
    /// parent here (or the choice of none), so the change means the same
    /// whenever and wherever it is applied.
    fn settle_project_link(&self, mutation: IntranetMutation) -> IntranetMutation {
        let IntranetMutation::SaveTask {
            mut task,
            expected_version,
            mut no_project,
        } = mutation
        else {
            return mutation;
        };
        if !task.project_uid.is_empty() {
            no_project = false;
        } else if task.id > 0 {
            if !no_project {
                let had = self
                    .list_tasks()
                    .ok()
                    .and_then(|all| all.into_iter().find(|t| t.id == task.id))
                    .is_some_and(|stored| !stored.project_uid.is_empty());
                no_project = had;
            }
        } else if let (false, Some(parent), false) =
            (no_project, task.parent_task_id, self.projects_cache_stale())
        {
            let inherited = crate::projects::project_of_task(&self.conn, parent)
                .and_then(|uid| crate::projects::retain_known(&self.conn, &uid))
                .unwrap_or_default();
            if inherited.is_empty() {
                no_project = true;
            } else {
                task.project_uid = inherited;
            }
        }
        IntranetMutation::SaveTask {
            task,
            expected_version,
            no_project,
        }
    }

    /// Applies the change here and queues it, keeping the state before the
    /// change as the common ancestor for a field-by-field merge later. The
    /// change may already have its identity (`uid`) and, when `attempted`,
    /// may have reached the main computer without the answer coming back;
    /// a numbered manual edit goes with the record it is written to
    /// (`target`).
    ///
    /// The change and its queue entry are written in ONE transaction: after
    /// a crash both are in the library or neither is. Committed apart, a
    /// change applied here whose entry was never written was published by
    /// nothing, and the next copy taken from the others took it away from
    /// this library too, without a card. Every write transaction the change
    /// runs nests in this one ([`crate::storage::write_tx`]).
    pub(crate) fn queue_locally_as(
        &mut self,
        actor: &str,
        mutation: IntranetMutation,
        identity: Option<(String, bool)>,
        target: Option<&crate::idrefs::ManualTarget>,
    ) -> Result<MutationReply> {
        // The slow part of the change (the text of a file, the PDFs of an
        // import) is read before the write lock is taken: the transaction
        // only stores it, and other writers do not wait for it.
        let prepared = self.prepare_slow_part(&mutation)?;
        let (reply, closed) = self.in_one_transaction(|store| {
            store.apply_and_queue(actor, mutation, prepared, identity, target)
        })?;
        #[cfg(any(test, feature = "test-support"))]
        if let Some(pause) =
            crate::idents::hooks::AFTER_LOCAL_COMMIT.with(|h| h.borrow_mut().take())
        {
            pause();
        }
        self.offline_queued += 1;
        // A log that did not close is said, after the change was queued.
        closed?;
        #[cfg(test)]
        crate::idents::test_support::check_f1_step(&self.conn, "uma alteração na fila");
        Ok(reply)
    }

    /// The body of [`Store::queue_locally_as`], inside its transaction: the
    /// change applied here and queued, and whether the log of inserted rows
    /// closed.
    fn apply_and_queue(
        &mut self,
        actor: &str,
        mutation: IntranetMutation,
        prepared: Option<Prepared>,
        identity: Option<(String, bool)>,
        target: Option<&crate::idrefs::ManualTarget>,
    ) -> Result<(MutationReply, Result<()>)> {
        // Inside the transaction that takes the proofs (review R3). One that
        // may have reached the main computer (the reply was lost) was settled
        // before that send, and is queued as it went (review R7). One never
        // delivered, or refused there, is settled again: its proofs are taken
        // now, and a source purged meanwhile would not be provable.
        let mutation = if matches!(identity, Some((_, true))) {
            mutation
        } else {
            self.settle_sources(mutation)?
        };
        let queued_mutation = self.prepare_mutation_for_outbox(mutation.clone());
        let base = self.snapshot_for_mutation(&queued_mutation);
        // The proofs of what the change and its base name, before it runs.
        let refs = crate::idrefs::Refs::capture(&self.conn, &queued_mutation, base.as_ref())?
            .map(|refs| with_target(refs, &queued_mutation, target));
        let logged = self
            .run_logged(|store| store.execute_prepared(actor, mutation, target, prepared, false))?;
        let reply = match logged.result {
            Ok(reply) => reply,
            Err(error) => {
                // Not applied: a failure to close the log is said with it.
                return Err(match logged.closed {
                    Ok(()) => error,
                    Err(closing) => error.context(closing.to_string()),
                });
            }
        };
        // A step of the change that swallowed an error the database answered
        // by undoing the whole transaction (disk full, out of memory) leaves
        // this connection outside it: nothing more is written, the queue
        // entry least of all.
        ensure!(
            !self.conn.is_autocommit(),
            "{}",
            crate::storage::TRANSACTION_LOST
        );
        let queued_mutation = self.carry_store_stamps(queued_mutation, &reply);
        let created = crate::idmap::created_ids(&*self, &queued_mutation, &reply)?;
        // The change is applied: it is queued whatever happens to its
        // identities. Identities that cannot be read (or read back) go
        // missing, which only means the rows get new ones elsewhere; they
        // are never guessed.
        let idents = logged
            .inserted
            .and_then(|inserted| {
                crate::idents::created_idents(&self.conn, &queued_mutation, &reply, &inserted)
            })
            .unwrap_or_default();
        self.enqueue_offline_mutation(
            actor,
            queued_mutation,
            base,
            created,
            idents,
            refs,
            identity,
        )?;
        #[cfg(any(test, feature = "test-support"))]
        if let Some(pause) =
            crate::idents::hooks::BEFORE_QUEUE_COMMIT.with(|h| h.borrow_mut().take())
        {
            pause();
        }
        Ok((reply, logged.closed))
    }

    /// The slow part of `mutation`, done before the write lock is taken: the
    /// text of the file of an example, the PDFs of an import. Inside the
    /// transaction only its result is stored ([`Store::execute_prepared`]).
    /// A refusal here is the change's own (nothing was applied).
    fn prepare_slow_part(&self, mutation: &IntranetMutation) -> Result<Option<Prepared>> {
        Ok(match mutation {
            IntranetMutation::ExtractAttachmentText { attachment_id } => {
                Some(Prepared::Text(self.read_attachment_text(*attachment_id)?))
            }
            IntranetMutation::ImportBundle { capture, files } => Some(Prepared::Bundle(
                crate::files::prepare_bundle(capture, files)?,
            )),
            _ => None,
        })
    }

    /// What the store stamped when it applied `mutation` here goes with the
    /// queued change: the moment a task was concluded. Its replay (this
    /// library rebuilt from the folder, the other computers, a 0.51 one,
    /// the main computer) then keeps that moment instead of stamping its
    /// own, and a form that read the task after saving it finds it as it
    /// left it (review 4, finding 1). A change that names the moment
    /// already, or a task that is not concluded, goes as it is.
    fn carry_store_stamps(
        &self,
        mutation: IntranetMutation,
        reply: &MutationReply,
    ) -> IntranetMutation {
        match mutation {
            IntranetMutation::SaveTask {
                mut task,
                expected_version,
                no_project,
            } if task.status == "concluida" && task.completed_at.is_none() => {
                let id = match reply {
                    MutationReply::Id(id) => *id,
                    _ => task.id,
                };
                let stored = self
                    .list_tasks()
                    .ok()
                    .and_then(|tasks| tasks.into_iter().find(|t| t.id == id));
                if let Some(stored) = stored.filter(|t| t.status == "concluida") {
                    task.completed_at = stored.completed_at;
                }
                IntranetMutation::SaveTask {
                    task,
                    expected_version,
                    no_project,
                }
            }
            other => other,
        }
    }

    fn prepare_mutation_for_outbox(&self, mutation: IntranetMutation) -> IntranetMutation {
        match mutation {
            IntranetMutation::SaveNote {
                document_id,
                note,
                expected_version,
            } => {
                let ver = expected_version.or_else(|| {
                    self.item_version("note", document_id)
                        .ok()
                        .map(|m| m.version)
                });
                IntranetMutation::SaveNote {
                    document_id,
                    note,
                    expected_version: ver,
                }
            }
            IntranetMutation::SaveTask {
                mut task,
                expected_version,
                no_project,
            } => {
                if task.id <= 0 {
                    task.id = 0;
                    IntranetMutation::SaveTask {
                        task,
                        expected_version: None,
                        no_project,
                    }
                } else {
                    let ver = expected_version
                        .or_else(|| self.item_version("task", task.id).ok().map(|m| m.version));
                    IntranetMutation::SaveTask {
                        task,
                        expected_version: ver,
                        no_project,
                    }
                }
            }
            IntranetMutation::RelinkTask {
                task_id,
                document_id,
                expected_version,
            } => {
                let ver = expected_version
                    .or_else(|| self.item_version("task", task_id).ok().map(|m| m.version));
                IntranetMutation::RelinkTask {
                    task_id,
                    document_id,
                    expected_version: ver,
                }
            }
            IntranetMutation::SaveWorkContext {
                document_id,
                value,
                expected_version,
            } => {
                let ver = expected_version.or_else(|| {
                    self.item_version("work_context", document_id)
                        .ok()
                        .map(|m| m.version)
                });
                IntranetMutation::SaveWorkContext {
                    document_id,
                    value,
                    expected_version: ver,
                }
            }
            IntranetMutation::SaveSaiopAttendance {
                mut attendance,
                expected_version,
            } => {
                if attendance.id <= 0 {
                    attendance.id = 0;
                    IntranetMutation::SaveSaiopAttendance {
                        attendance,
                        expected_version: None,
                    }
                } else {
                    let ver = expected_version.or_else(|| {
                        self.item_version("saiop", attendance.id)
                            .ok()
                            .map(|m| m.version)
                    });
                    IntranetMutation::SaveSaiopAttendance {
                        attendance,
                        expected_version: ver,
                    }
                }
            }
            IntranetMutation::SaveTemplate {
                template,
                expected_version,
            } => {
                let ver = expected_version.or_else(|| self.uid_version("template", &template.uid));
                IntranetMutation::SaveTemplate {
                    template,
                    expected_version: ver,
                }
            }
            IntranetMutation::SetTemplateStatus {
                uid,
                status,
                plan,
                expected_version,
            } => {
                let ver = expected_version.or_else(|| self.uid_version("template", &uid));
                IntranetMutation::SetTemplateStatus {
                    uid,
                    status,
                    plan,
                    expected_version: ver,
                }
            }
            IntranetMutation::SaveInstructionBlock {
                block,
                expected_version,
            } => {
                let ver = expected_version.or_else(|| self.uid_version("block", &block.uid));
                IntranetMutation::SaveInstructionBlock {
                    block,
                    expected_version: ver,
                }
            }
            IntranetMutation::SetBlockStatus {
                uid,
                status,
                expected_version,
            } => {
                let ver = expected_version.or_else(|| self.uid_version("block", &uid));
                IntranetMutation::SetBlockStatus {
                    uid,
                    status,
                    expected_version: ver,
                }
            }
            IntranetMutation::SaveExample {
                example,
                expected_version,
            } => {
                let ver = expected_version.or_else(|| self.uid_version("example", &example.uid));
                IntranetMutation::SaveExample {
                    example,
                    expected_version: ver,
                }
            }
            IntranetMutation::SaveResource {
                resource,
                expected_version,
            } => {
                let ver = expected_version.or_else(|| self.uid_version("resource", &resource.uid));
                IntranetMutation::SaveResource {
                    resource,
                    expected_version: ver,
                }
            }
            IntranetMutation::SaveResourceUse {
                item,
                expected_version,
            } => {
                let ver = expected_version.or_else(|| self.uid_version("resource_use", &item.uid));
                IntranetMutation::SaveResourceUse {
                    item,
                    expected_version: ver,
                }
            }
            IntranetMutation::DeleteResource {
                uid,
                expected_version,
            } => {
                let ver = expected_version.or_else(|| self.uid_version("resource", &uid));
                IntranetMutation::DeleteResource {
                    uid,
                    expected_version: ver,
                }
            }
            IntranetMutation::DeleteResourceUse {
                uid,
                expected_version,
            } => {
                let ver = expected_version.or_else(|| self.uid_version("resource_use", &uid));
                IntranetMutation::DeleteResourceUse {
                    uid,
                    expected_version: ver,
                }
            }
            IntranetMutation::SaveCategory {
                category,
                expected_version,
            } => {
                let ver = expected_version.or_else(|| self.uid_version("category", &category.uid));
                IntranetMutation::SaveCategory {
                    category,
                    expected_version: ver,
                }
            }
            IntranetMutation::DeleteCategory {
                uid,
                expected_version,
            } => {
                let ver = expected_version.or_else(|| self.uid_version("category", &uid));
                IntranetMutation::DeleteCategory {
                    uid,
                    expected_version: ver,
                }
            }
            IntranetMutation::SaveProject {
                project,
                expected_version,
            } => {
                let ver = expected_version.or_else(|| self.uid_version("project", &project.uid));
                IntranetMutation::SaveProject {
                    project,
                    expected_version: ver,
                }
            }
            IntranetMutation::DeleteProject {
                uid,
                expected_version,
            } => {
                let ver = expected_version.or_else(|| self.uid_version("project", &uid));
                IntranetMutation::DeleteProject {
                    uid,
                    expected_version: ver,
                }
            }
            other => other,
        }
    }

    /// The version of a uid-addressed item (template, block, example,
    /// resource, use of a resource), or `None` when it does not exist here
    /// yet (a creation).
    fn uid_version(&self, kind: &str, uid: &str) -> Option<i64> {
        if uid.is_empty() {
            return None;
        }
        let exists: bool = match kind {
            "template" => self.template_by_uid(uid).ok().flatten().is_some(),
            "block" => self.block_by_uid(uid).ok().flatten().is_some(),
            "resource" => self.resource_exists(uid),
            "resource_use" => self.resource_use_exists(uid),
            "category" => self.category_exists(uid),
            "project" => self.project_exists(uid),
            _ => self
                .list_examples()
                .ok()
                .is_some_and(|list| list.iter().any(|e| e.uid == uid)),
        };
        if !exists {
            return None;
        }
        self.item_version(kind, crate::work_templates::version_key(uid))
            .ok()
            .map(|m| m.version)
    }

    /// Whether a change carries sources (a draft, an analysis, a record of a
    /// generation): the only ones [`Store::settle_sources`] looks at.
    pub(crate) fn carries_sources(mutation: &IntranetMutation) -> bool {
        matches!(
            mutation,
            IntranetMutation::SaveDraft { .. }
                | IntranetMutation::SaveAnalysis { .. }
                | IntranetMutation::RecordGeneration { .. }
        )
    }

    /// The sources of a change that carries them, settled where its proofs
    /// are taken, in the transaction that takes them (so that nothing can be
    /// purged in between: review R3): one whose attachment this library no
    /// longer has becomes its retired key (frozen rule 16), and every retired
    /// source, whichever build stored it, takes the one inert shape (frozen
    /// rule 16a: the filler of the record, no file). The change then has no
    /// site for a dead attachment, and none that can fail apart from the
    /// record's own.
    pub(crate) fn settle_sources(
        &self,
        mut mutation: IntranetMutation,
    ) -> Result<IntranetMutation> {
        match &mut mutation {
            IntranetMutation::SaveDraft {
                document_id,
                capture_id,
                materials,
                ..
            } => {
                crate::evidence::retire_dead_sources(
                    &self.conn,
                    materials,
                    *document_id,
                    *capture_id,
                )?;
            }
            IntranetMutation::SaveAnalysis {
                document_id,
                analysis,
            } => {
                crate::evidence::retire_dead_in_analysis(&self.conn, analysis, *document_id)?;
            }
            IntranetMutation::RecordGeneration { record } => {
                crate::work_templates::retire_dead_used_sources(&self.conn, record)?;
            }
            _ => {}
        }
        Ok(mutation)
    }

    /// The current stored state of the item a mutation is about to change.
    /// Only the four editable kinds have a meaningful ancestor.
    fn snapshot_for_mutation(&self, mutation: &IntranetMutation) -> Option<IntranetMutation> {
        match mutation {
            IntranetMutation::SaveNote { document_id, .. } => {
                let note = self.load_document(*document_id).ok()?.note;
                Some(IntranetMutation::SaveNote {
                    document_id: *document_id,
                    note,
                    expected_version: None,
                })
            }
            IntranetMutation::SaveTask { task, .. } if task.id > 0 => {
                let current = self
                    .list_tasks()
                    .ok()?
                    .into_iter()
                    .find(|t| t.id == task.id)?;
                Some(IntranetMutation::SaveTask {
                    task: current,
                    expected_version: None,
                    no_project: false,
                })
            }
            IntranetMutation::SaveWorkContext { document_id, .. } => {
                let value = self.load_work_context(*document_id).ok()?;
                Some(IntranetMutation::SaveWorkContext {
                    document_id: *document_id,
                    value,
                    expected_version: None,
                })
            }
            IntranetMutation::SaveSaiopAttendance { attendance, .. } if attendance.id > 0 => {
                let mut current = self
                    .list_saiop_attendances()
                    .ok()?
                    .into_iter()
                    .find(|a| a.id == attendance.id)?;
                // The base names only tasks this library has, as the change
                // does: a number stored before this version for a task
                // purged since would be proved by nothing (re-check N1).
                current.task_ids =
                    crate::saiop::live_task_ids(&self.conn, &current.task_ids).ok()?;
                Some(IntranetMutation::SaveSaiopAttendance {
                    attendance: current,
                    expected_version: None,
                })
            }
            IntranetMutation::SaveResource { resource, .. } if !resource.uid.is_empty() => {
                let current = self
                    .list_resources()
                    .ok()?
                    .into_iter()
                    .find(|r| r.uid == resource.uid)?;
                Some(IntranetMutation::SaveResource {
                    resource: current,
                    expected_version: None,
                })
            }
            IntranetMutation::SaveCategory { category, .. } if !category.uid.is_empty() => {
                let current = self
                    .list_categories()
                    .ok()?
                    .into_iter()
                    .find(|c| c.uid == category.uid)?;
                Some(IntranetMutation::SaveCategory {
                    category: current,
                    expected_version: None,
                })
            }
            IntranetMutation::SaveProject { project, .. } if !project.uid.is_empty() => {
                let current = self
                    .list_projects()
                    .ok()?
                    .into_iter()
                    .find(|p| p.uid == project.uid)?;
                Some(IntranetMutation::SaveProject {
                    project: current,
                    expected_version: None,
                })
            }
            IntranetMutation::SetLinkActive { id, .. } => {
                let active = self.plain_value("document_link", *id)?;
                Some(IntranetMutation::SetLinkActive {
                    id: *id,
                    active: active == "true",
                })
            }
            IntranetMutation::UpdateAttachment { id, .. } => {
                let description = self.plain_value("attachment", *id)?;
                Some(IntranetMutation::UpdateAttachment {
                    id: *id,
                    description,
                })
            }
            IntranetMutation::SaveResourceUse { item, .. } if !item.uid.is_empty() => {
                let current = self
                    .list_resource_uses()
                    .ok()?
                    .into_iter()
                    .find(|u| u.uid == item.uid)?;
                Some(IntranetMutation::SaveResourceUse {
                    item: current,
                    expected_version: None,
                })
            }
            _ => None,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn enqueue_offline_mutation(
        &mut self,
        actor: &str,
        mutation: IntranetMutation,
        base: Option<IntranetMutation>,
        created: Vec<crate::idmap::CreatedId>,
        idents: Vec<crate::idents::SlotIdent>,
        refs: Option<crate::idrefs::Refs>,
        identity: Option<(String, bool)>,
    ) -> Result<()> {
        let existing = self.list_offline_outbox()?;
        // A relink is never merged into another change, and nothing is merged
        // across it: later edits of the task follow it in the queue.
        let target_key = if matches!(mutation, IntranetMutation::RelinkTask { .. }) {
            None
        } else {
            mutation_target_key(&mutation)
        };
        let mut mutation = mutation;
        if let Some(key) = target_key {
            let last = existing
                .iter()
                .rev()
                .find(|e| mutation_target_key(&e.mutation).as_deref() == Some(key.as_str()))
                .filter(|e| !matches!(e.mutation, IntranetMutation::RelinkTask { .. }));
            if let Some(prev) = last
                // A change that may already be on the main computer is not
                // rewritten: its identity must stay what was sent.
                .filter(|e| !e.attempted)
                // Nor one without proofs (an older Ponte's), nor one made in
                // another frame: the new edit goes after it instead.
                .filter(|e| e.refs.as_ref().map(|r| &r.frame) == refs.as_ref().map(|r| &r.frame))
                .cloned()
            {
                // The merged edit keeps the place of the first one (later
                // changes may depend on it), unless it now refers to items
                // created by changes queued after that place.
                let later = crate::idmap::IdMap::refusing(
                    existing
                        .iter()
                        .filter(|e| e.id > prev.id)
                        .flat_map(|e| e.created.iter()),
                );
                let must_move = later.remap(&mutation, &*self, None).is_err();
                // A task that now names a project created by a change queued
                // after that place must follow it too: saved before it, the
                // receiver would not know the project and clear the link.
                let must_move = must_move
                    || matches!(
                        &mutation,
                        IntranetMutation::SaveTask { task, .. }
                            if !task.project_uid.is_empty()
                                && existing.iter().filter(|e| e.id > prev.id).any(|e| matches!(
                                    &e.mutation,
                                    IntranetMutation::SaveProject { project, .. }
                                        if project.uid == task.project_uid
                                ))
                    );
                // Moving the merged edit behind a change queued after it is
                // only safe when nothing there can depend on it (the edit
                // of a project cannot). Otherwise (a later completion that
                // needs this task done, say) the earlier entry stays where it
                // is, and what is new goes at the end as an entry of its own,
                // expecting the version the earlier entry leaves.
                if must_move
                    && matches!(mutation, IntranetMutation::SaveTask { .. })
                    && existing
                        .iter()
                        .any(|e| e.id > prev.id && !is_project_mutation(&e.mutation))
                {
                    let mut mutation = mutation;
                    if let IntranetMutation::SaveTask {
                        expected_version, ..
                    } = &mut mutation
                    {
                        *expected_version = match &prev.mutation {
                            IntranetMutation::SaveTask {
                                expected_version: Some(_),
                                ..
                            } => leaves_of(&prev.mutation, prev.leaves),
                            _ => None,
                        };
                    }
                    self.insert_outbox_entry(
                        actor,
                        mutation,
                        base,
                        Vec::new(),
                        idents,
                        refs,
                        None,
                    )?;
                    return Ok(());
                }
                // The version this save leaves the item at here: one past
                // the version it was made on. Its replay, merged with the
                // earlier saves, must leave the item there too, or the
                // exchange would bring this library's version back below
                // what its screens hold (a false "edição simultânea" and,
                // once the number is reached again, an edit of another
                // computer saved over without a question).
                // A creation that absorbs later saves (an item addressed by
                // its uid, created and edited before the first exchange)
                // keeps where they left it too.
                let made_on = expected_version_of(&mutation);
                let coalesced = preserve_original_base_version(&prev.mutation, mutation);
                let leaves = sound_leaves(&coalesced, made_on.and_then(|v| v.checked_add(1)));
                // The proofs follow what is kept: the new mutation's, and the
                // base's of the entry whose base is kept.
                let merged_refs = refs.map(|refs| crate::idrefs::Refs {
                    base: match (&prev.base, &prev.refs) {
                        (Some(_), Some(kept)) => kept.base.clone(),
                        _ => refs.base,
                    },
                    ..refs
                });
                let updated = OutboxEntry {
                    id: prev.id,
                    created_at: now_iso(),
                    actor: actor.to_owned(),
                    label: mutation_label(&coalesced),
                    mutation: coalesced,
                    // The ancestor is the state before the FIRST offline edit.
                    base: prev.base.or(base),
                    // A coalesced edit is a new change: a copy that had the
                    // first version must take this one too.
                    uid: uuid::Uuid::new_v4().simple().to_string(),
                    // Edits create nothing: what the first one recorded stays.
                    created: prev.created,
                    attempted: false,
                    // The rows a merged edit inserted (a second note) are the
                    // ones its replay reproduces: their identities replace the
                    // earlier ones. An edit that inserted nothing keeps them.
                    idents: if idents.is_empty() {
                        prev.idents
                    } else {
                        idents
                    },
                    refs: merged_refs,
                    leaves,
                };
                let payload = seal(&serde_json::to_vec(&updated)?)?;
                if must_move {
                    let tx = crate::storage::write_tx(&self.conn)?;
                    tx.execute("DELETE FROM offline_outbox WHERE id=?1", params![prev.id])?;
                    tx.execute(
                        "INSERT INTO offline_outbox(created_at,payload) VALUES(?1,?2)",
                        params![updated.created_at, payload],
                    )?;
                    tx.commit()?;
                } else {
                    self.conn.execute(
                        "UPDATE offline_outbox SET created_at=?1, payload=?2 WHERE id=?3",
                        params![updated.created_at, payload, prev.id],
                    )?;
                }
                return Ok(());
            }
            // An earlier entry of the same item is kept as it is (sent
            // already, or without proofs, or of another frame): the replay
            // applies it once, whatever edits were merged into it here, so
            // this one expects the version that entry leaves, never the
            // local one (review F3.0a1, finding 4).
            if let Some(after) = last.and_then(|prev| leaves_of(&prev.mutation, prev.leaves)) {
                if let Some(expected) = expected_version_mut(&mut mutation) {
                    if expected.is_some() {
                        *expected = Some(after);
                    }
                }
            }
        }
        self.insert_outbox_entry(actor, mutation, base, created, idents, refs, identity)
    }

    #[allow(clippy::too_many_arguments)]
    fn insert_outbox_entry(
        &mut self,
        actor: &str,
        mutation: IntranetMutation,
        base: Option<IntranetMutation>,
        created: Vec<crate::idmap::CreatedId>,
        idents: Vec<crate::idents::SlotIdent>,
        refs: Option<crate::idrefs::Refs>,
        identity: Option<(String, bool)>,
    ) -> Result<()> {
        let (uid, attempted) =
            identity.unwrap_or_else(|| (uuid::Uuid::new_v4().simple().to_string(), false));
        let entry = OutboxEntry {
            id: 0,
            created_at: now_iso(),
            actor: actor.to_owned(),
            label: mutation_label(&mutation),
            mutation,
            base,
            uid,
            created,
            attempted,
            idents,
            refs,
            leaves: None,
        };
        insert_outbox_row(&self.conn, &entry)
    }

    /// A record and its attachments, written in ONE transaction: all of it
    /// is in the library or none of it (see `import_capture_core`). Where
    /// changes are queued (shared-folder mode) the queued copies are part of
    /// that transaction. `None` when that cannot be done: on a computer
    /// connected to a main computer each change is a request to it, so the
    /// caller must send them one by one.
    pub(crate) fn import_with_attachments_atomically(
        &mut self,
        capture: &Capture,
        attachments: &[crate::attachments::AttachmentInput<'_>],
        operation: Option<&str>,
    ) -> Result<Option<(ImportReceipt, usize)>> {
        let queue_actor = match self.client_config()? {
            None => None,
            Some(cfg) if cfg.mode == IntranetMode::SharedFolder => {
                cfg.validate()?;
                Some(cfg.member_name.trim().to_owned())
            }
            Some(_) => return Ok(None),
        };
        let extras = crate::storage::ImportExtras {
            attachments,
            queue_actor: queue_actor.as_deref(),
            operation,
        };
        // Applied here as `execute_mutation` applies a queued change: as the
        // member, and without being sent anywhere.
        let prev_suppress = self.suppress_remote;
        let prev_actor = self.actor_override.clone();
        if let Some(actor) = &queue_actor {
            self.suppress_remote = true;
            self.actor_override = actor.clone();
        }
        let result = self.import_capture_core(capture, &[], Some(&extras), None, false);
        self.suppress_remote = prev_suppress;
        self.actor_override = prev_actor;
        result.map(Some)
    }

    /// Changes saved here and not yet sent, oldest first; memoized until the
    /// library changes.
    pub fn list_offline_outbox(&self) -> Result<Vec<OutboxEntry>> {
        self.cached("offline_outbox", || self.list_offline_outbox_uncached())
    }
    fn list_offline_outbox_uncached(&self) -> Result<Vec<OutboxEntry>> {
        let mut stmt = self
            .conn
            .prepare("SELECT id,created_at,payload FROM offline_outbox ORDER BY id ASC")?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Vec<u8>>(2)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, created_at, blob) = row?;
            let mut item: OutboxEntry = serde_json::from_slice(&unseal(&blob)?)?;
            item.id = id;
            item.created_at = created_at;
            if item.uid.is_empty() {
                // Queued by an older version: a stable stand-in identity.
                item.uid = outbox_uid("", &item.created_at, id);
            }
            out.push(item);
        }
        Ok(out)
    }

    /// Editing conflicts waiting for a decision; memoized until the library
    /// changes.
    pub fn list_sync_conflicts(&self) -> Result<Vec<SyncConflict>> {
        self.cached("sync_conflicts", || self.list_sync_conflicts_uncached())
    }
    fn list_sync_conflicts_uncached(&self) -> Result<Vec<SyncConflict>> {
        let mut stmt = self
            .conn
            .prepare("SELECT id,created_at,payload FROM offline_conflicts ORDER BY id ASC")?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Vec<u8>>(2)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, created_at, blob) = row?;
            let mut item: SyncConflict = serde_json::from_slice(&unseal(&blob)?)?;
            // Resolved: remembered only to not card the same change again.
            if !item.resolved_at.is_empty() {
                continue;
            }
            item.id = id;
            item.created_at = created_at;
            // The local view (v2 §2.7): the change as made, its numbers by
            // its proofs here, now. One that does not resolve here can only
            // be copied or dismissed. Older cards keep their numbers.
            if let Some(refs) = &item.refs {
                let here = crate::idrefs::frame_tag(&self.conn)?;
                let holds = refs.frame == here;
                match refs.resolve(
                    &item.mutation,
                    item.base.as_ref(),
                    &self.conn,
                    holds,
                    Some(&here.epoch),
                ) {
                    Ok((mutation, base, _)) => {
                        // A purge is told by its proof now: resolved here, it
                        // names its record (or none: done), whatever the
                        // exchange that made the card could tell.
                        if matches!(mutation, IntranetMutation::PurgeTrash { .. }) {
                            item.unresolved = false;
                        }
                        (item.mutation, item.base) = (mutation, base)
                    }
                    Err(_) => item.unresolved = true,
                }
            }
            out.push(item);
        }
        Ok(out)
    }

    pub fn resolve_sync_conflict(
        &mut self,
        conflict_id: i64,
        resolution: ConflictResolution,
    ) -> Result<()> {
        let conflicts = self.list_sync_conflicts()?;
        let conflict = conflicts
            .into_iter()
            .find(|c| c.id == conflict_id)
            .context("Conflito de edição não encontrado.")?;

        // A purge of the Lixeira is applied again only to the record it
        // proves, and only while that record is in the Lixeira; one whose
        // effect already holds is done.
        if resolution != ConflictResolution::KeepHost {
            if let IntranetMutation::PurgeTrash { kind, id } = &conflict.mutation {
                if conflict.unresolved {
                    bail!("{}", crate::trash::PURGE_UNPROVEN);
                }
                let finds = crate::trash::purge_finds(&self.conn, TrashKind::parse(kind)?, *id)?;
                if finds == crate::trash::PurgeFinds::Gone {
                    // Nothing to delete: purged already (proved gone by its
                    // identity, or no item at all at its number).
                    retire_conflict(&self.conn, conflict_id)?;
                    return Ok(());
                }
                // An older card names its item by a number only, which a
                // library addressed by identity cannot prove (rule 23).
                if conflict.refs.is_none() && crate::idents::is_mapped(&self.conn)? {
                    bail!("{}", crate::trash::PURGE_UNPROVEN);
                }
                match finds {
                    crate::trash::PurgeFinds::Live => bail!("{}", crate::trash::PURGE_RESTORED),
                    crate::trash::PurgeFinds::UnderTrashed => {
                        bail!("{}", crate::trash::PURGE_UNDER_TRASHED)
                    }
                    _ => {}
                }
            }
        }

        // Its numbers mean nothing in the team's library: only redone.
        if conflict.unresolved && resolution != ConflictResolution::KeepHost {
            bail!("{}", crate::idmap::UNRESOLVED);
        }
        // The conflict uses the team's numbers; while a translation is
        // pending (a synchronization that stopped halfway) this library
        // still uses its own.
        if resolution != ConflictResolution::KeepHost && crate::idmap::has_pending(&self.conn)? {
            bail!("A sincronização com o computador principal ainda não terminou. Sincronize e tente de novo.");
        }
        match resolution {
            ConflictResolution::KeepHost => {
                // Mantém a versão que já está no anfitrião (e sincronizada localmente) e remove o alerta de choque.
                retire_conflict(&self.conn, conflict_id)
            }
            ConflictResolution::KeepLocal => {
                // An edit of a manual record is applied again only to the
                // record it was written against, with the card's target.
                let (mutation, target) = self
                    .revalidated_manual_edit(&conflict)
                    .map_err(anyhow::Error::msg)?;
                let rebased = match mutation {
                    IntranetMutation::ImportCapture { mut capture }
                        if capture.is_pending_manual()
                            && (conflict
                                .reason
                                .contains(crate::storage::REQUEST_OF_ANOTHER_RECORD)
                                || crate::storage::creation_here(&self.conn, &capture)?
                                    == crate::storage::CreationHere::Other) =>
                    {
                        // A retry after the principal applied the resolution but
                        // before this card was retired must find that same copy.
                        let uid =
                            outbox_uid(&conflict.mutation_uid, &conflict.created_at, conflict.id);
                        let digest = Sha256::digest(format!(
                            "ponte-keep-creation\n{}\n{uid}",
                            capture.request_id
                        ));
                        let mut bytes = [0; 16];
                        bytes.copy_from_slice(&digest[..16]);
                        capture.request_id = uuid::Builder::from_custom_bytes(bytes)
                            .into_uuid()
                            .to_string();
                        IntranetMutation::ImportCapture { capture }
                    }
                    other => self.rebase_mutation_to_current(other)?,
                };
                self.redo_and_retire(&conflict.actor, rebased, target.as_ref(), conflict_id)
            }
            ConflictResolution::Merge => {
                let (mutation, target) = self
                    .revalidated_manual_edit(&conflict)
                    .map_err(anyhow::Error::msg)?;
                let merged =
                    self.build_merged_mutation(&conflict.actor, mutation, conflict.base.as_ref())?;
                self.redo_and_retire(&conflict.actor, merged, target.as_ref(), conflict_id)
            }
        }
    }

    /// Applies again, as `actor`, the change a card kept (as the person
    /// chose it) and retires the card. In the shared folder both are written
    /// in one transaction: a crash leaves the card with nothing applied, or
    /// the change applied and queued without its card, never both. On a
    /// client the change is a request to the main computer, which no local
    /// transaction can hold.
    fn redo_and_retire(
        &mut self,
        actor: &str,
        mutation: IntranetMutation,
        target: Option<&crate::idrefs::ManualTarget>,
        conflict_id: i64,
    ) -> Result<()> {
        let cfg = self.load_intranet_config()?;
        if cfg.mode == IntranetMode::SharedFolder {
            return self.in_one_transaction(|store| {
                store.remote_mutate_to(&cfg, mutation, target)?;
                retire_conflict(&store.conn, conflict_id)
            });
        }
        if cfg.mode.queues_changes() {
            self.remote_mutate_to(&cfg, mutation, target)?;
        } else {
            self.execute_bound(actor, mutation, target)?;
        }
        retire_conflict(&self.conn, conflict_id)
    }

    fn rebase_mutation_to_current(&self, mutation: IntranetMutation) -> Result<IntranetMutation> {
        Ok(match mutation {
            IntranetMutation::SaveNote {
                document_id, note, ..
            } => {
                let ver = self.item_version("note", document_id)?.version;
                IntranetMutation::SaveNote {
                    document_id,
                    note,
                    expected_version: Some(ver),
                }
            }
            IntranetMutation::SaveTask {
                mut task,
                no_project,
                ..
            } => {
                let ver = self.item_version("task", task.id)?.version;
                // The link is not edited by a plain save: it follows the one
                // the task has now (another computer may have relinked it).
                if let Some(current) = self.list_tasks()?.into_iter().find(|t| t.id == task.id) {
                    task.document_id = current.document_id;
                }
                IntranetMutation::SaveTask {
                    task,
                    expected_version: Some(ver),
                    no_project,
                }
            }
            IntranetMutation::RelinkTask {
                task_id,
                document_id,
                ..
            } => {
                let ver = self.item_version("task", task_id)?.version;
                IntranetMutation::RelinkTask {
                    task_id,
                    document_id,
                    expected_version: Some(ver),
                }
            }
            IntranetMutation::SaveWorkContext {
                document_id, value, ..
            } => {
                let ver = self.item_version("work_context", document_id)?.version;
                IntranetMutation::SaveWorkContext {
                    document_id,
                    value,
                    expected_version: Some(ver),
                }
            }
            IntranetMutation::SaveSaiopAttendance { attendance, .. } => {
                let ver = self.item_version("saiop", attendance.id)?.version;
                IntranetMutation::SaveSaiopAttendance {
                    attendance,
                    expected_version: Some(ver),
                }
            }
            IntranetMutation::CreateTaskForSaiop {
                attendance_id,
                task,
                title,
                ..
            } => {
                let ver = self.item_version("saiop", attendance_id)?.version;
                IntranetMutation::CreateTaskForSaiop {
                    attendance_id,
                    task,
                    title,
                    expected_version: Some(ver),
                }
            }
            IntranetMutation::SaveTemplate { template, .. } => {
                let ver = self.uid_version("template", &template.uid);
                IntranetMutation::SaveTemplate {
                    template,
                    expected_version: ver,
                }
            }
            IntranetMutation::SetTemplateStatus {
                uid, status, plan, ..
            } => {
                let ver = self.uid_version("template", &uid);
                IntranetMutation::SetTemplateStatus {
                    uid,
                    status,
                    plan,
                    expected_version: ver,
                }
            }
            IntranetMutation::SaveInstructionBlock { block, .. } => {
                let ver = self.uid_version("block", &block.uid);
                IntranetMutation::SaveInstructionBlock {
                    block,
                    expected_version: ver,
                }
            }
            IntranetMutation::SetBlockStatus { uid, status, .. } => {
                let ver = self.uid_version("block", &uid);
                IntranetMutation::SetBlockStatus {
                    uid,
                    status,
                    expected_version: ver,
                }
            }
            IntranetMutation::SaveExample { example, .. } => {
                let ver = self.uid_version("example", &example.uid);
                IntranetMutation::SaveExample {
                    example,
                    expected_version: ver,
                }
            }
            IntranetMutation::SaveResource { resource, .. } => {
                let ver = self.uid_version("resource", &resource.uid);
                IntranetMutation::SaveResource {
                    resource,
                    expected_version: ver,
                }
            }
            IntranetMutation::SaveResourceUse { item, .. } => {
                let ver = self.uid_version("resource_use", &item.uid);
                IntranetMutation::SaveResourceUse {
                    item,
                    expected_version: ver,
                }
            }
            IntranetMutation::DeleteResource { uid, .. } => {
                let ver = self.uid_version("resource", &uid);
                IntranetMutation::DeleteResource {
                    uid,
                    expected_version: ver,
                }
            }
            IntranetMutation::DeleteResourceUse { uid, .. } => {
                let ver = self.uid_version("resource_use", &uid);
                IntranetMutation::DeleteResourceUse {
                    uid,
                    expected_version: ver,
                }
            }
            IntranetMutation::SaveCategory { category, .. } => {
                let ver = self.uid_version("category", &category.uid);
                IntranetMutation::SaveCategory {
                    category,
                    expected_version: ver,
                }
            }
            IntranetMutation::DeleteCategory { uid, .. } => {
                let ver = self.uid_version("category", &uid);
                IntranetMutation::DeleteCategory {
                    uid,
                    expected_version: ver,
                }
            }
            IntranetMutation::SaveProject { project, .. } => {
                let ver = self.uid_version("project", &project.uid);
                IntranetMutation::SaveProject {
                    project,
                    expected_version: ver,
                }
            }
            IntranetMutation::DeleteProject { uid, .. } => {
                let ver = self.uid_version("project", &uid);
                IntranetMutation::DeleteProject {
                    uid,
                    expected_version: ver,
                }
            }
            other => other,
        })
    }

    /// Three-way merge of the offline edit against the host version, using the
    /// state before the offline edit as common ancestor:
    /// - a field changed on one side only takes that side's value;
    /// - a text changed on both sides keeps both texts;
    /// - a scalar changed on both sides keeps the local value and records the
    ///   host value in the item itself, so nothing is lost silently.
    ///
    /// Without an ancestor (entries queued by older versions) every differing
    /// field counts as changed on both sides.
    fn build_merged_mutation(
        &self,
        actor: &str,
        mutation: IntranetMutation,
        base: Option<&IntranetMutation>,
    ) -> Result<IntranetMutation> {
        let stamp = format!(
            "[Mesclagem em {} por {actor}]",
            crate::labels::datetime(&now_iso())
        );
        match mutation {
            IntranetMutation::SaveNote {
                document_id,
                note: local_note,
                ..
            } => {
                let host_note = self
                    .load_document(document_id)
                    .map(|d| d.note)
                    .unwrap_or_default();
                let base_note = match base {
                    Some(IntranetMutation::SaveNote { note, .. }) => Some(note.as_str()),
                    _ => None,
                };
                let ver = self.item_version("note", document_id)?.version;
                Ok(IntranetMutation::SaveNote {
                    document_id,
                    note: pick_text(base_note, &host_note, &local_note, actor),
                    expected_version: Some(ver),
                })
            }
            IntranetMutation::SaveTask {
                task: local_task,
                no_project: local_no_project,
                ..
            } => {
                let ver = self.item_version("task", local_task.id)?.version;
                let host_task = self
                    .list_tasks()?
                    .into_iter()
                    .find(|t| t.id == local_task.id);
                let base_task = match base {
                    Some(IntranetMutation::SaveTask { task, .. }) => Some(task),
                    _ => None,
                };
                let merged_task = if let Some(ht) = host_task {
                    let mut m = ht.clone();
                    let mut kept = Vec::new();
                    macro_rules! scalar {
                        ($field:ident, $label:expr, $show:expr) => {{
                            let (value, both) =
                                pick(base_task.map(|b| &b.$field), &ht.$field, &local_task.$field);
                            if both {
                                kept.push(format!(
                                    "{}: no computador principal estava \"{}\"",
                                    $label,
                                    $show(&ht.$field)
                                ));
                            }
                            m.$field = value;
                        }};
                    }
                    let plain = |v: &String| v.clone();
                    scalar!(title, "Título", plain);
                    scalar!(action, "Ação", |v: &String| crate::tasks::action_label(v)
                        .to_owned());
                    scalar!(status, "Situação", |v: &String| {
                        crate::tasks::status_label(v).to_owned()
                    });
                    scalar!(priority, "Prioridade", |v: &String| {
                        crate::labels::priority(v).to_owned()
                    });
                    scalar!(due_date, "Prazo", |v: &String| crate::labels::date(v));
                    let base_schedule = base_task.map(|b| (&b.scheduled_start, &b.scheduled_end));
                    let host_schedule = (&ht.scheduled_start, &ht.scheduled_end);
                    let local_schedule = (&local_task.scheduled_start, &local_task.scheduled_end);
                    let (schedule, both) = if base_task.is_none()
                        && local_task.scheduled_start.is_empty()
                        && local_task.scheduled_end.is_empty()
                    {
                        (host_schedule, false)
                    } else {
                        pick(base_schedule.as_ref(), &host_schedule, &local_schedule)
                    };
                    if both {
                        kept.push(format!(
                            "Planejamento: no computador principal estava \"{} – {}\"",
                            ht.scheduled_start, ht.scheduled_end
                        ));
                    }
                    m.scheduled_start = schedule.0.clone();
                    m.scheduled_end = schedule.1.clone();
                    if base_task.is_some() || local_task.estimate_minutes != 0 {
                        scalar!(estimate_minutes, "Estimativa", |v: &u32| v.to_string());
                    }
                    if base_task.is_some() || local_task.parent_task_id.is_some() {
                        scalar!(parent_task_id, "Tarefa pai", |v: &Option<i64>| format!(
                            "{v:?}"
                        ));
                    }
                    if base_task.is_some() || !local_task.reminder_offsets_minutes.is_empty() {
                        scalar!(reminder_offsets_minutes, "Avisos", |v: &Vec<u32>| format!(
                            "{v:?}"
                        ));
                    }
                    scalar!(due_source, "Origem do prazo", plain);
                    scalar!(reminder_date, "Lembrete", |v: &String| crate::labels::date(
                        v
                    ));
                    scalar!(assignee, "Responsável", plain);
                    scalar!(project_uid, "Projeto", |v: &String| self
                        .get_project(v)
                        .ok()
                        .flatten()
                        .map(|p| p.name)
                        .unwrap_or_default());
                    // The writer took the task out of its project on purpose:
                    // an empty link equal to the ancestor's is then a choice,
                    // not "untouched", and a link the other copy gave the task
                    // meanwhile does not survive it.
                    if local_no_project
                        && local_task.project_uid.is_empty()
                        && !m.project_uid.is_empty()
                    {
                        let base_link = base_task.map(|b| b.project_uid.as_str());
                        if base_link != Some(m.project_uid.as_str()) {
                            kept.push(format!(
                                "Projeto: no computador principal estava \"{}\"",
                                self.get_project(&m.project_uid)
                                    .ok()
                                    .flatten()
                                    .map(|p| p.name)
                                    .unwrap_or_default()
                            ));
                        }
                        m.project_uid.clear();
                    }
                    m.categories = crate::categories::merge_uids(
                        base_task.map(|b| b.categories.as_slice()),
                        &ht.categories,
                        &local_task.categories,
                    );
                    m.notes = pick_text(
                        base_task.map(|b| b.notes.as_str()),
                        &ht.notes,
                        &local_task.notes,
                        actor,
                    );
                    m.outcome = pick_text(
                        base_task.map(|b| b.outcome.as_str()),
                        &ht.outcome,
                        &local_task.outcome,
                        actor,
                    );
                    m.checklist = merge_checklist(
                        base_task.map(|b| b.checklist.as_slice()),
                        &ht.checklist,
                        &local_task.checklist,
                        &mut kept,
                    );
                    m.dependencies = merge_dependencies(
                        base_task.map(|b| b.dependencies.as_slice()),
                        &ht.dependencies,
                        &local_task.dependencies,
                    );
                    m.completed_at = if m.status == "concluida" {
                        local_task.completed_at.clone().or(ht.completed_at.clone())
                    } else {
                        None
                    };
                    if !kept.is_empty() {
                        m.notes.push_str(&format!(
                            "\n\n{stamp} Campos alterados nos dois lados; sua versão prevaleceu:\n• {}",
                            kept.join("\n• ")
                        ));
                    }
                    m
                } else {
                    local_task
                };
                Ok(IntranetMutation::SaveTask {
                    no_project: merged_task.project_uid.is_empty() && local_no_project,
                    task: merged_task,
                    expected_version: Some(ver),
                })
            }
            IntranetMutation::SaveWorkContext {
                document_id,
                value: local_ctx,
                ..
            } => {
                let ver = self.item_version("work_context", document_id)?.version;
                let host_ctx = self.load_work_context(document_id).unwrap_or_default();
                let base_ctx = match base {
                    Some(IntranetMutation::SaveWorkContext { value, .. }) => Some(value),
                    _ => None,
                };
                let mut m = host_ctx.clone();
                let mut kept = Vec::new();
                macro_rules! scalar {
                    ($field:ident, $label:expr, $show:expr) => {{
                        let (value, both) = pick(
                            base_ctx.map(|b| &b.$field),
                            &host_ctx.$field,
                            &local_ctx.$field,
                        );
                        if both {
                            kept.push(format!(
                                "{}: no computador principal estava \"{}\"",
                                $label,
                                $show(&host_ctx.$field)
                            ));
                        }
                        m.$field = value;
                    }};
                }
                let plain = |v: &String| v.clone();
                scalar!(purpose, "Finalidade", |v: &String| {
                    crate::work_context::purpose_label(v).to_owned()
                });
                scalar!(document_type, "Tipo local", plain);
                scalar!(priority, "Prioridade", |v: &String| {
                    crate::labels::priority(v).to_owned()
                });
                scalar!(sender, "Remetente informado", plain);
                scalar!(received_date, "Recebido em", |v: &String| {
                    crate::labels::date(v)
                });
                scalar!(process_number, "Processo vinculado", plain);
                m.categories = crate::categories::merge_uids(
                    base_ctx.map(|b| b.categories.as_slice()),
                    &host_ctx.categories,
                    &local_ctx.categories,
                );
                m.subjects = pick_text(
                    base_ctx.map(|b| b.subjects.as_str()),
                    &host_ctx.subjects,
                    &local_ctx.subjects,
                    actor,
                );
                m.priority_reason = pick_text(
                    base_ctx.map(|b| b.priority_reason.as_str()),
                    &host_ctx.priority_reason,
                    &local_ctx.priority_reason,
                    actor,
                );
                m.notes = pick_text(
                    base_ctx.map(|b| b.notes.as_str()),
                    &host_ctx.notes,
                    &local_ctx.notes,
                    actor,
                );
                if !kept.is_empty() {
                    m.notes.push_str(&format!(
                        "\n\n{stamp} Campos alterados nos dois lados; sua versão prevaleceu:\n• {}",
                        kept.join("\n• ")
                    ));
                }
                Ok(IntranetMutation::SaveWorkContext {
                    document_id,
                    value: m,
                    expected_version: Some(ver),
                })
            }
            IntranetMutation::SaveSaiopAttendance {
                attendance: local_att,
                ..
            } => {
                let ver = self.item_version("saiop", local_att.id)?.version;
                let host_att = self
                    .list_saiop_attendances()?
                    .into_iter()
                    .find(|a| a.id == local_att.id);
                let base_att = match base {
                    Some(IntranetMutation::SaveSaiopAttendance { attendance, .. }) => {
                        Some(attendance)
                    }
                    _ => None,
                };
                let merged_att = if let Some(ha) = host_att {
                    let mut m = ha.clone();
                    let mut kept = Vec::new();
                    macro_rules! scalar {
                        ($field:ident, $label:expr, $show:expr) => {{
                            let (value, both) =
                                pick(base_att.map(|b| &b.$field), &ha.$field, &local_att.$field);
                            if both {
                                kept.push(format!(
                                    "{}: no computador principal estava \"{}\"",
                                    $label,
                                    $show(&ha.$field)
                                ));
                            }
                            m.$field = value;
                        }};
                    }
                    let plain = |v: &String| v.clone();
                    let flag = |v: &bool| {
                        if *v {
                            "sim".to_owned()
                        } else {
                            "não".to_owned()
                        }
                    };
                    scalar!(reference_raw, "Referência", plain);
                    scalar!(subject, "Assunto", plain);
                    scalar!(entry_date, "Entrada", |v: &String| crate::labels::date(v));
                    scalar!(assignee, "Responsável", plain);
                    scalar!(received_from, "Recebido de", plain);
                    scalar!(uas_return, "Retorno para UAS", |v: &String| {
                        crate::saiop::tri_state_label(v).to_owned()
                    });
                    scalar!(due_date, "Prazo", |v: &String| crate::labels::date(v));
                    scalar!(due_kind, "Tipo de prazo", |v: &String| {
                        crate::saiop::due_kind_label(v).to_owned()
                    });
                    scalar!(status, "Situação", |v: &String| {
                        crate::saiop::status_label(v).to_owned()
                    });
                    scalar!(priority, "Prioridade", |v: &String| {
                        crate::saiop::priority_label(v).to_owned()
                    });
                    scalar!(priority_reason, "Motivo da prioridade", plain);
                    scalar!(signed_status, "Assinado", |v: &String| {
                        crate::saiop::tri_state_label(v).to_owned()
                    });
                    scalar!(exit_date, "Data de saída", |v: &String| {
                        crate::labels::date(v)
                    });
                    scalar!(planned_doc_type, "Entrega prevista", plain);
                    scalar!(sent_to, "Enviado para", plain);
                    scalar!(outcome, "Resultado da etapa", |v: &String| {
                        crate::saiop::outcome_label(v).to_owned()
                    });
                    scalar!(scheduled, "Agendado", flag);
                    scalar!(sensitive, "Documento sensível", flag);
                    scalar!(attachment_relation, "Apensado / juntado", plain);
                    m.reference_norm = crate::saiop::normalize_reference(&m.reference_raw);
                    m.observation = pick_text(
                        base_att.map(|b| b.observation.as_str()),
                        &ha.observation,
                        &local_att.observation,
                        actor,
                    );
                    for tag in &local_att.tags {
                        if !m.tags.contains(tag) {
                            m.tags.push(tag.clone());
                        }
                    }
                    for tid in &local_att.task_ids {
                        if !m.task_ids.contains(tid) {
                            m.task_ids.push(*tid);
                        }
                    }
                    for flag in &local_att.review_flags {
                        if !m.review_flags.contains(flag) {
                            m.review_flags.push(flag.clone());
                        }
                    }
                    for ev in &local_att.events {
                        if !m.events.iter().any(|e| {
                            e.when == ev.when && e.kind == ev.kind && e.detail == ev.detail
                        }) {
                            m.events.push(ev.clone());
                        }
                    }
                    m.events.sort_by(|a, b| a.when.cmp(&b.when));
                    if m.status != ha.status {
                        m.stage_changed_at = local_att.stage_changed_at.clone();
                        m.closed_at = local_att.closed_at.clone();
                    }
                    if !kept.is_empty() {
                        m.events.push(crate::saiop::SaiopEvent {
                            when: now_iso(),
                            actor: actor.to_owned(),
                            kind: "mesclagem".into(),
                            detail: format!(
                                "Campos alterados nos dois lados; a versão de {actor} prevaleceu. {}",
                                kept.join("; ")
                            ),
                        });
                    }
                    m
                } else {
                    local_att
                };
                Ok(IntranetMutation::SaveSaiopAttendance {
                    attendance: merged_att,
                    expected_version: Some(ver),
                })
            }
            IntranetMutation::SaveResource {
                resource: local, ..
            } => {
                let ver = self.uid_version("resource", &local.uid);
                let host = self
                    .list_resources()?
                    .into_iter()
                    .find(|r| r.uid == local.uid);
                let base_item = match base {
                    Some(IntranetMutation::SaveResource { resource, .. }) => Some(resource),
                    _ => None,
                };
                let merged = if let Some(h) = host {
                    let mut m = h.clone();
                    let mut kept = Vec::new();
                    macro_rules! scalar {
                        ($field:ident, $label:expr, $show:expr) => {{
                            let (value, both) =
                                pick(base_item.map(|b| &b.$field), &h.$field, &local.$field);
                            if both {
                                kept.push(format!(
                                    "{}: no computador principal estava \"{}\"",
                                    $label,
                                    $show(&h.$field)
                                ));
                            }
                            m.$field = value;
                        }};
                    }
                    let plain = |v: &String| v.clone();
                    scalar!(name, "Nome", plain);
                    // The hidden kind is never merged: the local value stays.
                    m.kind = local.kind.clone();
                    scalar!(quantity, "Quantidade", |v: &u32| v.to_string());
                    scalar!(location, "Onde fica", plain);
                    scalar!(identification, "Identificação", plain);
                    scalar!(
                        status,
                        "Situação",
                        |v: &crate::resources::ResourceStatus| { v.label().to_owned() }
                    );
                    m.notes = pick_text(
                        base_item.map(|b| b.notes.as_str()),
                        &h.notes,
                        &local.notes,
                        actor,
                    );
                    if !kept.is_empty() {
                        m.notes.push_str(&format!(
                            "\n\n{stamp} Campos alterados nos dois lados; sua versão prevaleceu:\n• {}",
                            kept.join("\n• ")
                        ));
                    }
                    m
                } else {
                    local
                };
                Ok(IntranetMutation::SaveResource {
                    resource: merged,
                    expected_version: ver,
                })
            }
            IntranetMutation::SaveCategory {
                category: local, ..
            } => {
                let ver = self.uid_version("category", &local.uid);
                let host = self
                    .list_categories()?
                    .into_iter()
                    .find(|c| c.uid == local.uid);
                let base_item = match base {
                    Some(IntranetMutation::SaveCategory { category, .. }) => Some(category),
                    _ => None,
                };
                let merged = if let Some(h) = host {
                    let mut m = h.clone();
                    // The local side prevails where both changed a field.
                    m.name = pick(base_item.map(|b| &b.name), &h.name, &local.name).0;
                    m.color = pick(base_item.map(|b| &b.color), &h.color, &local.color).0;
                    m.archived =
                        pick(base_item.map(|b| &b.archived), &h.archived, &local.archived).0;
                    m
                } else {
                    local
                };
                Ok(IntranetMutation::SaveCategory {
                    category: merged,
                    expected_version: ver,
                })
            }
            IntranetMutation::SaveProject { project: local, .. } => {
                let ver = self.uid_version("project", &local.uid);
                let host = self
                    .list_projects()?
                    .into_iter()
                    .find(|p| p.uid == local.uid);
                let base_item = match base {
                    Some(IntranetMutation::SaveProject { project, .. }) => Some(project),
                    _ => None,
                };
                let merged = if let Some(h) = host {
                    let mut m = h.clone();
                    // The local side prevails where both changed a field.
                    m.name = pick(base_item.map(|b| &b.name), &h.name, &local.name).0;
                    m.assignee =
                        pick(base_item.map(|b| &b.assignee), &h.assignee, &local.assignee).0;
                    m.status = pick(base_item.map(|b| &b.status), &h.status, &local.status).0;
                    m.start_date = pick(
                        base_item.map(|b| &b.start_date),
                        &h.start_date,
                        &local.start_date,
                    )
                    .0;
                    m.target_date = pick(
                        base_item.map(|b| &b.target_date),
                        &h.target_date,
                        &local.target_date,
                    )
                    .0;
                    m.objective = pick_text(
                        base_item.map(|b| b.objective.as_str()),
                        &h.objective,
                        &local.objective,
                        actor,
                    );
                    // Two sides may each have picked a valid date that
                    // together are not: the target never precedes the start.
                    if !m.start_date.is_empty()
                        && !m.target_date.is_empty()
                        && m.target_date < m.start_date
                    {
                        m.start_date = local.start_date.clone();
                        m.target_date = local.target_date.clone();
                    }
                    m
                } else {
                    local
                };
                Ok(IntranetMutation::SaveProject {
                    project: merged,
                    expected_version: ver,
                })
            }
            IntranetMutation::SaveResourceUse { item: local, .. } => {
                let ver = self.uid_version("resource_use", &local.uid);
                let host = self
                    .list_resource_uses()?
                    .into_iter()
                    .find(|u| u.uid == local.uid);
                let base_item = match base {
                    Some(IntranetMutation::SaveResourceUse { item, .. }) => Some(item),
                    _ => None,
                };
                let merged = if let Some(h) = host {
                    let mut m = h.clone();
                    let mut kept = Vec::new();
                    macro_rules! scalar {
                        ($field:ident, $label:expr, $show:expr) => {{
                            let (value, both) =
                                pick(base_item.map(|b| &b.$field), &h.$field, &local.$field);
                            if both {
                                kept.push(format!(
                                    "{}: no computador principal estava \"{}\"",
                                    $label,
                                    $show(&h.$field)
                                ));
                            }
                            m.$field = value;
                        }};
                    }
                    let plain = |v: &String| v.clone();
                    scalar!(resource_uid, "Recurso", |v: &String| self.resource_name(v));
                    scalar!(quantity, "Quantidade", |v: &u32| v.to_string());
                    scalar!(who, "Quem", plain);
                    scalar!(sector, "Setor", plain);
                    scalar!(status, "Situação", |v: &crate::resources::UseStatus| {
                        v.label().to_owned()
                    });
                    scalar!(returned_at, "Devolvido em", |v: &Option<String>| {
                        v.as_deref()
                            .map(crate::resources::moment_label)
                            .unwrap_or_default()
                    });
                    // The start and the end go together: one side's start
                    // with the other's end could end before it begins.
                    let host_span = (h.start.clone(), h.end.clone());
                    let local_span = (local.start.clone(), local.end.clone());
                    let base_span = base_item.map(|b| (b.start.clone(), b.end.clone()));
                    let (span, both) = pick(base_span.as_ref(), &host_span, &local_span);
                    if both {
                        kept.push(format!(
                            "Horário: no computador principal estava \"{} a {}\"",
                            crate::resources::moment_label(&host_span.0),
                            crate::resources::moment_label(&host_span.1)
                        ));
                    }
                    (m.start, m.end) = span;
                    m.document_id = pick(
                        base_item.map(|b| &b.document_id),
                        &h.document_id,
                        &local.document_id,
                    )
                    .0;
                    m.saiop_id =
                        pick(base_item.map(|b| &b.saiop_id), &h.saiop_id, &local.saiop_id).0;
                    m.task_id = pick(base_item.map(|b| &b.task_id), &h.task_id, &local.task_id).0;
                    m.purpose = pick_text(
                        base_item.map(|b| b.purpose.as_str()),
                        &h.purpose,
                        &local.purpose,
                        actor,
                    );
                    m.notes = pick_text(
                        base_item.map(|b| b.notes.as_str()),
                        &h.notes,
                        &local.notes,
                        actor,
                    );
                    if m.status != crate::resources::UseStatus::Returned {
                        m.returned_at = None;
                    } else if m.returned_at.is_none() {
                        m.returned_at = local
                            .returned_at
                            .clone()
                            .or_else(|| h.returned_at.clone())
                            .or_else(|| Some(crate::resources::now_moment()));
                    }
                    // A return before the start cannot be saved: when the two
                    // sides' times and return do not fit, everything about the
                    // time comes from the side that gave it back.
                    if m.status == crate::resources::UseStatus::Returned
                        && m.returned_at
                            .as_deref()
                            .is_some_and(|at| at < m.start.as_str())
                    {
                        let side = if local.status == crate::resources::UseStatus::Returned {
                            &local
                        } else {
                            &h
                        };
                        m.start = side.start.clone();
                        m.end = side.end.clone();
                        m.returned_at = side.returned_at.clone();
                        m.status = side.status;
                        kept.push(
                            "Horário e devolução: os dois lados não combinavam; ficaram os do lado que registrou a devolução"
                                .to_owned(),
                        );
                    }
                    if !kept.is_empty() {
                        m.notes.push_str(&format!(
                            "\n\n{stamp} Campos alterados nos dois lados; sua versão prevaleceu:\n• {}",
                            kept.join("\n• ")
                        ));
                    }
                    m
                } else {
                    local
                };
                Ok(IntranetMutation::SaveResourceUse {
                    item: merged,
                    expected_version: ver,
                })
            }
            other => self.rebase_mutation_to_current(other),
        }
    }

    /// The name of a resource, or a plain word when it is not here.
    fn resource_name(&self, uid: &str) -> String {
        self.list_resources()
            .ok()
            .and_then(|all| all.into_iter().find(|r| r.uid == uid))
            .map(|r| r.name)
            .unwrap_or_else(|| "(recurso que não existe mais)".to_owned())
    }

    /// The fields in which the host (as mirrored locally after the last sync)
    /// and the offline edit disagree, for the person to compare before deciding.
    pub fn conflict_differences(&self, conflict: &SyncConflict) -> Vec<FieldDiff> {
        fn diff(
            host: Vec<(&'static str, String)>,
            local: Vec<(&'static str, String)>,
            base: Option<Vec<(&'static str, String)>>,
        ) -> Vec<FieldDiff> {
            host.into_iter()
                .zip(local)
                .enumerate()
                .filter(|(_, ((_, h), (_, l)))| h != l)
                .map(|(index, ((label, h), (_, l)))| FieldDiff {
                    label: label.to_owned(),
                    host: h,
                    local: l,
                    base: base
                        .as_ref()
                        .and_then(|b| b.get(index).map(|(_, v)| v.clone())),
                })
                .collect()
        }
        match &conflict.mutation {
            IntranetMutation::SaveNote {
                document_id, note, ..
            } => {
                let host = self
                    .load_document(*document_id)
                    .map(|d| d.note)
                    .unwrap_or_default();
                let base = match &conflict.base {
                    Some(IntranetMutation::SaveNote { note, .. }) => Some(note.clone()),
                    _ => None,
                };
                if host == *note {
                    vec![]
                } else {
                    vec![FieldDiff {
                        label: "Notas do documento".into(),
                        host,
                        local: note.clone(),
                        base,
                    }]
                }
            }
            IntranetMutation::SaveTask { task, .. } => {
                let cats = self.list_categories().unwrap_or_default();
                let projects = self.list_projects().unwrap_or_default();
                let Some(host) = self
                    .list_tasks()
                    .ok()
                    .and_then(|t| t.into_iter().find(|h| h.id == task.id))
                else {
                    return vec![];
                };
                let base = match &conflict.base {
                    Some(IntranetMutation::SaveTask { task, .. }) => {
                        Some(task_fields(task, &cats, &projects))
                    }
                    _ => None,
                };
                diff(
                    task_fields(&host, &cats, &projects),
                    task_fields(task, &cats, &projects),
                    base,
                )
            }
            IntranetMutation::SaveWorkContext {
                document_id, value, ..
            } => {
                let cats = self.list_categories().unwrap_or_default();
                let host = self.load_work_context(*document_id).unwrap_or_default();
                let base = match &conflict.base {
                    Some(IntranetMutation::SaveWorkContext { value, .. }) => {
                        Some(context_fields(value, &cats))
                    }
                    _ => None,
                };
                diff(
                    context_fields(&host, &cats),
                    context_fields(value, &cats),
                    base,
                )
            }
            IntranetMutation::SaveSaiopAttendance { attendance, .. } => {
                let Some(host) = self
                    .list_saiop_attendances()
                    .ok()
                    .and_then(|a| a.into_iter().find(|h| h.id == attendance.id))
                else {
                    return vec![];
                };
                let base = match &conflict.base {
                    Some(IntranetMutation::SaveSaiopAttendance { attendance, .. }) => {
                        Some(saiop_fields(attendance))
                    }
                    _ => None,
                };
                diff(saiop_fields(&host), saiop_fields(attendance), base)
            }
            IntranetMutation::SaveResource { resource, .. } => {
                let Some(host) = self
                    .list_resources()
                    .ok()
                    .and_then(|all| all.into_iter().find(|h| h.uid == resource.uid))
                else {
                    return vec![];
                };
                let base = match &conflict.base {
                    Some(IntranetMutation::SaveResource { resource, .. }) => {
                        Some(resource_fields(resource))
                    }
                    _ => None,
                };
                diff(resource_fields(&host), resource_fields(resource), base)
            }
            IntranetMutation::SaveCategory { category, .. } => {
                let Some(host) = self
                    .list_categories()
                    .ok()
                    .and_then(|all| all.into_iter().find(|h| h.uid == category.uid))
                else {
                    return vec![];
                };
                let base = match &conflict.base {
                    Some(IntranetMutation::SaveCategory { category, .. }) => {
                        Some(category_fields(category))
                    }
                    _ => None,
                };
                diff(category_fields(&host), category_fields(category), base)
            }
            IntranetMutation::SaveProject { project, .. } => {
                let Some(host) = self
                    .list_projects()
                    .ok()
                    .and_then(|all| all.into_iter().find(|h| h.uid == project.uid))
                else {
                    return vec![];
                };
                let base = match &conflict.base {
                    Some(IntranetMutation::SaveProject { project, .. }) => {
                        Some(project_fields(project))
                    }
                    _ => None,
                };
                diff(project_fields(&host), project_fields(project), base)
            }
            IntranetMutation::SaveResourceUse { item, .. } => {
                let Some(host) = self
                    .list_resource_uses()
                    .ok()
                    .and_then(|all| all.into_iter().find(|h| h.uid == item.uid))
                else {
                    return vec![];
                };
                let base = match &conflict.base {
                    Some(IntranetMutation::SaveResourceUse { item, .. }) => {
                        Some(self.resource_use_fields(item))
                    }
                    _ => None,
                };
                diff(
                    self.resource_use_fields(&host),
                    self.resource_use_fields(item),
                    base,
                )
            }
            _ => vec![],
        }
    }

    /// The fields of a use as a card shows them.
    fn resource_use_fields(
        &self,
        u: &crate::resources::ResourceUse,
    ) -> Vec<(&'static str, String)> {
        let at = crate::resources::moment_label;
        vec![
            ("Recurso", self.resource_name(&u.resource_uid)),
            ("Quantidade", u.quantity.to_string()),
            ("Quem", u.who.clone()),
            ("Setor", u.sector.clone()),
            ("Finalidade", u.purpose.clone()),
            ("Início", at(&u.start)),
            ("Fim previsto", at(&u.end)),
            (
                "Devolvido em",
                u.returned_at.as_deref().map(at).unwrap_or_default(),
            ),
            ("Situação", u.status.label().to_owned()),
            ("Observações", u.notes.clone()),
        ]
    }
}

/// Where an editing conflict came from, read from how it was recorded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConflictOrigin {
    /// A change that came in another folder's copy ("[da pasta …]").
    Folder,
    /// A change made on this computer: refused when it was sent, or found
    /// again in this computer's own last written copy ("[deste computador]").
    ThisComputer,
}

impl ConflictOrigin {
    pub fn of(item_label: &str) -> Self {
        if item_label.starts_with("[da pasta ") {
            Self::Folder
        } else {
            Self::ThisComputer
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockKind {
    /// The target is in the Lixeira: the library refuses changes to it.
    Trashed,
    /// The target is no longer in the library.
    Missing,
    /// A restoration whose document is still in the Lixeira: it would fail
    /// until the document is restored first.
    ParentTrashed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockedItem {
    Document,
    Task,
}

/// Why neither "Combinar" nor "Usar só a minha versão" can work.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConflictBlock {
    pub kind: BlockKind,
    pub item: BlockedItem,
    /// "ORG-… — título" of the document, the title of the task (may be empty).
    pub name: String,
    /// When it went to the Lixeira (RFC 3339).
    pub deleted_at: Option<String>,
}

impl ConflictBlock {
    /// The Lixeira is where the person can fix it.
    pub fn can_open_trash(&self) -> bool {
        matches!(self.kind, BlockKind::Trashed | BlockKind::ParentTrashed)
    }
}

/// What an editing conflict is about, in the person's words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConflictInfo {
    /// The id of the conflict this describes.
    pub id: i64,
    /// "Tarefa: Triar documento", "Nota do documento", …
    pub title: String,
    /// Conflicts with the same key are a series: same kind of change, same
    /// item, same origin and same device, so the last one is the final state.
    pub group_key: Option<String>,
    /// The item alone ("task:14"): conflicts about it that are not a series
    /// are shown next to each other, never merged into one.
    pub item_key: Option<String>,
    /// When the conflict was recorded (RFC 3339): the order inside a series.
    pub created_at: String,
    /// "Documento: ORG-… — título", "Tarefa sem documento" or empty.
    pub document_line: String,
    /// "desta tarefa", "desta nota"… for sentences.
    pub noun: &'static str,
    pub origin: ConflictOrigin,
    pub block: Option<ConflictBlock>,
    /// The library holds the same thing the change carries, field by field
    /// and in everything else the change carries: nothing to choose.
    pub equal: bool,
    /// A translation of numbers is pending: nothing about the item can be
    /// looked up or decided until the next synchronization finishes.
    pub waiting_sync: bool,
    /// The library could not be read to check the item: no shortcut offered.
    pub unchecked: bool,
    /// The edit of a manual record that cannot be applied again with
    /// certainty (the record it was written against cannot be found by
    /// identity): only copying its text and dismissing the card are offered.
    pub reapply_unsafe: bool,
}

/// What a mutation touches, before looking anything up in the library.
struct ConflictSubject {
    title: String,
    key: Option<String>,
    noun: &'static str,
    /// Documents shown in the "Documento:" line (and checked).
    docs: Vec<i64>,
    /// Documents only checked (where a relink is going).
    also_docs: Vec<i64>,
    task: Option<i64>,
    /// A task: with no document it says "Tarefa sem documento".
    taskish: bool,
    /// Trashing/restoring/purging: a target in the Lixeira is expected.
    lenient: bool,
    /// Restoring a task: its document must not be in the Lixeira.
    restore_under_document: bool,
}

/// `dd/mm/aaaa` of an RFC 3339 instant, in local time.
fn day_of(text: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(text)
        .map(|date| {
            date.with_timezone(&chrono::Local)
                .format("%d/%m/%Y")
                .to_string()
        })
        .unwrap_or_else(|_| text.to_owned())
}

/// The sentence shown on a card whose target is in the Lixeira or gone.
pub fn block_note(block: &ConflictBlock, noun: &str) -> String {
    let named = |text: &str| {
        if text.is_empty() {
            String::new()
        } else {
            format!(" ({text})")
        }
    };
    match (block.kind, block.item) {
        (BlockKind::Trashed, BlockedItem::Document) => format!(
            "O documento {noun} está na Lixeira{}{}. Para manter esta alteração, restaure o documento em Ajustes ▸ Lixeira e volte aqui. Para apenas encerrar este aviso, use Dispensar o aviso.",
            named(&block.name),
            block
                .deleted_at
                .as_deref()
                .map(|at| format!(", excluído em {}", day_of(at)))
                .unwrap_or_default()
        ),
        (BlockKind::Trashed, BlockedItem::Task) => format!(
            "Esta tarefa está na Lixeira{}{}. Para manter esta alteração, restaure a tarefa em Ajustes ▸ Lixeira e volte aqui. Para apenas encerrar este aviso, use Dispensar o aviso.",
            named(&block.name),
            block
                .deleted_at
                .as_deref()
                .map(|at| format!(", excluída em {}", day_of(at)))
                .unwrap_or_default()
        ),
        (BlockKind::Missing, BlockedItem::Document) => format!(
            "O documento {noun} não existe mais no acervo, então a alteração não pode ser aplicada. Para encerrar este aviso, use Dispensar o aviso."
        ),
        (BlockKind::Missing, BlockedItem::Task) => {
            "Esta tarefa não existe mais no acervo, então a alteração não pode ser aplicada. Para encerrar este aviso, use Dispensar o aviso."
                .to_owned()
        }
        (BlockKind::ParentTrashed, _) => format!(
            "O documento {noun}{}{} também está na Lixeira, então esta restauração não pode ser feita agora. Restaure primeiro o documento em Ajustes ▸ Lixeira e volte aqui. Para apenas encerrar este aviso, use Dispensar o aviso.",
            named(&block.name),
            block
                .deleted_at
                .as_deref()
                .map(|at| format!(", excluído em {}", day_of(at)))
                .unwrap_or_default()
        ),
    }
}

/// The words of a conflict card: they name the other side as it really is.
#[derive(Clone, Copy, Debug)]
pub struct ConflictWords {
    shared: bool,
    foreign: bool,
}

impl ConflictWords {
    pub fn new(mode: IntranetMode, origin: ConflictOrigin) -> Self {
        let shared = mode == IntranetMode::SharedFolder;
        Self {
            shared,
            foreign: shared && origin == ConflictOrigin::Folder,
        }
    }
    /// The sentence under the heading of the card.
    pub fn intro(mode: IntranetMode, count: usize) -> String {
        let counted = plural(count, "conflito de edição", "conflitos de edição");
        if mode == IntranetMode::SharedFolder {
            format!("{counted}: o mesmo item foi alterado em dois aparelhos e o Ponte não conseguiu juntar as alterações sozinho.")
        } else {
            format!("{counted}: você alterou o item sem conexão e ele também foi alterado no computador principal.")
        }
    }
    pub fn other_column(&self) -> &'static str {
        if self.shared {
            "Na pasta compartilhada"
        } else {
            "No computador principal"
        }
    }
    /// "Alterado" column of a field: the raw words say "computador
    /// principal" and "você".
    pub fn changed_by(&self, raw: &str) -> String {
        match raw {
            "só no computador principal" if self.shared => "só na pasta".to_owned(),
            "só por você" if self.foreign => "só pelo outro aparelho".to_owned(),
            other => other.to_owned(),
        }
    }
    pub fn mine_column(&self) -> &'static str {
        if self.foreign {
            "Versão do outro aparelho"
        } else {
            "Sua versão"
        }
    }
    pub fn keep_mine_button(&self) -> &'static str {
        if self.foreign {
            "Usar só a versão do outro aparelho…"
        } else {
            "Usar só a minha versão…"
        }
    }
    pub fn keep_other_button(&self) -> &'static str {
        if self.shared {
            "Usar só a versão da pasta…"
        } else {
            "Usar só a do computador principal…"
        }
    }
    fn mine(&self) -> &'static str {
        if self.foreign {
            "a versão do outro aparelho"
        } else {
            "a sua versão"
        }
    }
    pub fn merge_hover(&self) -> String {
        format!(
            "Cada campo fica com o lado que o alterou. Textos alterados dos dois lados são juntados; nos demais campos alterados dos dois lados, {} prevalece e o valor {} fica registrado no próprio item.",
            self.mine(),
            if self.shared { "da pasta" } else { "do computador principal" }
        )
    }
    pub fn keep_mine_hover(&self) -> String {
        format!(
            "Substitui a versão {} por {} em todos os campos.",
            if self.shared {
                "da pasta compartilhada"
            } else {
                "do computador principal"
            },
            self.mine()
        )
    }
    pub fn keep_other_hover(&self) -> &'static str {
        match (self.shared, self.foreign) {
            (false, _) => "Descarta a sua alteração feita sem conexão.",
            (true, false) => "Descarta a sua alteração e mantém o que está na pasta compartilhada.",
            (true, true) => {
                "Descarta a alteração do outro aparelho e mantém o que está na pasta compartilhada."
            }
        }
    }
    /// What the person is asked to confirm. `one_side` and `both_sides`
    /// count the fields for "Combinar".
    pub fn confirmation(
        &self,
        resolution: ConflictResolution,
        one_side: usize,
        both_sides: usize,
    ) -> String {
        let other_of = if self.shared {
            "da pasta"
        } else {
            "do computador principal"
        };
        match resolution {
            ConflictResolution::Merge if both_sides > 0 => format!(
                "Combinar: os campos alterados só de um lado ficam com esse lado ({one_side}); os alterados dos dois lados ({both_sides}) ficam com {} (textos são juntados) e o valor {other_of} é anotado no item.",
                self.mine()
            ),
            ConflictResolution::Merge => {
                "Combinar: cada campo fica com o lado que o alterou. Nenhum campo foi alterado dos dois lados.".to_owned()
            }
            ConflictResolution::KeepLocal => format!(
                "Usar só {}: o que está {} será substituído.",
                if self.foreign { "a versão do outro aparelho" } else { "a minha versão" },
                if self.shared { "na pasta compartilhada" } else { "no computador principal" }
            ),
            ConflictResolution::KeepHost => {
                if self.shared {
                    format!(
                        "Usar só a versão da pasta: {} será descartada.",
                        if self.foreign { "a alteração do outro aparelho" } else { "a sua alteração" }
                    )
                } else {
                    "Usar só a do computador principal: a sua alteração será descartada.".to_owned()
                }
            }
        }
    }
    /// The notice after a resolution went through.
    pub fn done(&self, resolution: ConflictResolution) -> &'static str {
        match resolution {
            ConflictResolution::Merge => "Conflito resolvido: as duas versões foram combinadas.",
            ConflictResolution::KeepLocal if self.foreign => {
                "Conflito resolvido: a versão do outro aparelho foi aplicada."
            }
            ConflictResolution::KeepLocal => "Conflito resolvido: a sua versão foi aplicada.",
            ConflictResolution::KeepHost if self.shared => {
                "Conflito resolvido: a versão da pasta compartilhada foi mantida."
            }
            ConflictResolution::KeepHost => {
                "Conflito resolvido: a versão do computador principal foi mantida."
            }
        }
    }
}

/// When a conflict was recorded, for ordering (RFC 3339 first).
fn recorded_order(a: &ConflictInfo, b: &ConflictInfo) -> std::cmp::Ordering {
    let parse = |text: &str| chrono::DateTime::parse_from_rfc3339(text).ok();
    match (parse(&a.created_at), parse(&b.created_at)) {
        (Some(x), Some(y)) => x.cmp(&y),
        _ => a.created_at.cmp(&b.created_at),
    }
    .then(a.id.cmp(&b.id))
}

/// Groups conflicts into series: indexes into `infos`, each series ordered
/// by when the conflicts were recorded (then by id). Only conflicts with the
/// same `group_key` (same kind of change, item, origin and device) share a
/// series; everything else stays alone. Series about the same item are
/// placed next to each other.
pub fn group_conflicts(infos: &[ConflictInfo]) -> Vec<Vec<usize>> {
    let mut groups: Vec<Vec<usize>> = Vec::new();
    for (index, info) in infos.iter().enumerate() {
        let same = info.group_key.as_ref().and_then(|key| {
            groups
                .iter()
                .position(|g| infos[g[0]].group_key.as_ref() == Some(key))
        });
        match same {
            Some(at) => groups[at].push(index),
            None => groups.push(vec![index]),
        }
    }
    for group in &mut groups {
        group.sort_by(|a, b| recorded_order(&infos[*a], &infos[*b]));
    }
    let mut placed = vec![false; groups.len()];
    let mut out = Vec::with_capacity(groups.len());
    for i in 0..groups.len() {
        if placed[i] {
            continue;
        }
        placed[i] = true;
        out.push(groups[i].clone());
        if let Some(key) = &infos[groups[i][0]].item_key {
            for j in i + 1..groups.len() {
                if !placed[j] && infos[groups[j][0]].item_key.as_ref() == Some(key) {
                    placed[j] = true;
                    out.push(groups[j].clone());
                }
            }
        }
    }
    out
}

/// What the person is told while a translation of numbers is pending.
pub fn waiting_sync_note(mode: IntranetMode) -> String {
    let with = if mode == IntranetMode::SharedFolder {
        "a pasta compartilhada"
    } else {
        "o computador principal"
    };
    format!("Sincronize primeiro: a sincronização com {with} ainda não terminou e, até lá, o Ponte não consegue identificar este item nem aplicar nenhuma escolha. Use Sincronizar agora e volte aqui.")
}

/// A sentence for the notice when resolving a conflict fails: it names the
/// item and says what to do. Unknown causes keep the original text.
pub fn explain_resolve_error(
    mode: IntranetMode,
    info: Option<&ConflictInfo>,
    error: &str,
) -> String {
    let title = info.map(|i| i.title.as_str()).unwrap_or("este item");
    let head = format!("Não foi possível resolver o conflito de “{title}”.");
    let noun = info.map(|i| i.noun).unwrap_or("desta alteração");
    if error.contains("Conflito de edição não encontrado") {
        return "Este aviso já foi resolvido (talvez em outra janela). A lista foi atualizada."
            .to_owned();
    }
    if error.contains(EDIT_CONFLICT) {
        return format!("{head} O item mudou de novo enquanto este aviso estava aberto. Confira as diferenças atualizadas e escolha de novo.");
    }
    if error.contains("ainda não terminou") {
        return if mode == IntranetMode::SharedFolder {
            format!("{head} A sincronização com a pasta compartilhada ainda não terminou. Sincronize e tente de novo.")
        } else {
            format!("{head} A sincronização com o computador principal ainda não terminou. Sincronize e tente de novo.")
        };
    }
    if error.contains(crate::resources::HORARIO_OCUPADO.trim_end()) {
        let sentence = crate::resources::strip_marker(error);
        // The sentence may carry where the change came from, in brackets.
        let sentence = sentence
            .split(" (alteração vinda de")
            .next()
            .unwrap_or(sentence)
            .trim();
        return format!("{head} {sentence} Para manter este uso, mude o horário ou a quantidade neste computador e salve de novo; para encerrar este aviso, use Dispensar o aviso.");
    }
    // A purge of the Lixeira that was not applied again, and why.
    if error.contains(crate::trash::PURGE_RESTORED) {
        return format!("{head} O item foi restaurado da Lixeira em outro aparelho e está em uso; ele não foi apagado de vez. Se ainda quiser apagá-lo, exclua-o de novo e apague-o em Ajustes ▸ Lixeira; para encerrar este aviso, use Dispensar o aviso.");
    }
    if error.contains(crate::trash::PURGE_UNDER_TRASHED) {
        return format!("{head} O item saiu da Lixeira junto com o documento ou a tarefa a que pertence, que foi para a Lixeira em outro aparelho; ele não foi apagado de vez. Para apagá-lo, apague de vez esse documento ou essa tarefa em Ajustes ▸ Lixeira; para encerrar este aviso, use Dispensar o aviso.");
    }
    if error.contains(crate::trash::PURGE_UNPROVEN) {
        return format!("{head} Não foi possível confirmar qual item da Lixeira esta alteração apagaria de vez, e nada foi apagado. Se ainda for preciso, apague o item em Ajustes ▸ Lixeira; para encerrar este aviso, use Dispensar o aviso.");
    }
    // Where the item stands, read with its negation: "não está na lixeira"
    // is the opposite of "está na lixeira", and "não existe ou está na
    // lixeira" is neither alone.
    let lower = error.to_lowercase();
    let not_in_trash =
        lower.contains("não está na lixeira") || lower.contains("não está mais na lixeira");
    let gone_or_in_trash = lower.contains("não existe ou está na lixeira");
    let in_trash = !not_in_trash && !gone_or_in_trash && lower.contains("na lixeira");
    let not_found = lower.contains("não encontrad");
    if not_in_trash {
        return format!("{head} O item desta alteração não está na Lixeira: ele foi restaurado ou já foi apagado de vez, talvez em outro aparelho. Para encerrar este aviso, use Dispensar o aviso.");
    }
    if in_trash || not_found || gone_or_in_trash {
        if let Some(block) = info.and_then(|i| i.block.as_ref()) {
            return format!("{head} {}", block_note(block, noun));
        }
        return if in_trash {
            format!("{head} O item desta alteração está na Lixeira. Restaure-o em Ajustes ▸ Lixeira e volte aqui, ou use Dispensar o aviso.")
        } else if gone_or_in_trash {
            format!("{head} O item de que esta alteração depende não existe mais ou está na Lixeira. Confira em Ajustes ▸ Lixeira e volte aqui, ou use Dispensar o aviso.")
        } else {
            format!("{head} O item desta alteração não existe mais no acervo. Para encerrar este aviso, use Dispensar o aviso.")
        };
    }
    if error.contains("A devolução não pode ser antes do início")
        || error.contains("O fim previsto precisa ser depois do início")
    {
        return format!("{head} O horário e a devolução deste uso não combinam (a devolução ficaria antes do início, ou o fim antes do começo). Abra o uso, acerte o horário e salve de novo; para encerrar este aviso, use Dispensar o aviso.");
    }
    if error.starts_with("A alteração se refere a um item criado sem conexão") {
        return format!("{head} Esta alteração depende de um item criado sem conexão que não chegou ao acervo. Ela não pode ser reaplicada: refaça-a, se ainda for necessária, e use Dispensar o aviso.");
    }
    format!("{head} Tente de novo; se continuar, use Dispensar o aviso. Detalhe: {error}")
}

/// What changed in one side's edit relative to its starting point, short:
/// "Situação: Concluída | Prazo: 12/11/2026".
fn change_summary(store: &Store, conflict: &SyncConflict) -> Option<String> {
    let cats = store.list_categories().unwrap_or_default();
    let projects = store.list_projects().unwrap_or_default();
    let (now, before) = match (&conflict.mutation, &conflict.base) {
        (
            IntranetMutation::SaveTask { task, .. },
            Some(IntranetMutation::SaveTask { task: base, .. }),
        ) => (
            task_fields(task, &cats, &projects),
            task_fields(base, &cats, &projects),
        ),
        (
            IntranetMutation::SaveWorkContext { value, .. },
            Some(IntranetMutation::SaveWorkContext { value: base, .. }),
        ) => (context_fields(value, &cats), context_fields(base, &cats)),
        (
            IntranetMutation::SaveSaiopAttendance { attendance, .. },
            Some(IntranetMutation::SaveSaiopAttendance {
                attendance: base, ..
            }),
        ) => (saiop_fields(attendance), saiop_fields(base)),
        (
            IntranetMutation::SaveResource { resource, .. },
            Some(IntranetMutation::SaveResource { resource: base, .. }),
        ) => (resource_fields(resource), resource_fields(base)),
        (
            IntranetMutation::SaveCategory { category, .. },
            Some(IntranetMutation::SaveCategory { category: base, .. }),
        ) => (category_fields(category), category_fields(base)),
        (
            IntranetMutation::SaveProject { project, .. },
            Some(IntranetMutation::SaveProject { project: base, .. }),
        ) => (project_fields(project), project_fields(base)),
        (
            IntranetMutation::SaveResourceUse { item, .. },
            Some(IntranetMutation::SaveResourceUse { item: base, .. }),
        ) => (
            store.resource_use_fields(item),
            store.resource_use_fields(base),
        ),
        _ => return None,
    };
    let short = |text: &str| -> String {
        if text.is_empty() {
            return "(vazio)".to_owned();
        }
        let mut cut: String = text.chars().take(60).collect();
        if text.chars().count() > 60 {
            cut.push('…');
        }
        cut
    };
    let parts: Vec<String> = now
        .iter()
        .zip(before.iter())
        .filter(|(n, b)| n.1 != b.1)
        .map(|(n, _)| format!("{}: {}", n.0, short(&n.1)))
        .collect();
    (!parts.is_empty()).then(|| parts.join(" | "))
}

impl Store {
    /// "Situação: Concluída" for the 1st change of a pair of conflicts,
    /// falling back to the summary recorded with the conflict.
    pub fn conflict_change_text(&self, conflict: &SyncConflict) -> String {
        change_summary(self, conflict).unwrap_or_else(|| conflict.local_summary.clone())
    }

    fn named_item(&self, kind: &str, id: i64) -> Option<String> {
        match kind {
            "document" => self.document_text(id),
            "task" => self.task_title(id),
            _ => None,
        }
    }

    fn conflict_subject(&self, mutation: &IntranetMutation) -> ConflictSubject {
        use IntranetMutation as M;
        let mut s = ConflictSubject {
            title: String::new(),
            key: None,
            noun: "desta alteração",
            docs: Vec::new(),
            also_docs: Vec::new(),
            task: None,
            taskish: false,
            lenient: false,
            restore_under_document: false,
        };
        // A task's document as the library has it now, else as the change says.
        let live_document = |id: i64, fallback: Option<i64>| -> Option<i64> {
            if matches!(self.task_state(id), Ok(crate::trash::ItemState::Missing)) {
                fallback
            } else {
                self.task_document(id)
            }
        };
        match mutation {
            M::ImportCapture { .. } | M::ImportBundle { .. } => s.title = mutation_label(mutation),
            M::SaveNote { document_id, .. } => {
                s.title = "Nota do documento".into();
                s.noun = "desta nota";
                s.docs = vec![*document_id];
                s.key = Some(format!("note:{document_id}"));
            }
            M::SaveDraft {
                document_id, kind, ..
            } => {
                s.title = format!("Minuta: {}", crate::labels::draft_kind(kind));
                s.noun = "desta minuta";
                s.docs = vec![*document_id];
                s.key = Some(format!("draft:{document_id}:{kind}"));
            }
            M::SaveAnalysis { document_id, .. } => {
                s.title = "Análise do documento".into();
                s.noun = "desta análise";
                s.docs = vec![*document_id];
            }
            M::SaveTask { task, .. } => {
                s.noun = "desta tarefa";
                s.taskish = true;
                if task.id > 0 {
                    s.title = format!("Tarefa: {}", task.title);
                    s.task = Some(task.id);
                    s.key = Some(format!("task:{}", task.id));
                    s.docs = live_document(task.id, task.document_id)
                        .into_iter()
                        .collect();
                } else {
                    s.title = format!("Nova tarefa: {}", task.title);
                    s.docs = task.document_id.into_iter().collect();
                }
            }
            M::RelinkTask {
                task_id,
                document_id,
                ..
            } => {
                s.title = match self.task_title(*task_id) {
                    Some(name) => format!("Troca de documento da tarefa: {name}"),
                    None => "Troca de documento de uma tarefa".to_owned(),
                };
                s.noun = "desta tarefa";
                s.taskish = true;
                s.task = Some(*task_id);
                s.key = Some(format!("task:{task_id}"));
                s.docs = live_document(*task_id, None).into_iter().collect();
                s.also_docs = document_id.iter().copied().collect();
            }
            M::SaveWorkContext { document_id, .. } => {
                s.title = "Contexto de trabalho do documento".into();
                s.noun = "deste contexto de trabalho";
                s.docs = vec![*document_id];
                s.key = Some(format!("context:{document_id}"));
            }
            M::SavePageText { file_id, page, .. } => {
                s.title = format!("Texto lido da página {page} de um PDF");
                s.noun = "deste texto";
                s.docs = self
                    .conn
                    .query_row(
                        "SELECT c.document_id FROM files f JOIN captures c ON c.id=f.capture_id WHERE f.id=?1",
                        [file_id],
                        |r| r.get::<_, i64>(0),
                    )
                    .optional()
                    .ok()
                    .flatten()
                    .into_iter()
                    .collect();
            }
            M::AddDocumentLink { source, target, .. } => {
                s.title = "Vínculo entre documentos".into();
                s.noun = "deste vínculo";
                s.docs = vec![*source, *target];
            }
            M::SetLinkActive { id, .. } => {
                s.title = "Situação de um vínculo entre documentos".into();
                s.noun = "deste vínculo";
                if let Ok(Some((a, b))) = self
                    .conn
                    .query_row(
                        "SELECT source_id,target_id FROM document_links WHERE id=?1",
                        [id],
                        |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
                    )
                    .optional()
                {
                    s.docs = vec![a, b];
                }
            }
            M::TrashItem { kind, id } | M::RestoreItem { kind, id } => {
                let trash = matches!(mutation, M::TrashItem { .. });
                let what = crate::labels::item_kind(kind);
                let name = self
                    .named_item(kind, *id)
                    .map(|n| format!(": {n}"))
                    .unwrap_or_default();
                s.title = if trash {
                    format!("Excluir {what}{name}")
                } else {
                    format!("Restaurar {what} da Lixeira{name}")
                };
                s.lenient = true;
                match kind.as_str() {
                    "document" => s.docs = vec![*id],
                    "task" => {
                        s.task = Some(*id);
                        s.taskish = true;
                        s.restore_under_document = !trash;
                        s.docs = live_document(*id, None).into_iter().collect();
                    }
                    _ => {}
                }
            }
            M::DeleteDocument { id } => {
                s.title = "Exclusão do documento".into();
                s.docs = vec![*id];
                s.lenient = true;
            }
            M::SaveSaiopAttendance { attendance, .. } => {
                s.noun = "deste atendimento";
                if attendance.id > 0 {
                    s.title = format!("Atendimento: {}", attendance.reference_raw);
                    s.key = Some(format!("saiop:{}", attendance.id));
                } else {
                    s.title = format!("Novo atendimento: {}", attendance.reference_raw);
                }
                s.docs = attendance.document_id.into_iter().collect();
            }
            M::ImportSaiopBatch { file_name, .. } => {
                s.title = format!("Importação da planilha {file_name}");
            }
            M::UndoSaiopBatch { .. } => s.title = "Desfazer a importação de uma planilha".into(),
            M::DeleteSaiopAttendance { id } => {
                let reference = self
                    .list_saiop_attendances()
                    .ok()
                    .and_then(|all| all.into_iter().find(|a| a.id == *id))
                    .map(|a| a.reference_raw);
                s.title = match reference {
                    Some(reference) => format!("Exclusão do atendimento: {reference}"),
                    None => "Exclusão de um atendimento".to_owned(),
                };
            }
            M::CreateTaskForSaiop { title, task, .. } => {
                s.title = format!("Tarefa do atendimento: {title}");
                s.noun = "desta tarefa";
                s.taskish = true;
                s.docs = task
                    .as_ref()
                    .and_then(|t| t.document_id)
                    .into_iter()
                    .collect();
            }
            M::AddAttachment {
                owner_kind,
                owner_id,
                name,
                ..
            } => {
                s.title = format!("Anexo: {name}");
                s.noun = "deste anexo";
                match owner_kind.as_str() {
                    "document" => s.docs = vec![*owner_id],
                    "task" => {
                        s.task = Some(*owner_id);
                        s.taskish = true;
                        s.docs = live_document(*owner_id, None).into_iter().collect();
                    }
                    _ => {}
                }
            }
            M::UpdateAttachment { .. } => s.title = "Descrição de um anexo".into(),
            M::DeleteAttachment { .. } => s.title = "Exclusão de um anexo".into(),
            M::PurgeTrash { kind, .. } => {
                s.title = format!(
                    "Apagar de vez da Lixeira: {}",
                    crate::labels::item_kind(kind)
                );
                s.lenient = true;
            }
            M::SaveTemplate { template, .. } => {
                s.title = format!("Modelo de trabalho: {}", template.name);
                s.key = Some(format!("template:{}", template.uid));
            }
            M::SetTemplateStatus { .. } => s.title = "Situação de um modelo de trabalho".into(),
            M::DeleteTemplate { .. } => s.title = "Exclusão de um modelo de trabalho".into(),
            M::SaveInstructionBlock { block, .. } => {
                s.title = format!("Instrução: {}", block.name);
                s.key = Some(format!("block:{}", block.uid));
            }
            M::SetBlockStatus { .. } => s.title = "Situação de uma instrução".into(),
            M::DeleteBlock { .. } => s.title = "Exclusão de uma instrução".into(),
            M::SaveExample { example, .. } => {
                s.title = format!("Exemplo: {}", example.title);
                s.key = Some(format!("example:{}", example.uid));
            }
            M::DeleteExample { .. } => s.title = "Exclusão de um exemplo".into(),
            M::SaveResource { resource, .. } => {
                s.title = format!("Recurso: {}", resource.name);
                s.noun = "deste recurso";
                s.key = Some(format!("resource:{}", resource.uid));
            }
            M::DeleteResource { .. } => s.title = "Exclusão de um recurso".into(),
            M::SaveCategory { category, .. } => {
                s.title = format!("Categoria: {}", category.name);
                s.noun = "desta categoria";
                s.key = Some(format!("category:{}", category.uid));
            }
            M::DeleteCategory { .. } => s.title = "Exclusão de uma categoria".into(),
            M::SaveProject { project, .. } => {
                s.title = format!("Projeto: {}", project.name);
                s.noun = "deste projeto";
                s.key = Some(format!("project:{}", project.uid));
            }
            M::DeleteProject { .. } => s.title = "Exclusão de um projeto".into(),
            M::SaveSetting { .. } => s.title = "Feriados e dias sem expediente".into(),
            M::SaveResourceUse { item, .. } => {
                s.title = format!(
                    "Uso: {} — {}",
                    self.resource_name(&item.resource_uid),
                    item.who
                );
                s.noun = "deste uso";
                s.key = Some(format!("resource_use:{}", item.uid));
            }
            M::DeleteResourceUse { .. } => s.title = "Exclusão de um uso de recurso".into(),
            M::RecordGeneration { record } => {
                s.title = "Registro de uso da IA".into();
                s.noun = "deste registro";
                s.docs = vec![record.document_id];
            }
            M::ExtractAttachmentText { .. } => s.title = "Texto lido de um anexo".into(),
            M::ReviewAttachmentText { .. } => s.title = "Texto conferido de um anexo".into(),
        }
        s
    }

    /// Read-only. A failure to read is an error: it must never look like
    /// the item being gone.
    fn conflict_block(&self, s: &ConflictSubject) -> Result<Option<ConflictBlock>> {
        use crate::trash::ItemState;
        for doc in s.docs.iter().chain(&s.also_docs) {
            match self.document_state(*doc)? {
                ItemState::Missing => {
                    return Ok(Some(ConflictBlock {
                        kind: BlockKind::Missing,
                        item: BlockedItem::Document,
                        name: String::new(),
                        deleted_at: None,
                    }))
                }
                ItemState::Trashed { deleted_at } if s.restore_under_document => {
                    return Ok(Some(ConflictBlock {
                        kind: BlockKind::ParentTrashed,
                        item: BlockedItem::Document,
                        name: self.document_text(*doc).unwrap_or_default(),
                        deleted_at: Some(deleted_at),
                    }))
                }
                ItemState::Trashed { deleted_at } if !s.lenient => {
                    return Ok(Some(ConflictBlock {
                        kind: BlockKind::Trashed,
                        item: BlockedItem::Document,
                        name: self.document_text(*doc).unwrap_or_default(),
                        deleted_at: Some(deleted_at),
                    }))
                }
                _ => {}
            }
        }
        let Some(id) = s.task else {
            return Ok(None);
        };
        Ok(match self.task_state(id)? {
            ItemState::Missing => Some(ConflictBlock {
                kind: BlockKind::Missing,
                item: BlockedItem::Task,
                name: String::new(),
                deleted_at: None,
            }),
            ItemState::Trashed { deleted_at } if !s.lenient => Some(ConflictBlock {
                kind: BlockKind::Trashed,
                item: BlockedItem::Task,
                name: self.task_title(id).unwrap_or_default(),
                deleted_at: Some(deleted_at),
            }),
            _ => None,
        })
    }

    /// True only when the library holds exactly what the change carries:
    /// the row exists, the id is a real one and everything the change
    /// carries (not only the fields shown) is equal.
    fn conflict_equal(&self, conflict: &SyncConflict) -> bool {
        fn same<T: Serialize>(a: &T, b: &T) -> bool {
            matches!((serde_json::to_value(a), serde_json::to_value(b)), (Ok(x), Ok(y)) if x == y)
        }
        match &conflict.mutation {
            IntranetMutation::SaveNote {
                document_id, note, ..
            } => self
                .load_document(*document_id)
                .map(|d| d.note == *note)
                .unwrap_or(false),
            IntranetMutation::SaveTask { task, .. } if task.id > 0 => self
                .list_tasks()
                .ok()
                .and_then(|all| all.into_iter().find(|t| t.id == task.id))
                .is_some_and(|host| same(&host, task)),
            IntranetMutation::SaveWorkContext {
                document_id, value, ..
            } => self
                .load_work_context(*document_id)
                .map(|host| host == *value)
                .unwrap_or(false),
            IntranetMutation::SaveSaiopAttendance { attendance, .. } if attendance.id > 0 => self
                .list_saiop_attendances()
                .ok()
                .and_then(|all| all.into_iter().find(|a| a.id == attendance.id))
                .is_some_and(|host| same(&host, attendance)),
            IntranetMutation::SaveResource { resource, .. } => self
                .list_resources()
                .ok()
                .and_then(|all| all.into_iter().find(|r| r.uid == resource.uid))
                .is_some_and(|host| host.same_content(resource)),
            IntranetMutation::SaveResourceUse { item, .. } => self
                .list_resource_uses()
                .ok()
                .and_then(|all| all.into_iter().find(|u| u.uid == item.uid))
                .is_some_and(|host| host.same_content(item)),
            IntranetMutation::SaveCategory { category, .. } => self
                .list_categories()
                .ok()
                .and_then(|all| all.into_iter().find(|c| c.uid == category.uid))
                .is_some_and(|host| host.same_content(category)),
            IntranetMutation::SaveProject { project, .. } => self
                .list_projects()
                .ok()
                .and_then(|all| all.into_iter().find(|p| p.uid == project.uid))
                .is_some_and(|host| host.same_content(project)),
            _ => false,
        }
    }

    /// What the conflict is about, in the person's words, looked up in the
    /// library now. Read only. While a translation of numbers is pending
    /// nothing is looked up (the numbers still mean the team's, not this
    /// library's) and no shortcut is offered.
    pub fn conflict_info(&self, conflict: &SyncConflict) -> ConflictInfo {
        let origin = ConflictOrigin::of(&conflict.item_label);
        let pending = crate::idmap::has_pending(&self.conn);
        // The text of an edit that was refused (copy it, dismiss it) does not
        // depend on the translation of numbers: it is offered at once.
        if !matches!(pending, Ok(false)) && crate::renumber::refused_manual_edit(conflict).is_none()
        {
            return ConflictInfo {
                id: conflict.id,
                title: "Alteração aguardando a sincronização".to_owned(),
                group_key: None,
                item_key: None,
                created_at: conflict.created_at.clone(),
                document_line: String::new(),
                noun: "desta alteração",
                origin,
                block: None,
                equal: false,
                waiting_sync: true,
                unchecked: false,
                reapply_unsafe: false,
            };
        }
        let mut subject = self.conflict_subject(&conflict.mutation);
        if conflict.unresolved {
            // Its numbers mean nothing in this library: nothing is looked up.
            subject.docs.clear();
            subject.also_docs.clear();
            subject.task = None;
            subject.key = None;
        }
        let document_line = match subject.docs.len() {
            0 if subject.taskish && !conflict.unresolved => "Tarefa sem documento".to_owned(),
            0 => String::new(),
            1 => format!(
                "Documento: {}",
                self.document_text(subject.docs[0])
                    .unwrap_or_else(|| "(não está mais no acervo)".to_owned())
            ),
            _ => format!(
                "Documentos: {}",
                subject
                    .docs
                    .iter()
                    .map(|id| {
                        self.document_text(*id)
                            .unwrap_or_else(|| "(não está mais no acervo)".to_owned())
                    })
                    .collect::<Vec<_>>()
                    .join("; ")
            ),
        };
        let mut unchecked = false;
        let block = if conflict.unresolved {
            None
        } else {
            match self.conflict_block(&subject) {
                Ok(block) => block,
                Err(_) => {
                    unchecked = true;
                    None
                }
            }
        };
        let equal =
            !conflict.unresolved && !unchecked && block.is_none() && self.conflict_equal(conflict);
        // A series: the same kind of change, to the same item, from the same
        // origin and device. Anything else is never treated as "the last one".
        let group_key = subject.key.as_ref().map(|key| {
            format!(
                "{key}|{:?}|{origin:?}|{}",
                std::mem::discriminant(&conflict.mutation),
                conflict.actor.trim()
            )
        });
        ConflictInfo {
            id: conflict.id,
            title: subject.title,
            group_key,
            item_key: subject.key,
            created_at: conflict.created_at.clone(),
            document_line,
            noun: subject.noun,
            origin,
            block,
            equal,
            waiting_sync: false,
            unchecked,
            reapply_unsafe: !conflict.unresolved
                && crate::renumber::is_manual_edit(&conflict.mutation)
                && self.revalidated_manual_edit(conflict).is_err(),
        }
    }

    /// The conflicts with everything the card shows, computed once per change
    /// of the library (memoized like the other lists).
    pub fn conflict_views(&self) -> Result<std::sync::Arc<Vec<ConflictView>>> {
        self.cached("conflict_views", || {
            let views = self
                .list_sync_conflicts()?
                .into_iter()
                .map(|conflict| {
                    let info = self.conflict_info(&conflict);
                    // While a translation is pending the numbers do not match
                    // this library: nothing is compared.
                    let differences = if info.waiting_sync {
                        Vec::new()
                    } else {
                        self.conflict_differences(&conflict)
                    };
                    let change_text = self.conflict_change_text(&conflict);
                    ConflictView {
                        conflict,
                        info,
                        differences,
                        change_text,
                    }
                })
                .collect();
            Ok(std::sync::Arc::new(views))
        })
    }

    /// Dismisses the earlier conflicts of a series, all or none, keeping the
    /// library as it is (what "usar só a versão da pasta / do computador
    /// principal" does to the data). Every id must still exist, belong to the
    /// same series as `last_id` and be older than it; otherwise nothing is
    /// dismissed. Returns how many were dismissed.
    pub fn dismiss_earlier_conflicts(&mut self, last_id: i64, older: &[i64]) -> Result<usize> {
        const CHANGED: &str = "A lista de conflitos mudou. Confira e tente de novo.";
        let unique: std::collections::BTreeSet<i64> = older.iter().copied().collect();
        ensure!(
            !older.is_empty() && unique.len() == older.len() && !unique.contains(&last_id),
            CHANGED
        );
        let all = self.list_sync_conflicts()?;
        let describe = |id: i64| -> Option<ConflictInfo> {
            all.iter()
                .find(|c| c.id == id)
                .map(|c| self.conflict_info(c))
        };
        let last = describe(last_id).context(CHANGED)?;
        let key = last.group_key.clone().context(CHANGED)?;
        for id in older {
            let info = describe(*id).context(CHANGED)?;
            ensure!(
                info.group_key.as_ref() == Some(&key)
                    && recorded_order(&info, &last) == std::cmp::Ordering::Less,
                CHANGED
            );
        }
        let tx = self.conn.transaction()?;
        for id in older {
            retire_conflict(&tx, *id)?;
        }
        tx.commit()?;
        Ok(older.len())
    }

    /// Development only: records conflicts the way an exchange does.
    #[cfg(any(test, feature = "shots"))]
    pub fn shots_insert_conflicts(&mut self, conflicts: &[SyncConflict]) -> Result<()> {
        self.keep_conflicts(conflicts)
    }
}

/// A conflict with what its card shows, memoized by the library.
#[derive(Clone, Debug)]
pub struct ConflictView {
    pub conflict: SyncConflict,
    pub info: ConflictInfo,
    pub differences: Vec<FieldDiff>,
    /// "Situação: Concluída": what this edit changed.
    pub change_text: String,
}

fn merge_dependencies(base: Option<&[i64]>, host: &[i64], local: &[i64]) -> Vec<i64> {
    let mut seen = std::collections::BTreeSet::new();
    let mut result: Vec<i64> = host
        .iter()
        .copied()
        .filter(|id| base.is_none_or(|b| !b.contains(id) || local.contains(id)) && seen.insert(*id))
        .collect();
    for id in local {
        if base.is_none_or(|b| !b.contains(id)) && !result.contains(id) {
            result.push(*id);
        }
    }
    result
}

fn merge_checklist(
    base: Option<&[(bool, String)]>,
    host: &[(bool, String)],
    local: &[(bool, String)],
    kept: &mut Vec<String>,
) -> Vec<(bool, String)> {
    let duplicate = |items: &[(bool, String)]| {
        let mut seen = std::collections::BTreeSet::new();
        items.iter().any(|(_, text)| !seen.insert(text))
    };
    if base.is_some_and(duplicate) || duplicate(host) || duplicate(local) {
        let (value, conflict) = pick(
            base.map(|v| v.to_vec()).as_ref(),
            &host.to_vec(),
            &local.to_vec(),
        );
        if conflict {
            kept.push("Checklist: alterado no computador principal".into());
        }
        return value;
    }
    let Some(base) = base else {
        let mut result = host.to_vec();
        for (done, text) in local {
            if let Some((current, _)) = result.iter_mut().find(|(_, t)| t == text) {
                *current |= *done;
            } else {
                result.push((*done, text.clone()));
            }
        }
        return result;
    };
    let mut result = Vec::new();
    for (_, text) in host.iter().chain(local.iter()) {
        if result.iter().any(|(_, t)| t == text) {
            continue;
        }
        let b = base.iter().find(|(_, t)| t == text).map(|(d, _)| *d);
        let h = host.iter().find(|(_, t)| t == text).map(|(d, _)| *d);
        let l = local.iter().find(|(_, t)| t == text).map(|(d, _)| *d);
        let value = if b.is_some() && (h.is_none() || l.is_none()) {
            let remaining = h.or(l);
            if remaining.is_some() && remaining != b {
                kept.push(format!(
                    "Checklist: {text} alterado no computador principal"
                ));
                remaining
            } else {
                None
            }
        } else if h == b {
            l
        } else if l == b {
            h
        } else {
            l.or(h)
        };
        if let Some(done) = value {
            result.push((done, text.clone()));
        }
    }
    result
}

/// `(value, changed_on_both_sides)` for a scalar field in a three-way merge.
fn pick<T: PartialEq + Clone>(base: Option<&T>, host: &T, local: &T) -> (T, bool) {
    if local == host {
        return (host.clone(), false);
    }
    match base {
        Some(b) if local == b => (host.clone(), false),
        Some(b) if host == b => (local.clone(), false),
        _ => (local.clone(), true),
    }
}

fn pick_text(base: Option<&str>, host: &str, local: &str, actor: &str) -> String {
    if local == host {
        return host.to_owned();
    }
    match base {
        Some(b) if local == b => host.to_owned(),
        Some(b) if host == b => local.to_owned(),
        _ => merge_text_blocks(host, local, actor),
    }
}

/// The names of the categories with these uids, joined; unknown ones are left out.
fn category_names(all: &[crate::categories::Category], uids: &[String]) -> String {
    uids.iter()
        .filter_map(|uid| all.iter().find(|c| &c.uid == uid))
        .map(|c| c.name.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

fn task_fields(
    t: &Task,
    cats: &[crate::categories::Category],
    projects: &[crate::projects::Project],
) -> Vec<(&'static str, String)> {
    vec![
        ("Título", t.title.clone()),
        ("Ação", crate::tasks::action_label(&t.action).to_owned()),
        ("Situação", crate::tasks::status_label(&t.status).to_owned()),
        (
            "Prioridade",
            crate::labels::priority(&t.priority).to_owned(),
        ),
        ("Prazo", crate::labels::date(&t.due_date)),
        ("Início planejado", t.scheduled_start.clone()),
        ("Fim planejado", t.scheduled_end.clone()),
        ("Estimativa (min)", t.estimate_minutes.to_string()),
        (
            "Tarefa pai",
            t.parent_task_id.map(|v| v.to_string()).unwrap_or_default(),
        ),
        ("Avisos (min)", format!("{:?}", t.reminder_offsets_minutes)),
        ("Origem do prazo", t.due_source.clone()),
        ("Lembrete", crate::labels::date(&t.reminder_date)),
        ("Responsável", t.assignee.clone()),
        ("Observações", t.notes.clone()),
        ("Resultado", t.outcome.clone()),
        (
            "Checklist",
            t.checklist
                .iter()
                .map(|(done, text)| format!("{} {text}", if *done { "☑" } else { "☐" }))
                .collect::<Vec<_>>()
                .join("; "),
        ),
        ("Categorias", category_names(cats, &t.categories)),
        (
            "Projeto",
            projects
                .iter()
                .find(|p| p.uid == t.project_uid)
                .map(|p| p.name.clone())
                .unwrap_or_default(),
        ),
    ]
}

fn context_fields(
    c: &WorkContext,
    cats: &[crate::categories::Category],
) -> Vec<(&'static str, String)> {
    vec![
        (
            "Finalidade",
            crate::work_context::purpose_label(&c.purpose).to_owned(),
        ),
        ("Assuntos", c.subjects.clone()),
        ("Tipo local", c.document_type.clone()),
        (
            "Prioridade",
            crate::labels::priority(&c.priority).to_owned(),
        ),
        ("Motivo da prioridade", c.priority_reason.clone()),
        ("Remetente informado", c.sender.clone()),
        ("Recebido em", crate::labels::date(&c.received_date)),
        ("Processo vinculado", c.process_number.clone()),
        ("Orientação e contexto", c.notes.clone()),
        ("Categorias", category_names(cats, &c.categories)),
    ]
}

fn saiop_fields(a: &crate::saiop::SaiopAttendance) -> Vec<(&'static str, String)> {
    let flag = |v: bool| {
        if v {
            "sim".to_owned()
        } else {
            "não".to_owned()
        }
    };
    vec![
        ("Referência", a.reference_raw.clone()),
        ("Assunto", a.subject.clone()),
        ("Entrada", crate::labels::date(&a.entry_date)),
        ("Responsável", a.assignee.clone()),
        ("Recebido de", a.received_from.clone()),
        (
            "Retorno para UAS",
            crate::saiop::tri_state_label(&a.uas_return).to_owned(),
        ),
        ("Prazo", crate::labels::date(&a.due_date)),
        (
            "Tipo de prazo",
            crate::saiop::due_kind_label(&a.due_kind).to_owned(),
        ),
        ("Situação", crate::saiop::status_label(&a.status).to_owned()),
        (
            "Prioridade",
            crate::saiop::priority_label(&a.priority).to_owned(),
        ),
        ("Motivo da prioridade", a.priority_reason.clone()),
        (
            "Assinado",
            crate::saiop::tri_state_label(&a.signed_status).to_owned(),
        ),
        ("Data de saída", crate::labels::date(&a.exit_date)),
        ("Entrega prevista", a.planned_doc_type.clone()),
        ("Enviado para", a.sent_to.clone()),
        (
            "Resultado da etapa",
            crate::saiop::outcome_label(&a.outcome).to_owned(),
        ),
        ("Agendado", flag(a.scheduled)),
        ("Documento sensível", flag(a.sensitive)),
        ("Apensado / juntado", a.attachment_relation.clone()),
        ("Observações", a.observation.clone()),
    ]
}

fn category_fields(c: &crate::categories::Category) -> Vec<(&'static str, String)> {
    vec![
        ("Nome", c.name.clone()),
        ("Cor", (u32::from(c.color) + 1).to_string()),
        (
            "Arquivada",
            if c.archived { "Sim" } else { "Não" }.to_owned(),
        ),
    ]
}

fn project_fields(p: &crate::projects::Project) -> Vec<(&'static str, String)> {
    vec![
        ("Nome", p.name.clone()),
        ("Objetivo", p.objective.clone()),
        ("Responsável", p.assignee.clone()),
        ("Situação", p.status.label().to_owned()),
        ("Início", crate::labels::date(&p.start_date)),
        ("Data-alvo", crate::labels::date(&p.target_date)),
    ]
}

fn resource_fields(r: &crate::resources::Resource) -> Vec<(&'static str, String)> {
    vec![
        ("Nome", r.name.clone()),
        ("Quantidade", r.quantity.to_string()),
        ("Onde fica", r.location.clone()),
        ("Identificação", r.identification.clone()),
        ("Situação", r.status.label().to_owned()),
        ("Observações", r.notes.clone()),
    ]
}

fn merge_text_blocks(host_text: &str, local_text: &str, actor: &str) -> String {
    let h = host_text.trim();
    let l = local_text.trim();
    if h.is_empty() {
        return l.to_owned();
    }
    if l.is_empty() || h == l || h.contains(l) {
        return h.to_owned();
    }
    if l.contains(h) {
        return l.to_owned();
    }
    format!("{h}\n\n[Mesclado da edição offline de {actor}]:\n{l}")
}

fn mutation_target_key(mutation: &IntranetMutation) -> Option<String> {
    match mutation {
        IntranetMutation::SaveNote { document_id, .. } => Some(format!("note:{document_id}")),
        IntranetMutation::SaveTask { task, .. } if task.id > 0 => Some(format!("task:{}", task.id)),
        IntranetMutation::RelinkTask { task_id, .. } => Some(format!("task:{task_id}")),
        IntranetMutation::SaveWorkContext { document_id, .. } => {
            Some(format!("work_context:{document_id}"))
        }
        IntranetMutation::SaveSaiopAttendance { attendance, .. } if attendance.id > 0 => {
            Some(format!("saiop:{}", attendance.id))
        }
        IntranetMutation::SaveResource { resource, .. } if !resource.uid.is_empty() => {
            Some(format!("resource:{}", resource.uid))
        }
        IntranetMutation::SaveResourceUse { item, .. } if !item.uid.is_empty() => {
            Some(format!("resource_use:{}", item.uid))
        }
        IntranetMutation::SaveCategory { category, .. } if !category.uid.is_empty() => {
            Some(format!("category:{}", category.uid))
        }
        IntranetMutation::DeleteCategory { uid, .. } => Some(format!("category:{uid}")),
        IntranetMutation::SaveProject { project, .. } if !project.uid.is_empty() => {
            Some(format!("project:{}", project.uid))
        }
        IntranetMutation::DeleteProject { uid, .. } => Some(format!("project:{uid}")),
        // A delete takes the place of the offline edits of the same item and
        // keeps the version the first of them saw.
        IntranetMutation::DeleteResource { uid, .. } => Some(format!("resource:{uid}")),
        IntranetMutation::DeleteResourceUse { uid, .. } => Some(format!("resource_use:{uid}")),
        _ => None,
    }
}

/// The version a queued change expects of its item (`None`: it checks
/// none, or it has no version).
fn expected_version_of(mutation: &IntranetMutation) -> Option<i64> {
    let mut copy = mutation.clone();
    expected_version_mut(&mut copy).and_then(|v| *v)
}

/// The expected version of the changes merged by item
/// ([`mutation_target_key`]), to be set.
fn expected_version_mut(mutation: &mut IntranetMutation) -> Option<&mut Option<i64>> {
    use IntranetMutation as M;
    match mutation {
        M::SaveNote {
            expected_version, ..
        }
        | M::SaveTask {
            expected_version, ..
        }
        | M::SaveWorkContext {
            expected_version, ..
        }
        | M::SaveSaiopAttendance {
            expected_version, ..
        }
        | M::SaveResource {
            expected_version, ..
        }
        | M::SaveResourceUse {
            expected_version, ..
        }
        | M::SaveCategory {
            expected_version, ..
        }
        | M::DeleteCategory {
            expected_version, ..
        }
        | M::SaveProject {
            expected_version, ..
        }
        | M::DeleteProject {
            expected_version, ..
        }
        | M::DeleteResource {
            expected_version, ..
        }
        | M::DeleteResourceUse {
            expected_version, ..
        } => Some(expected_version),
        _ => None,
    }
}

fn preserve_original_base_version(
    previous: &IntranetMutation,
    next: IntranetMutation,
) -> IntranetMutation {
    match (previous, next) {
        (
            IntranetMutation::SaveNote {
                expected_version: orig,
                ..
            },
            IntranetMutation::SaveNote {
                document_id, note, ..
            },
        ) => IntranetMutation::SaveNote {
            document_id,
            note,
            expected_version: *orig,
        },
        (
            IntranetMutation::SaveTask {
                expected_version: orig,
                no_project: first,
                ..
            },
            IntranetMutation::SaveTask {
                task, no_project, ..
            },
        ) => {
            // An explicit removal of the project that the first edit made
            // stays, unless the later one names a project.
            let no_project = (*first || no_project) && task.project_uid.is_empty();
            IntranetMutation::SaveTask {
                task,
                expected_version: *orig,
                no_project,
            }
        }
        (
            IntranetMutation::SaveWorkContext {
                expected_version: orig,
                ..
            },
            IntranetMutation::SaveWorkContext {
                document_id, value, ..
            },
        ) => IntranetMutation::SaveWorkContext {
            document_id,
            value,
            expected_version: *orig,
        },
        (
            IntranetMutation::SaveSaiopAttendance {
                expected_version: orig,
                ..
            },
            IntranetMutation::SaveSaiopAttendance { attendance, .. },
        ) => IntranetMutation::SaveSaiopAttendance {
            attendance,
            expected_version: *orig,
        },
        (
            IntranetMutation::SaveResource {
                expected_version: orig,
                ..
            },
            IntranetMutation::SaveResource { resource, .. },
        ) => IntranetMutation::SaveResource {
            resource,
            expected_version: *orig,
        },
        (
            IntranetMutation::SaveResourceUse {
                expected_version: orig,
                ..
            },
            IntranetMutation::SaveResourceUse { item, .. },
        ) => IntranetMutation::SaveResourceUse {
            item,
            expected_version: *orig,
        },
        (
            IntranetMutation::SaveCategory {
                expected_version: orig,
                ..
            },
            IntranetMutation::SaveCategory { category, .. },
        ) => IntranetMutation::SaveCategory {
            category,
            expected_version: *orig,
        },
        (
            IntranetMutation::SaveCategory {
                expected_version: orig,
                ..
            }
            | IntranetMutation::DeleteCategory {
                expected_version: orig,
                ..
            },
            IntranetMutation::DeleteCategory { uid, .. },
        ) => IntranetMutation::DeleteCategory {
            uid,
            expected_version: *orig,
        },
        (
            IntranetMutation::SaveProject {
                expected_version: orig,
                ..
            },
            IntranetMutation::SaveProject { project, .. },
        ) => IntranetMutation::SaveProject {
            project,
            expected_version: *orig,
        },
        (
            IntranetMutation::SaveProject {
                expected_version: orig,
                ..
            }
            | IntranetMutation::DeleteProject {
                expected_version: orig,
                ..
            },
            IntranetMutation::DeleteProject { uid, .. },
        ) => IntranetMutation::DeleteProject {
            uid,
            expected_version: *orig,
        },
        (
            IntranetMutation::SaveResource {
                expected_version: orig,
                ..
            }
            | IntranetMutation::DeleteResource {
                expected_version: orig,
                ..
            },
            IntranetMutation::DeleteResource { uid, .. },
        ) => IntranetMutation::DeleteResource {
            uid,
            expected_version: *orig,
        },
        (
            IntranetMutation::SaveResourceUse {
                expected_version: orig,
                ..
            }
            | IntranetMutation::DeleteResourceUse {
                expected_version: orig,
                ..
            },
            IntranetMutation::DeleteResourceUse { uid, .. },
        ) => IntranetMutation::DeleteResourceUse {
            uid,
            expected_version: *orig,
        },
        (_, other) => other,
    }
}

/// "1 alteração" / "3 alterações".
fn plural(n: usize, one: &str, many: &str) -> String {
    if n == 1 {
        format!("{n} {one}")
    } else {
        format!("{n} {many}")
    }
}

fn mutation_label(mutation: &IntranetMutation) -> String {
    match mutation {
        IntranetMutation::ImportCapture { capture } if capture.is_manual() => {
            let email = capture.metadata.get("manual_kind").map(String::as_str) == Some("email");
            match (email, capture.is_pending_manual()) {
                (true, true) => "E-mail importado".to_owned(),
                (true, false) => format!("E-mail {}", capture.document_number),
                (false, true) => "Registro manual novo".to_owned(),
                (false, false) => format!("Registro manual {}", capture.document_number),
            }
        }
        IntranetMutation::ImportCapture { capture } => {
            format!("Importação de {}", capture.document_number)
        }
        IntranetMutation::ImportBundle { capture, files } => format!(
            "Importação de {} com {}",
            capture.document_number,
            plural(files.len(), "PDF", "PDFs")
        ),
        IntranetMutation::SaveNote { document_id, .. } => {
            format!("Notas do documento #{document_id}")
        }
        IntranetMutation::SaveDraft {
            document_id, kind, ..
        } => format!("Minuta ({kind}) do documento #{document_id}"),
        IntranetMutation::SaveTemplate { template, .. } => {
            format!("Modelo de trabalho \"{}\"", template.name)
        }
        IntranetMutation::SetTemplateStatus { status, .. } => {
            format!("Modelo de trabalho: {}", status.label().to_lowercase())
        }
        IntranetMutation::DeleteTemplate { .. } => "Exclusão de modelo de trabalho".to_owned(),
        IntranetMutation::SaveInstructionBlock { block, .. } => {
            format!("Instrução \"{}\"", block.name)
        }
        IntranetMutation::SetBlockStatus { status, .. } => {
            format!("Instrução: {}", status.label().to_lowercase())
        }
        IntranetMutation::DeleteBlock { .. } => "Exclusão de instrução".to_owned(),
        IntranetMutation::SaveExample { example, .. } => {
            format!("Exemplo \"{}\"", example.title)
        }
        IntranetMutation::DeleteExample { .. } => "Exclusão de exemplo".to_owned(),
        IntranetMutation::SaveResource { resource, .. } => {
            format!("Recurso \"{}\"", resource.name)
        }
        IntranetMutation::DeleteResource { .. } => "Exclusão de recurso".to_owned(),
        IntranetMutation::SaveCategory { category, .. } => {
            format!("Categoria \"{}\"", category.name)
        }
        IntranetMutation::DeleteCategory { .. } => "Exclusão de categoria".to_owned(),
        IntranetMutation::SaveProject { project, .. } => {
            format!("Projeto \"{}\"", project.name)
        }
        IntranetMutation::DeleteProject { .. } => "Exclusão de projeto".to_owned(),
        IntranetMutation::SaveSetting { .. } => "Feriados e dias sem expediente".to_owned(),
        IntranetMutation::SaveResourceUse { item, .. } => format!(
            "Uso de recurso: {} ({} a {})",
            item.who,
            crate::resources::moment_label(&item.start),
            crate::resources::moment_label(&item.end)
        ),
        IntranetMutation::DeleteResourceUse { .. } => "Exclusão de uso de recurso".to_owned(),
        IntranetMutation::RecordGeneration { record } => {
            format!("Registro de geração do documento #{}", record.document_id)
        }
        IntranetMutation::ExtractAttachmentText { attachment_id } => {
            format!("Texto do anexo #{attachment_id}")
        }
        IntranetMutation::ReviewAttachmentText { attachment_id, .. } => {
            format!("Texto conferido do anexo #{attachment_id}")
        }
        IntranetMutation::SaveAnalysis { document_id, .. } => {
            format!("Análise do documento #{document_id}")
        }
        IntranetMutation::SaveTask { task, .. } => {
            if task.id > 0 {
                format!("Tarefa #{}: {}", task.id, task.title)
            } else {
                format!("Nova tarefa: {}", task.title)
            }
        }
        IntranetMutation::RelinkTask { task_id, .. } => {
            format!("Tarefa #{task_id}: troca de documento")
        }
        IntranetMutation::SaveWorkContext { document_id, .. } => {
            format!("Contexto do documento #{document_id}")
        }
        IntranetMutation::SavePageText { file_id, page, .. } => {
            format!("Texto lido da página {page} (arquivo #{file_id})")
        }
        IntranetMutation::AddDocumentLink { source, target, .. } => {
            format!("Vínculo entre documentos #{source} e #{target}")
        }
        IntranetMutation::SetLinkActive { id, .. } => format!("Situação do vínculo #{id}"),
        IntranetMutation::TrashItem { kind, id } => format!(
            "Mover {} #{id} para a lixeira",
            crate::labels::item_kind(kind)
        ),
        IntranetMutation::RestoreItem { kind, id } => format!(
            "Restaurar {} #{id} da lixeira",
            crate::labels::item_kind(kind)
        ),
        IntranetMutation::DeleteDocument { id } => format!("Excluir documento #{id}"),
        IntranetMutation::SaveSaiopAttendance { attendance, .. } => {
            if attendance.id > 0 {
                format!(
                    "Atendimento #{}: {}",
                    attendance.id, attendance.reference_raw
                )
            } else {
                format!("Novo atendimento: {}", attendance.reference_raw)
            }
        }
        IntranetMutation::ImportSaiopBatch { file_name, .. } => {
            format!("Importação de planilha {file_name}")
        }
        IntranetMutation::UndoSaiopBatch { batch_id } => {
            format!("Desfazer importação de planilha #{batch_id}")
        }
        IntranetMutation::DeleteSaiopAttendance { id } => {
            format!("Exclusão do atendimento #{id}")
        }
        IntranetMutation::CreateTaskForSaiop {
            attendance_id,
            title,
            ..
        } => format!("Tarefa \"{title}\" do atendimento #{attendance_id}"),
        IntranetMutation::AddAttachment {
            owner_kind,
            owner_id,
            name,
            ..
        } => format!(
            "Anexo “{name}” em {} #{owner_id}",
            crate::labels::item_kind(owner_kind)
        ),
        IntranetMutation::UpdateAttachment { id, .. } => format!("Descrição do anexo #{id}"),
        IntranetMutation::DeleteAttachment { id } => format!("Exclusão definitiva do anexo #{id}"),
        IntranetMutation::PurgeTrash { kind, id } => format!(
            "Apagado de vez da lixeira: {} #{id}",
            crate::labels::item_kind(kind)
        ),
    }
}

/// What one exchange with the folders did, for the window and the bar.
#[derive(Clone, Debug, Default)]
pub struct FolderSyncReport {
    pub changed: bool,
    pub created: bool,
    pub revision: i64,
    pub pushed: usize,
    pub merged_foreign: usize,
    pub conflicts: usize,
    pub imported_new: usize,
    pub imported_changed: usize,
    pub written_to: Vec<String>,
    pub unreachable: Vec<String>,
    pub notes: Vec<String>,
    /// Copies that carry something the exchange could not merge and that
    /// were left as they are because they could not be kept aside (or
    /// rewritten after it): whoever deletes such a copy loses that work.
    pub preserve_failed: Vec<String>,
    /// Copies that had to be rewritten and could not be (a mirror locked by
    /// the cloud client, a full disk): they stay as they were and the next
    /// exchange tries again.
    pub unwritten: Vec<String>,
    /// Copies read by this exchange whose content is not proved to be in
    /// what it published: not rewritten with the result, not equal to it and
    /// not kept aside. Whoever holds such a copy must keep it (the phone's
    /// pending copies).
    pub unsettled: Vec<String>,
    /// Manual records of this computer that the copy numbered differently
    /// (found when the copy was adopted; each is also a notice kept until
    /// the person dismisses it).
    pub renumbered: Vec<crate::renumber::RenumberNotice>,
    /// Why the folder is not moved to the shared file of format 9 yet
    /// ("Sincronize antes de atualizar o arquivo da pasta: …"): shown until
    /// an exchange promotes it.
    pub promotion_wait: Option<String>,
    /// This exchange moved the folder to the shared file of format 9.
    pub promoted: bool,
}

/// What separates the reason of a card of an old copy from what the change
/// carried (see [`old_copy_change`]).
const OLD_COPY_MARK: &str = " Para refazê-la, se ainda for preciso:
";

/// What the change of an old copy (format 8) held by a card carried, as it
/// can be redone: `None` for any other card.
pub fn old_copy_change(conflict: &SyncConflict) -> Option<&str> {
    conflict
        .reason
        .split_once(OLD_COPY_MARK)
        .map(|(_, content)| content)
}

/// What a change of an old copy carried, in words a person can redo it
/// from (never a row number of that copy, which may be another item now).
fn old_change_content(mutation: &IntranetMutation) -> String {
    use IntranetMutation as M;
    match mutation {
        M::SaveSetting { key, value, .. } if key == "holidays" => {
            format!("Feriados e dias sem expediente:
{value}")
        }
        M::SaveSetting { key, value, .. } => format!("{key}:
{value}"),
        M::SaveNote { note, .. } => format!("Nota:
{note}"),
        M::ImportCapture { capture } | M::ImportBundle { capture, .. } => format!(
            "Registro {} — {}:
{}",
            capture.document_number, capture.title, capture.text
        ),
        M::SaveTask { task, .. } if task.notes.trim().is_empty() => {
            format!("Tarefa: {}", task.title)
        }
        M::SaveTask { task, .. } => format!("Tarefa: {}
{}", task.title, task.notes),
        M::SaveDraft { kind, body, .. } => format!("Minuta ({kind}):
{body}"),
        M::AddAttachment {
            name, description, ..
        } => format!(
            "Anexo {name}: {description} (o arquivo está na cópia guardada à parte, citada no aviso da sincronização)"
        ),
        other => format!(
            "{} (o conteúdo completo está na cópia guardada à parte, citada no aviso da sincronização)",
            mutation_label(other)
        ),
    }
}

/// What `sync_with_folders` decided for an exchange, given to its second
/// half (design F2b §3.2-3.5).
struct FolderPlan {
    /// The folder is at format 9 for this device: its files of format 9 are
    /// the copies, and what is written is format 9.
    nine: bool,
    /// This library takes its first 9 of the folder: every file of format 9
    /// of every configured path must be there before anything is adopted or
    /// an old name gets its stub.
    completing: bool,
    /// The guard was demoted to a donor (format 8, or a 9 below the floor's
    /// level): it is kept aside before it is replaced, or not replaced.
    guard_demoted: bool,
    /// Files of format 8 of another lineage found at configured paths after
    /// the floor became 9 (kept aside, named, and the stub put back).
    strangers: Vec<PathBuf>,
    /// Copies of format 8 read after the floor became 9 (old writers, the
    /// guard, the phone's pending copies): changes are only taken from them.
    donors: Vec<crate::sharedfolder::Copy>,
    /// Configured paths that get (back) the stub pointing to their file of
    /// format 9 (a bare name beside them).
    stub_targets: Vec<(PathBuf, String)>,
    /// This exchange promotes the folder: (configured path, its file of
    /// format 9) for every configured path.
    promote: Option<Vec<(PathBuf, PathBuf)>>,
    /// The plain start of every file read, as read (`None`: no file).
    expected: BTreeMap<PathBuf, Option<Vec<u8>>>,
}

/// Whether a folder exchange may promote the folder to the shared file of
/// format 9: always in the product; in the tests, only those that ask
/// (`idents::hooks::PROMOTION`), so the tests of the old exchange keep
/// exchanging in format 8.
fn promotion_on() -> bool {
    #[cfg(any(test, feature = "test-support"))]
    {
        crate::idents::hooks::PROMOTION.with(|c| c.get())
    }
    #[cfg(not(any(test, feature = "test-support")))]
    {
        true
    }
}

/// What the card of a configured folder says of the file that holds its
/// library (`header`, read by [`crate::folder_health::library_header`]):
/// the pill, its tone and, for a computer joining the folder, what happens.
#[cfg(feature = "desktop")]
pub(crate) fn folder_pill(
    header: &crate::sharedfolder::Header,
    first_time: bool,
    saved_revision: i64,
) -> (&'static str, crate::widgets::Tone, Option<&'static str>) {
    use crate::widgets::Tone;
    if first_time {
        // A computer joining a file that is already there.
        (
            "Arquivo já existente",
            Tone::Info,
            Some("Este arquivo não será apagado. Na primeira sincronização, este computador recebe o acervo que está nele; se já houver documentos aqui, o Ponte pergunta antes de trocá-los."),
        )
    } else if header.revision < saved_revision {
        ("Atrás deste computador", Tone::Warn, None)
    } else {
        ("Em dia", Tone::Ok, None)
    }
}

/// The line shown while the folder waits to move to the shared file of
/// format 9.
fn promotion_wait_line(reason: &str) -> String {
    format!(
        "Sincronize antes de atualizar o arquivo da pasta: {reason}. Até lá o Ponte continua sincronizando no formato anterior."
    )
}

impl FolderSyncReport {
    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        if self.created {
            parts.push("primeira cópia criada a partir deste computador".to_owned());
        }
        if self.imported_new > 0 || self.imported_changed > 0 {
            parts.push(format!(
                "{} e {} recebidos",
                plural(self.imported_new, "item novo", "itens novos"),
                plural(self.imported_changed, "atualizado", "atualizados")
            ));
        }
        if let Some(sentence) = crate::renumber::summarize(&self.renumbered) {
            parts.push(sentence.trim_end_matches('.').to_owned());
        }
        if self.pushed > 0 {
            parts.push(format!(
                "{} deste computador {}",
                plural(self.pushed, "alteração", "alterações"),
                if self.pushed == 1 {
                    "enviada"
                } else {
                    "enviadas"
                }
            ));
        }
        if self.merged_foreign > 0 {
            parts.push(format!(
                "{} de outras pastas {}",
                plural(self.merged_foreign, "alteração", "alterações"),
                if self.merged_foreign == 1 {
                    "reunida"
                } else {
                    "reunidas"
                }
            ));
        }
        if self.conflicts > 0 {
            parts.push(format!(
                "⚠ {} para decidir",
                plural(self.conflicts, "conflito de edição", "conflitos de edição")
            ));
        }
        if !self.written_to.is_empty() {
            parts.push(format!(
                "gravado em {}",
                plural(self.written_to.len(), "pasta", "pastas")
            ));
        }
        if !self.unreachable.is_empty() {
            parts.push(format!(
                "{} fora de alcance",
                plural(self.unreachable.len(), "pasta", "pastas")
            ));
        }
        if !self.unwritten.is_empty() {
            parts.push(format!(
                "⚠ {} {}",
                plural(self.unwritten.len(), "pasta", "pastas"),
                if self.unwritten.len() == 1 {
                    "não regravada"
                } else {
                    "não regravadas"
                }
            ));
        }
        if self.promoted {
            parts.push("pasta atualizada para o formato novo do Ponte".to_owned());
        }
        let line = if parts.is_empty() {
            format!("em dia (revisão {})", self.revision)
        } else {
            format!("{} (revisão {})", parts.join(" • "), self.revision)
        };
        // Shown with every exchange until the folder moves to format 9.
        match &self.promotion_wait {
            Some(wait) => format!(
                "{line}
{wait}"
            ),
            None => line,
        }
    }
}

/// The bytes of an attachment that came from outside, checked against what
/// its row says, sealed as they are stored.
fn sealed_attachment(row: &AttachmentRow, bytes: &[u8]) -> Result<Vec<u8>> {
    ensure!(
        !bytes.is_empty() && bytes.len() <= crate::attachments::MAX_ATTACHMENT_BYTES,
        "O anexo recebido do computador principal está danificado ou é grande demais."
    );
    ensure!(
        format!("{:x}", Sha256::digest(bytes)) == row.meta.sha256,
        "O anexo recebido do computador principal está danificado. Sincronize de novo."
    );
    seal(bytes)
}

/// The same for a PDF.
fn sealed_pdf(meta: &FileMetaRow, bytes: &[u8]) -> Result<Vec<u8>> {
    ensure!(
        bytes.starts_with(b"%PDF-") && bytes.len() <= crate::files::MAX_FILE_BYTES,
        "O PDF recebido do computador principal está danificado ou é grande demais."
    );
    ensure!(
        format!("{:x}", Sha256::digest(bytes)) == meta.summary.sha256,
        "O PDF recebido do computador principal está danificado. Sincronize de novo."
    );
    seal(bytes)
}

/// PDF and attachment bytes referenced by a snapshot, from the store that
/// holds them.
pub(crate) fn collect_blobs(
    store: &Store,
    snapshot: &CabinetSnapshot,
) -> Result<crate::sharedfolder::Blobs> {
    let mut blobs = crate::sharedfolder::Blobs::default();
    for meta in &snapshot.files_meta {
        blobs
            .pdfs
            .insert(meta.id, store.pdf_bytes(meta.id, meta.capture_id)?);
    }
    for row in &snapshot.attachments {
        blobs
            .attachments
            .insert(row.id, store.attachment_bytes(row.id)?.1);
    }
    Ok(blobs)
}

/// A conflict to record, `unresolved` when the change cannot be translated.
/// The item an edit without a version of its own changes (activating or
/// deactivating a link, the description of an attachment), as its kind in
/// `item_versions` and its id, with the value the edit gives it.
fn plain_edit(mutation: &IntranetMutation) -> Option<(&'static str, i64, String)> {
    match mutation {
        IntranetMutation::SetLinkActive { id, active } => {
            Some(("document_link", *id, active.to_string()))
        }
        IntranetMutation::UpdateAttachment { id, description } => {
            Some(("attachment", *id, description.trim().to_owned()))
        }
        _ => None,
    }
}

/// What a library or a copy says of the item of a plain edit: its value now
/// (`None`: no such item).
pub(crate) trait PlainEditFrame {
    fn plain_value(&self, kind: &str, id: i64) -> Option<String>;
}

impl PlainEditFrame for Store {
    fn plain_value(&self, kind: &str, id: i64) -> Option<String> {
        match kind {
            "document_link" => self
                .conn
                .query_row("SELECT active FROM document_links WHERE id=?1", [id], |r| {
                    r.get::<_, bool>(0)
                })
                .optional()
                .ok()
                .flatten()
                .map(|active| active.to_string()),
            "attachment" => {
                let blob: Vec<u8> = self
                    .conn
                    .query_row("SELECT metadata FROM attachments WHERE id=?1", [id], |r| {
                        r.get(0)
                    })
                    .optional()
                    .ok()
                    .flatten()?;
                let meta: crate::attachments::AttachmentMeta =
                    serde_json::from_slice(&unseal(&blob).ok()?).ok()?;
                Some(meta.description.trim().to_owned())
            }
            _ => None,
        }
    }
}

impl PlainEditFrame for CabinetSnapshot {
    fn plain_value(&self, kind: &str, id: i64) -> Option<String> {
        match kind {
            "document_link" => self
                .document_links
                .iter()
                .find(|l| l.id == id)
                .map(|l| l.active.to_string()),
            "attachment" => self
                .attachments
                .iter()
                .find(|a| a.id == id)
                .map(|a| a.meta.description.trim().to_owned()),
            _ => None,
        }
    }
}

/// The slow part of a change queued here, done before its transaction took
/// the write lock (`Store::prepare_slow_part`).
enum Prepared {
    /// The text read from the file of an example, stored only while the
    /// file is still the one it was read from.
    Text(crate::extraction::AttachmentText),
    /// A record with its PDFs checked and their text read.
    Bundle(crate::files::PreparedBundle),
}

/// `refs` naming, for a numbered manual edit, the record `target` names
/// (the one the person opened) instead of the one its number names. It is
/// set even when no record holds that number here (`Refs::capture` then
/// names none): the explicit record is the proof the edit needs, and
/// without it every receiver would refuse the change as damaged. Any other
/// change keeps none (`Refs::check` requires one exactly for a numbered
/// manual edit).
fn with_target(
    mut refs: crate::idrefs::Refs,
    mutation: &IntranetMutation,
    target: Option<&crate::idrefs::ManualTarget>,
) -> crate::idrefs::Refs {
    if let Some(target) = target.filter(|_| crate::renumber::is_manual_edit(mutation)) {
        refs.manual_target = Some(target.target.clone());
    }
    refs
}

/// A change and its base in the numbers of a receiving frame, with its
/// proofs rewritten to them (`None`: taken by the legacy route).
pub(crate) type Routed = (
    IntranetMutation,
    Option<IntranetMutation>,
    Option<crate::idrefs::Refs>,
);

/// Where a queued or journaled change goes in a receiving frame (adendo
/// §3): by its proofs in `to` (the frame, and whether a `Frame` number
/// holds there, and its epoch of identities when known; none known: a
/// card); without proofs, only when `legacy`,
/// through the translation of numbers `ids` from `from` into `target`, as
/// before F3. `Err`: the reason of its card, never a number to guess.
fn route_change(
    (mutation, base): (&IntranetMutation, Option<&IntranetMutation>),
    refs: Option<&crate::idrefs::Refs>,
    legacy: bool,
    to: Option<(&dyn crate::idrefs::IdentFrame, bool)>,
    epoch: Option<&str>,
    (ids, from, target): (
        &crate::idmap::IdMap,
        &dyn crate::idmap::Frame,
        Option<&dyn crate::idmap::Frame>,
    ),
) -> std::result::Result<Routed, String> {
    match (refs, to) {
        (Some(refs), Some((frame, holds))) => refs
            .resolve(mutation, base, frame, holds, epoch)
            .map(|(mutation, base, refs)| (mutation, base, Some(refs))),
        (Some(_), None) => Err(crate::idrefs::UNPROVEN.to_owned()),
        (None, _) if !legacy => Err(crate::idrefs::DAMAGED.to_owned()),
        (None, _) => Ok((
            ids.remap(mutation, from, target)?,
            base.map(|base| ids.remap(base, from, None).unwrap_or_else(|_| base.clone())),
            None,
        )),
    }
}

/// `Err` (the reason, for the conflict card) when a plain edit (see
/// [`plain_edit`]) would overwrite a change made elsewhere since the edit
/// was written: its item no longer holds the value the edit was based on
/// (`base`, recorded when the edit was queued) and does not already hold
/// the value the edit gives. These edits carry no version, so this is the
/// only check: without a recorded base (a change queued by an older Ponte)
/// the edit is applied, as before. A value only this computer wrote since is
/// the base of its next edit, so its own edits are never refused.
pub(crate) fn plain_edit_conflict(
    mutation: &IntranetMutation,
    base: Option<&IntranetMutation>,
    frame: &dyn PlainEditFrame,
) -> Result<(), String> {
    let (Some((kind, id, value)), Some((_, _, based_on))) =
        (plain_edit(mutation), base.and_then(plain_edit))
    else {
        return Ok(());
    };
    match frame.plain_value(kind, id) {
        Some(now) if now != value && now != based_on => Err(
            "Este item foi alterado em outro computador depois da versão sobre a qual esta alteração foi feita; ela não foi aplicada para não desfazer a outra. Confira o item e refaça a alteração, se ainda for o caso.".to_owned(),
        ),
        _ => Ok(()),
    }
}

/// Whether a versioned edit replayed in a folder exchange and refused for
/// its version (`error`) gives its item exactly what the item already
/// holds there: the same note, or the same context of the document (its
/// categories). The same edit was made on another computer too (the same
/// `--import-plan` run on two computers before they synchronised), so
/// applying it would change nothing: it is taken as applied, never a card.
/// Another value, or any other refusal or change, is refused as before.
fn already_holds(store: &Store, mutation: &IntranetMutation, error: &anyhow::Error) -> bool {
    if !format!("{error:#}").contains(EDIT_CONFLICT) {
        return false;
    }
    match mutation {
        IntranetMutation::SaveNote {
            document_id, note, ..
        } => store
            .current_note_text(*document_id)
            .is_ok_and(|now| now == *note),
        IntranetMutation::SaveWorkContext {
            document_id, value, ..
        } => store
            .load_work_context(*document_id)
            .is_ok_and(|now| now == *value),
        _ => false,
    }
}

fn conflict_for(
    entry: &OutboxEntry,
    reason: &str,
    snapshot: Option<&CabinetSnapshot>,
    unresolved: bool,
    named: Named<'_>,
) -> SyncConflict {
    let mut conflict = build_sync_conflict(entry, reason, snapshot, named);
    conflict.unresolved = unresolved;
    conflict
}

/// The card of `sent` (the change in the receiver's numbers when it
/// resolved, which the summaries compare with its state; `named` says
/// which) that keeps the envelope of `original` when it carries proofs
/// (v2 §2.7, frozen rule 8): the change as it was made, its base and its
/// proofs, never the numbers it was resolved to.
fn card_of(
    original: &OutboxEntry,
    sent: &OutboxEntry,
    reason: &str,
    snapshot: Option<&CabinetSnapshot>,
    named: Named<'_>,
) -> SyncConflict {
    let mut conflict = build_sync_conflict(sent, reason, snapshot, named);
    if original.refs.is_some() {
        conflict.mutation = original.mutation.clone();
        conflict.base = original.base.clone();
        conflict.refs = original.refs.clone();
    }
    conflict
}

/// Whose numbers the change shown on a card is in, to find its item in the
/// copy the card compares it with (revisao-f3-1a-ii #3). A kind the mapper
/// does not map has the same numbers everywhere it did before: it is
/// looked up by number, as always.
#[derive(Clone, Copy)]
pub(crate) enum Named<'a> {
    /// The copy's own numbers (the change resolved into it).
    InCopy,
    /// This library's numbers (its own queue): once it is mapped, an item
    /// of a mapped kind is found by the identity it has here.
    Here(&'a rusqlite::Connection),
    /// The numbers of another copy (a change of its journal that did not
    /// resolve): by the identity the item has there, when both carry them.
    InOther(&'a CabinetSnapshot),
    /// The numbers of a library this one no longer is (replaced by the
    /// copy): they name nothing the card can be compared with.
    Gone,
}

impl Named<'_> {
    /// The number in `copy` of item `id` of ident kind `kind` of the
    /// change; `None` when it cannot be told (never another item's).
    fn find(self, copy: &CabinetSnapshot, kind: &str, id: i64) -> Option<i64> {
        if !crate::mapper::addressed(kind) {
            return Some(id);
        }
        let ident = match self {
            Named::InCopy => return Some(id),
            Named::Gone => return None,
            Named::Here(conn) => {
                if !crate::idents::is_mapped(conn).ok()? {
                    return Some(id);
                }
                crate::idents::ident_of(conn, kind, id).ok()??
            }
            Named::InOther(other) => {
                if other.idents.is_empty() || copy.idents.is_empty() {
                    return Some(id);
                }
                other
                    .idents
                    .iter()
                    .find(|r| r.0 == kind && r.1 == id)?
                    .2
                    .clone()
            }
        };
        copy.idents
            .iter()
            .find(|r| r.0 == kind && r.2 == ident)
            .map(|r| r.1)
    }
}

pub(crate) const NOT_FOUND_THERE: &str = "(registro não localizado no computador principal)";

pub(crate) fn build_sync_conflict(
    entry: &OutboxEntry,
    reason: &str,
    host_snapshot: Option<&CabinetSnapshot>,
    named: Named<'_>,
) -> SyncConflict {
    // The document of the change in the copy compared with: `Err` when it
    // cannot be told there.
    let document_there = |s: &CabinetSnapshot, id: i64| named.find(s, "document", id).ok_or(());
    let (local_summary, host_summary) = match &entry.mutation {
        IntranetMutation::SaveNote {
            document_id, note, ..
        } => {
            let host_note = host_snapshot
                .map(|s| {
                    let document_id = document_there(s, *document_id)?;
                    // The current note there, by the order of versions.
                    let ident = |id: i64| {
                        s.idents
                            .iter()
                            .find(|r| r.0 == "note" && r.1 == id)
                            .map(|r| r.2.clone())
                    };
                    Ok(s.notes
                        .iter()
                        .filter(|n| n.document_id == document_id)
                        .max_by_key(|n| {
                            (
                                crate::idents::analysis_micros(&n.created_at),
                                ident(n.id),
                                n.id,
                            )
                        }))
                })
                .map(|found| match found {
                    Ok(Some(n)) => n.note.clone(),
                    Ok(None) => "(vazia no computador principal)".into(),
                    Err(()) => NOT_FOUND_THERE.into(),
                })
                .unwrap_or_else(|| "(vazia no computador principal)".into());
            (
                format!("Nota deste computador: {}", note.trim()),
                format!("Nota no computador principal: {}", host_note.trim()),
            )
        }
        IntranetMutation::SaveTask { task, .. } => {
            let host_desc = host_snapshot
                .and_then(|s| {
                    let id = named.find(s, "task", task.id)?;
                    s.tasks.iter().find(|t| t.id == id)
                })
                .map(|t| {
                    format!(
                        "Título: '{}' | Responsável: '{}' | Situação: {} | Notas: '{}'",
                        t.title,
                        t.assignee,
                        crate::tasks::status_label(&t.status),
                        t.notes
                    )
                })
                .unwrap_or_else(|| "(não encontrada no computador principal)".into());
            let local_desc = format!(
                "Título: '{}' | Responsável: '{}' | Situação: {} | Notas: '{}'",
                task.title,
                task.assignee,
                crate::tasks::status_label(&task.status),
                task.notes
            );
            (local_desc, host_desc)
        }
        IntranetMutation::SaveWorkContext {
            document_id, value, ..
        } => {
            let host_desc = host_snapshot
                .and_then(|s| {
                    let document_id = named.find(s, "document", *document_id)?;
                    s.work_contexts.iter().find(|(id, _)| *id == document_id)
                })
                .map(|(_, c)| {
                    format!(
                        "Finalidade: '{}' | Assuntos: '{}' | Notas: '{}'",
                        c.purpose, c.subjects, c.notes
                    )
                })
                .unwrap_or_else(|| "(sem contexto no computador principal)".into());
            let local_desc = format!(
                "Finalidade: '{}' | Assuntos: '{}' | Notas: '{}'",
                value.purpose, value.subjects, value.notes
            );
            (local_desc, host_desc)
        }
        IntranetMutation::SaveSaiopAttendance { attendance, .. } => {
            let host_desc = host_snapshot
                .and_then(|s| {
                    let id = named.find(s, "saiop", attendance.id)?;
                    s.saiop_attendances.iter().find(|r| r.attendance.id == id)
                })
                .map(|r| {
                    format!(
                        "Situação: {} | Responsável: '{}' | Observação: '{}'",
                        crate::saiop::status_label(&r.attendance.status),
                        r.attendance.assignee,
                        r.attendance.observation
                    )
                })
                .unwrap_or_else(|| "(não localizado no computador principal)".into());
            let local_desc = format!(
                "Situação: {} | Responsável: '{}' | Observação: '{}'",
                crate::saiop::status_label(&attendance.status),
                attendance.assignee,
                attendance.observation
            );
            (local_desc, host_desc)
        }
        IntranetMutation::SaveResource { resource, .. } => {
            let host_desc = host_snapshot
                .and_then(|s| s.resources.resources.iter().find(|r| r.uid == resource.uid))
                .map(|r| {
                    format!(
                        "Nome: '{}' | Quantidade: {} | Situação: {}",
                        r.value.name,
                        r.value.quantity,
                        r.value.status.label()
                    )
                })
                .unwrap_or_else(|| "(não localizado no computador principal)".into());
            let local_desc = format!(
                "Nome: '{}' | Quantidade: {} | Situação: {}",
                resource.name,
                resource.quantity,
                resource.status.label()
            );
            (local_desc, host_desc)
        }
        IntranetMutation::SaveResourceUse { item, .. } => {
            let describe = |u: &crate::resources::ResourceUse| {
                format!(
                    "Quem: '{}' | Início: {} | Fim previsto: {} | Situação: {}",
                    u.who,
                    crate::resources::moment_label(&u.start),
                    crate::resources::moment_label(&u.end),
                    u.status.label()
                )
            };
            let host_desc = host_snapshot
                .and_then(|s| s.resources.uses.iter().find(|r| r.uid == item.uid))
                .map(|r| describe(&r.value))
                .unwrap_or_else(|| "(não localizado no computador principal)".into());
            (describe(item), host_desc)
        }
        _ => (
            entry.label.clone(),
            "Também alterado no computador principal".into(),
        ),
    };

    SyncConflict {
        id: 0,
        created_at: now_iso(),
        actor: entry.actor.clone(),
        item_label: entry.label.clone(),
        base: entry.base.clone(),
        local_summary,
        host_summary,
        reason: reason.to_owned(),
        mutation: entry.mutation.clone(),
        unresolved: false,
        identity: Vec::new(),
        mutation_uid: entry.uid.clone(),
        resolved_at: String::new(),
        refs: entry.refs.clone(),
    }
}

/// [`ping_host`] from a library: refused, with nothing sent, when the library
/// may not contact a main computer (see `Store::contact_allowed`).
pub fn ping_host_from(store: &Store, cfg: &IntranetConfig) -> Result<(i64, String, usize, usize)> {
    store.contact_allowed(cfg)?;
    ping_host(cfg)
}

pub fn ping_host(cfg: &IntranetConfig) -> Result<(i64, String, usize, usize)> {
    validate_host_url(&cfg.host_url)?;
    validate_token(&cfg.cabinet_token)?;
    match send_rpc(cfg, &RpcRequest::Ping)? {
        RpcResponse::Pong {
            revision,
            host_member,
            documents,
            tasks,
            ..
        } => Ok((revision, host_member, documents, tasks)),
        RpcResponse::Error { message } => bail!("{message}"),
        _ => bail!("Resposta inesperada ao verificar o computador principal."),
    }
}

fn fetch_remote_pdf(cfg: &IntranetConfig, file_id: i64, capture_id: i64) -> Result<Vec<u8>> {
    match send_rpc(
        cfg,
        &RpcRequest::FetchFileBytes {
            file_id,
            capture_id,
        },
    )? {
        RpcResponse::FileBytes { data_base64 } => STANDARD
            .decode(data_base64.trim())
            .context("O PDF recebido do computador principal está danificado."),
        RpcResponse::Error { message } => bail!("{message}"),
        _ => bail!("Resposta inesperada ao receber o PDF do computador principal."),
    }
}

fn fetch_remote_attachment(cfg: &IntranetConfig, id: i64) -> Result<Vec<u8>> {
    match send_rpc(cfg, &RpcRequest::FetchAttachmentBytes { id })? {
        RpcResponse::FileBytes { data_base64 } => STANDARD
            .decode(data_base64.trim())
            .context("O anexo recebido do computador principal está danificado."),
        RpcResponse::Error { message } => bail!("{message}"),
        _ => bail!("Resposta inesperada ao receber o anexo do computador principal."),
    }
}

fn send_rpc(cfg: &IntranetConfig, request: &RpcRequest) -> Result<RpcResponse> {
    match send_rpc_classified(cfg, request) {
        Ok(resp) => Ok(resp),
        Err(RpcError::Unreachable(msg)) | Err(RpcError::Rejected(msg)) => bail!("{msg}"),
    }
}

fn send_rpc_classified(
    cfg: &IntranetConfig,
    request: &RpcRequest,
) -> std::result::Result<RpcResponse, RpcError> {
    send_rpc_tracked(cfg, request, &mut false)
}

/// [`send_rpc_classified`] that also says, in `reached`, whether the request
/// may have got to the main computer when it fails as unreachable: a refused
/// connection cannot have, a cut answer can.
fn send_rpc_tracked(
    cfg: &IntranetConfig,
    request: &RpcRequest,
    reached: &mut bool,
) -> std::result::Result<RpcResponse, RpcError> {
    let base = validate_host_url(&cfg.host_url).map_err(|e| RpcError::Rejected(e.to_string()))?;
    validate_token(&cfg.cabinet_token).map_err(|e| RpcError::Rejected(e.to_string()))?;
    // Reject unsupported task creates first so dependent queued changes become conflicts too.
    if let RpcRequest::Mutate {
        mutation: IntranetMutation::SaveTask { .. } | IntranetMutation::CreateTaskForSaiop { .. },
        ..
    } = request
    {
        if let Ok(RpcResponse::Pong { schema_version, .. }) =
            send_rpc_classified(cfg, &RpcRequest::Ping)
        {
            if schema_version < SCHEDULE_SCHEMA {
                return Err(RpcError::Rejected(
                    "Atualize o Ponte no computador principal para sincronizar tarefas.".into(),
                ));
            }
        }
    }
    // A queued change that keeps the proposals of the AI is not sent to a
    // main computer that would drop them: it waits, as for any older host.
    if let RpcRequest::Mutate { mutation, .. } = request {
        if mutation_carries_proposals(mutation) {
            if let Ok(RpcResponse::Pong { schema_version, .. }) =
                send_rpc_classified(cfg, &RpcRequest::Ping)
            {
                if schema_version < PROPOSALS_SCHEMA {
                    return Err(RpcError::Unreachable(HOST_WITHOUT_PROPOSALS.into()));
                }
            }
        }
    }
    // The same for what carries categories.
    if let RpcRequest::Mutate { mutation, .. } = request {
        if mutation_carries_categories(mutation) {
            if let Ok(RpcResponse::Pong { schema_version, .. }) =
                send_rpc_classified(cfg, &RpcRequest::Ping)
            {
                if schema_version < CATEGORIES_SCHEMA {
                    return Err(RpcError::Unreachable(HOST_WITHOUT_CATEGORIES.into()));
                }
            }
        }
    }
    // The same for what carries projects.
    if let RpcRequest::Mutate { mutation, .. } = request {
        if mutation_carries_projects(mutation) {
            if let Ok(RpcResponse::Pong { schema_version, .. }) =
                send_rpc_classified(cfg, &RpcRequest::Ping)
            {
                if schema_version < PROJECTS_SCHEMA {
                    return Err(RpcError::Unreachable(HOST_WITHOUT_PROJECTS.into()));
                }
            }
        }
    }
    // The same for a library setting.
    if let RpcRequest::Mutate { mutation, .. } = request {
        if is_setting_mutation(mutation) {
            if let Ok(RpcResponse::Pong { schema_version, .. }) =
                send_rpc_classified(cfg, &RpcRequest::Ping)
            {
                if schema_version < SETTINGS_SCHEMA {
                    return Err(RpcError::Unreachable(HOST_WITHOUT_SETTINGS.into()));
                }
            }
        }
    }
    let endpoint = format!("{base}/api/v1/rpc");
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(25))
        .connect_timeout(Duration::from_secs(4))
        .no_proxy()
        .build()
        .map_err(|e| {
            RpcError::Unreachable(format!(
                "Não foi possível preparar a conexão com o computador principal: {e}"
            ))
        })?;
    // Every request goes in the team protocol V2 (F2b).
    let wire = match request {
        RpcRequest::V2 { .. } => request.clone(),
        other => RpcRequest::V2 {
            level: crate::sharedfolder::LEVEL,
            request: Box::new(other.clone()),
        },
    };
    let response = client
        .post(&endpoint)
        .header(
            "Authorization",
            format!("Bearer {}", cfg.cabinet_token.trim()),
        )
        .json(&wire)
        .send()
        .map_err(|e| {
            *reached = !e.is_connect();
            RpcError::Unreachable(format!(
                "Sem conexão com o computador principal em {base}: {e}"
            ))
        })?;
    let status = response.status();
    if status.is_server_error() {
        *reached = true;
        // Busy or failing for a moment (library locked, too many
        // connections), whatever the body says or even if it was cut off:
        // the change waits and is sent again later; it is not a refusal of
        // the change itself.
        return Err(RpcError::Unreachable(
            match response.json::<RpcResponse>() {
                Ok(RpcResponse::Error { message }) => message,
                _ => format!(
                    "O computador principal não conseguiu responder (código {}).",
                    status.as_u16()
                ),
            },
        ));
    }
    let rpc: RpcResponse = response.json().map_err(|e| {
        let message = format!("Resposta inválida recebida do computador principal: {e}");
        if status.is_success() {
            // The main computer accepted the request and the answer was cut
            // off or garbled: the change may be applied there, so it is not
            // a refusal; it waits and is sent again under the same identity.
            *reached = true;
            RpcError::Unreachable(message)
        } else {
            RpcError::Rejected(message)
        }
    })?;
    if let RpcResponse::Error { message } = &rpc {
        if message == HOST_TOO_OLD {
            // A main computer on an older version does not know this kind
            // of change: it waits here, queued, until that computer is
            // updated, instead of becoming a conflict and being lost.
            return Err(RpcError::Unreachable(
                "O computador principal está numa versão anterior do Ponte e ainda não reconhece esta alteração; atualize-o. A alteração continua guardada aqui.".into(),
            ));
        }
    }
    if let (RpcResponse::Error { message }, RpcRequest::Mutate { mutation, .. }) = (&rpc, request) {
        // A main computer before the recursos cannot read these changes: they
        // wait queued, as for `HOST_TOO_OLD`, instead of becoming conflicts.
        if message.starts_with(HOST_CANNOT_READ_START) && is_resource_mutation(mutation) {
            return Err(RpcError::Unreachable(HOST_WITHOUT_RESOURCES.into()));
        }
        if message.starts_with(HOST_CANNOT_READ_START) && is_category_mutation(mutation) {
            return Err(RpcError::Unreachable(HOST_WITHOUT_CATEGORIES.into()));
        }
        if message.starts_with(HOST_CANNOT_READ_START) && is_project_mutation(mutation) {
            return Err(RpcError::Unreachable(HOST_WITHOUT_PROJECTS.into()));
        }
        if message.starts_with(HOST_CANNOT_READ_START) && is_setting_mutation(mutation) {
            return Err(RpcError::Unreachable(HOST_WITHOUT_SETTINGS.into()));
        }
    }
    if let RpcResponse::Error { message } = &rpc {
        // A main computer of an older Ponte does not read the protocol V2:
        // nothing is refused, everything waits until it is updated.
        if message.starts_with(HOST_CANNOT_READ_START) {
            return Err(RpcError::Unreachable(HOST_WITHOUT_IDENTS.into()));
        }
    }
    if !status.is_success() {
        if let RpcResponse::Error { message } = rpc {
            return Err(RpcError::Rejected(message));
        }
        return Err(RpcError::Rejected(format!(
            "O computador principal recusou a operação (código {}).",
            status.as_u16()
        )));
    }
    Ok(rpc)
}

pub struct HostServer {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
    slots: Arc<Slots>,
}

/// Connections served at the same time, in all and from one computer. Each
/// has its own thread, so a slow or hostile peer only holds its own slots;
/// the library itself is used by one request at a time, and only while the
/// request is processed (never while bytes travel).
const MAX_CONNECTIONS: usize = 16;
const MAX_CONNECTIONS_PER_PEER: usize = 4;

/// Connections being served, by peer address.
#[derive(Default)]
struct Slots {
    busy: Mutex<BTreeMap<IpAddr, usize>>,
}

/// One connection being served; frees its slot when dropped.
struct Slot {
    slots: Arc<Slots>,
    peer: IpAddr,
}

impl Slots {
    fn take(slots: &Arc<Slots>, peer: IpAddr) -> Option<Slot> {
        let mut busy = slots.busy.lock().ok()?;
        let total: usize = busy.values().sum();
        let mine = busy.entry(peer).or_insert(0);
        if total >= MAX_CONNECTIONS || *mine >= MAX_CONNECTIONS_PER_PEER {
            if *mine == 0 {
                busy.remove(&peer);
            }
            return None;
        }
        *mine += 1;
        Some(Slot {
            slots: Arc::clone(slots),
            peer,
        })
    }

    fn in_use(&self) -> usize {
        self.busy.lock().map(|b| b.values().sum()).unwrap_or(0)
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        if let Ok(mut busy) = self.slots.busy.lock() {
            if let Some(count) = busy.get_mut(&self.peer) {
                *count = count.saturating_sub(1);
                if *count == 0 {
                    busy.remove(&self.peer);
                }
            }
        }
    }
}

/// Refusals being answered at the same time; beyond that a connection is
/// simply closed.
const MAX_REFUSALS: usize = 32;

/// Answers, on a short-lived thread, a connection that found no free slot:
/// "busy, try again" (HTTP 503), which the sender treats as a temporary
/// absence. The request is read first (briefly, at most 64 KiB): closing a
/// socket with unread data would reset it before the answer arrives.
fn refuse_busy(stream: TcpStream, refusals: &Arc<std::sync::atomic::AtomicUsize>) {
    if refusals.fetch_add(1, Ordering::SeqCst) >= MAX_REFUSALS {
        refusals.fetch_sub(1, Ordering::SeqCst);
        return;
    }
    let counter = Arc::clone(refusals);
    let answer = move || {
        let mut stream = stream;
        let drain = |stream: &mut TcpStream| {
            let deadline = Instant::now() + Duration::from_millis(500);
            let mut buffer = [0u8; 8192];
            let mut total = 0usize;
            while total < 64 * 1024 {
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() || stream.set_read_timeout(Some(left)).is_err() {
                    break;
                }
                match stream.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(read) => total += read,
                }
            }
        };
        if stream.set_nonblocking(false).is_ok() {
            let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
            drain(&mut stream);
            let _ = write_http_json(
                &mut stream,
                503,
                &RpcResponse::Error {
                    message: "O computador principal está atendendo muitas conexões agora; tente de novo em instantes.".into(),
                },
            );
            let _ = stream.shutdown(std::net::Shutdown::Write);
            drain(&mut stream);
        }
    };
    let spawned = std::thread::Builder::new()
        .name("ponte-intranet-busy".into())
        .spawn(move || {
            answer();
            counter.fetch_sub(1, Ordering::SeqCst);
        });
    if spawned.is_err() {
        refusals.fetch_sub(1, Ordering::SeqCst);
    }
}

impl HostServer {
    pub fn start(db_path: PathBuf, bind_addr: &str) -> Result<Self> {
        let requested = validate_bind_addr(bind_addr)?;
        let listener = TcpListener::bind(requested).with_context(|| {
            format!(
                "Não foi possível abrir a porta {requested} da rede interna. Verifique se outra janela do Ponte já está usando essa porta."
            )
        })?;
        let addr = listener.local_addr()?;
        listener.set_nonblocking(true)?;
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = Arc::clone(&stop);
        let db_lock = Arc::new(Mutex::new(db_path));
        let slots = Arc::new(Slots::default());
        let accept_slots = Arc::clone(&slots);
        let refusals = Arc::new(std::sync::atomic::AtomicUsize::new(0));

        let handle = std::thread::Builder::new()
            .name("ponte-intranet-host".into())
            .spawn(move || {
                while !stop_flag.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((stream, peer)) => {
                            if !is_allowed_peer_ip(peer.ip()) {
                                continue;
                            }
                            let Some(slot) = Slots::take(&accept_slots, peer.ip()) else {
                                refuse_busy(stream, &refusals);
                                continue;
                            };
                            let db = Arc::clone(&db_lock);
                            // If the thread cannot start, the closure (with
                            // the connection and the slot) is dropped.
                            let _ = std::thread::Builder::new()
                                .name("ponte-intranet-connection".into())
                                .spawn(move || {
                                    let _slot = slot;
                                    let _busy = InFlight::host_request();
                                    #[cfg(any(test, feature = "test-support"))]
                                    if let Ok(path) = db.lock().map(|p| p.clone()) {
                                        crate::mapper::hooks::enter_host(&path);
                                    }
                                    let _ = handle_connection(stream, &db);
                                });
                        }
                        Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(25));
                        }
                        Err(_) => {
                            std::thread::sleep(Duration::from_millis(50));
                        }
                    }
                }
            })
            .context("Não foi possível iniciar o computador principal.")?;

        Ok(Self {
            addr,
            stop,
            handle: Some(handle),
            slots,
        })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let connect_ip = if self.addr.ip().is_unspecified() {
            IpAddr::from([127, 0, 0, 1])
        } else {
            self.addr.ip()
        };
        let _ = TcpStream::connect_timeout(
            &SocketAddr::new(connect_ip, self.addr.port()),
            Duration::from_millis(80),
        );
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
        // Requests already accepted finish (each is bounded by its deadlines);
        // a stop waits a little for them, so the library is left quiet.
        let waited = Instant::now();
        while self.slots.in_use() > 0 && waited.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for HostServer {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The start of the main computer from the command line (`--serve`). It saves
/// the configuration (Host mode), so it only goes on with the library opened
/// normally: while it opens only for consulting nothing listens and nothing is
/// saved; `wait` is told why, waits, and the opening is tried again (RF20).
/// The clients see the main computer away and keep their queues.
pub fn start_serving(
    db_path: &std::path::Path,
    bind_addr: Option<&str>,
    mut wait: impl FnMut(&str),
) -> Result<(HostServer, IntranetConfig)> {
    let mut store = loop {
        let mut store = Store::open(db_path)?;
        if store.consulta().is_none() {
            break store;
        }
        let notice = store.take_upgrade_notice().unwrap_or_default();
        drop(store);
        wait(&notice);
    };
    let mut config = store.load_intranet_config()?;
    config.mode = IntranetMode::Host;
    if let Some(addr) = bind_addr {
        config.bind_addr = addr.to_owned();
    }
    if config.cabinet_token.trim().is_empty() {
        config.cabinet_token = generate_token();
    }
    store.save_intranet_config(&config)?;
    let server = HostServer::start(db_path.to_path_buf(), &config.bind_addr)?;
    Ok((server, config))
}

/// Time a team request has to send its headers, and then its body (up to
/// `MAX_HTTP_BODY`, so generous for a slow network).
const HTTP_HEADER_TIME: Duration = Duration::from_secs(30);
const HTTP_BODY_TIME: Duration = Duration::from_secs(180);

/// A socket whose every read must finish before `deadline`: the remaining
/// time becomes the socket timeout before each read, so a slow sender is cut
/// off when the whole part is due, not after each byte.
struct DeadlineReader {
    stream: TcpStream,
    deadline: Instant,
}

impl Read for DeadlineReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let remaining = self.deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "requisição enviada devagar demais; conexão encerrada",
            ));
        }
        self.stream.set_read_timeout(Some(remaining))?;
        self.stream.read(buf)
    }
}

fn handle_connection(mut stream: TcpStream, db_lock: &Mutex<PathBuf>) -> Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(20)))?;
    stream.set_write_timeout(Some(Duration::from_secs(20)))?;

    // Every read, however small, must finish before a deadline for the whole
    // part being read (headers, then body): a peer that sends an endless line
    // or one byte at a time cannot grow memory nor keep its slot for long.
    let mut reader = BufReader::new(DeadlineReader {
        stream: stream.try_clone()?,
        deadline: Instant::now() + HTTP_HEADER_TIME,
    });
    let mut head = (&mut reader).take(MAX_HTTP_HEADER);
    let mut request_line = String::new();
    if head.read_line(&mut request_line)? == 0 {
        return Ok(());
    }
    let parts: Vec<&str> = request_line.split_whitespace().collect();
    if parts.len() < 2 {
        return write_http_json(
            &mut stream,
            400,
            &RpcResponse::Error {
                message: "Pedido inválido recebido pelo computador principal.".into(),
            },
        );
    }
    let method = parts[0];
    let path = parts[1];

    let mut content_length = 0usize;
    let mut auth_token = String::new();
    loop {
        let mut line = String::new();
        let read = head.read_line(&mut line)?;
        if read == 0 {
            // Either the peer closed early or the window ran out mid-header.
            ensure!(head.limit() > 0, "A mensagem recebida é grande demais.");
            break;
        }
        if line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            let key = name.trim().to_ascii_lowercase();
            let val = value.trim();
            if key == "content-length" {
                content_length = val.parse().unwrap_or(0);
            } else if key == "authorization" {
                if let Some(rest) = val
                    .strip_prefix("Bearer ")
                    .or_else(|| val.strip_prefix("bearer "))
                {
                    auth_token = rest.trim().to_owned();
                }
            }
        }
    }

    if method != "POST" || path != "/api/v1/rpc" {
        return write_http_json(
            &mut stream,
            404,
            &RpcResponse::Error {
                message: "Pedido não reconhecido pelo computador principal do Ponte.".into(),
            },
        );
    }
    if content_length == 0 || content_length > MAX_HTTP_BODY {
        return write_http_json(
            &mut stream,
            413,
            &RpcResponse::Error {
                message: "O pedido é grande demais para o computador principal.".into(),
            },
        );
    }

    reader.get_mut().deadline = Instant::now() + HTTP_BODY_TIME;
    let mut body = vec![0u8; content_length];
    reader.read_exact(&mut body)?;

    // The library is used by one request at a time, and released before the
    // answer travels: a peer that reads slowly holds nothing but its slot.
    let (status, response) = {
        let path_guard = db_lock
            .lock()
            .map_err(|_| anyhow::anyhow!("O computador principal está ocupado. Tente de novo."))?;
        let answered = answer_rpc(&path_guard, &auth_token, &body);
        // Tests: the answer to a change dropped on the way back.
        #[cfg(any(test, feature = "test-support"))]
        if matches!(
            serde_json::from_slice::<RpcRequest>(&body),
            Ok(RpcRequest::V2 { request, .. }) if matches!(*request, RpcRequest::Mutate { .. })
        ) && crate::idents::hooks::drop_reply(&path_guard)
        {
            return Ok(());
        }
        answered
    };
    write_http_json(&mut stream, status, &response)
}

/// The floor of a folder one of whose files of format 9 at `level` was read
/// (or read back).
fn nine_floor(level: u32) -> crate::formatfloor::Floor {
    crate::formatfloor::Floor {
        format: crate::sharedfolder::FORMAT_9,
        level,
    }
}

/// Opens the library, checks the token and processes one request.
pub(crate) fn answer_rpc(
    db_path: &std::path::Path,
    auth_token: &str,
    body: &[u8],
) -> (u16, RpcResponse) {
    let error = |message: String| RpcResponse::Error { message };
    // Decoded before the library is opened: a request of an older Ponte
    // (not V2) is answered 503 without touching it, even when it is locked;
    // that Ponte keeps its queue (503 is "out of reach" there).
    let rpc_req: RpcRequest = match serde_json::from_slice(body) {
        Ok(r) => r,
        Err(_) => return (400, error(host_cannot_read())),
    };
    let rpc_req = match rpc_req {
        // A client of a lower level (F2b) would execute this computer's
        // numbers without the proof of its items: it waits, its queue kept,
        // until it is updated (503 is "out of reach" there too).
        RpcRequest::V2 { level, .. } if level < crate::sharedfolder::LEVEL => {
            return (503, error(LEVEL_REFUSED.into()))
        }
        RpcRequest::V2 { level, request } if level <= crate::sharedfolder::LEVEL => {
            if matches!(*request, RpcRequest::V2 { .. }) {
                return (400, error(host_cannot_read()));
            }
            RpcRequest::V2 { level, request }
        }
        RpcRequest::V2 { .. } => {
            return (
                503,
                error(format!(
                    "{} Atualize o Ponte no computador principal.",
                    HOST_CANNOT_READ_START
                )),
            )
        }
        _ => return (503, error(LEGACY_REFUSED.into())),
    };
    #[cfg(any(test, feature = "test-support"))]
    if let RpcRequest::V2 { request, .. } = &rpc_req {
        let name = serde_json::to_value(&**request)
            .ok()
            .and_then(|v| match v {
                serde_json::Value::Object(map) => map.keys().next().cloned(),
                serde_json::Value::String(name) => Some(name),
                _ => None,
            })
            .unwrap_or_default();
        crate::idents::hooks::RPC_SEEN
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push((db_path.to_path_buf(), name));
        // A request of the whole snapshot is counted apart too.
        if matches!(
            &**request,
            RpcRequest::Sync {
                since_revision: None,
                ..
            }
        ) {
            crate::idents::hooks::RPC_SEEN
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push((db_path.to_path_buf(), "SyncFull".into()));
        }
    }
    let mut store = match Store::open_service(db_path) {
        Ok(s) => s,
        Err(e) => {
            return (
                500,
                error(format!(
                    "Não foi possível abrir o acervo do computador principal: {e}"
                )),
            )
        }
    };
    let host_cfg = match store.load_intranet_config() {
        Ok(c) => c,
        Err(e) => {
            return (
                500,
                error(format!(
                    "Não foi possível ler os ajustes do computador principal: {e}"
                )),
            )
        }
    };
    if !verify_token_constant_time(&host_cfg.cabinet_token, auth_token) {
        return (
            401,
            error("Chave de acesso do gabinete inválida ou sem autorização.".into()),
        );
    }
    // A library open only to be looked at (its update could not be done at
    // this opening) answers nothing of the protocol, whatever the request: a
    // snapshot made over tables that are missing, or a change applied to
    // them, would be worse than waiting. The clients keep their queues (503
    // is "out of reach" for them).
    if let Some(sentence) = store.consulta().map(|_| crate::storage::CONSULT_PHRASE) {
        return (503, error(sentence.into()));
    }
    // A library that stayed at schema 21 (its update could not be done at
    // this opening) has no identities to serve: nothing is synchronized or
    // changed through it until it is updated; the clients keep their queues.
    let needs_idents = matches!(
        &rpc_req,
        RpcRequest::V2 { request, .. }
            if matches!(**request, RpcRequest::Sync { .. } | RpcRequest::Mutate { .. })
    );
    if needs_idents && !crate::idents::has_idents(&store.conn).unwrap_or(false) {
        return (503, error(HOST_NOT_UPDATED.into()));
    }
    match process_rpc(&mut store, &host_cfg, rpc_req) {
        Ok(resp) => (200, resp),
        // After the effect: the sender keeps the change (review F3.0a2,
        // finding 2).
        Err(err) if err.downcast_ref::<NotARefusal>().is_some() => (503, error(err.to_string())),
        Err(err) => (400, error(err.to_string())),
    }
}

pub(crate) fn process_rpc(
    store: &mut Store,
    host_cfg: &IntranetConfig,
    request: RpcRequest,
) -> Result<RpcResponse> {
    process_rpc_at(store, host_cfg, request, false)
}

/// A snapshot the main computer serves in the protocol V2: with the
/// identity of every item and its epoch.
fn served_snapshot(store: &Store, v2: bool, epoch: &str) -> Result<CabinetSnapshot> {
    if !v2 || epoch.is_empty() {
        return store.export_snapshot();
    }
    #[allow(unused_mut)]
    let mut snapshot = store.export_with_idents(epoch)?;
    Ok(snapshot)
}

fn process_rpc_at(
    store: &mut Store,
    host_cfg: &IntranetConfig,
    request: RpcRequest,
    v2: bool,
) -> Result<RpcResponse> {
    // The epoch of the identities served (V2): a nonce kept in the library.
    let epoch = if v2 && !matches!(request, RpcRequest::Ping) {
        crate::idents::host_epoch(&store.conn)?
    } else {
        String::new()
    };
    match request {
        RpcRequest::V2 { request, .. } => {
            // A library still at schema 21 serves no identities: nothing is
            // synchronized or changed through it (see `HOST_NOT_UPDATED`).
            if matches!(
                *request,
                RpcRequest::Sync { .. } | RpcRequest::Mutate { .. } | RpcRequest::ReceiptOf { .. }
            ) {
                ensure!(
                    crate::idents::has_idents(&store.conn)?,
                    "{HOST_NOT_UPDATED}"
                );
            }
            process_rpc_at(store, host_cfg, *request, true)
        }
        RpcRequest::Ping => {
            let revision = store.cabinet_revision()?;
            let documents = store.list_documents("")?.len();
            let tasks = store.list_tasks()?.len();
            Ok(RpcResponse::Pong {
                revision,
                host_member: host_cfg.member_name.clone(),
                documents,
                tasks,
                schema_version: crate::storage::FOLDER_CONTENT_SCHEMA,
            })
        }
        RpcRequest::Sync {
            since_revision,
            known_epoch,
        } => {
            let generation = store.host_generation()?;
            let revision = store.cabinet_revision()?;
            // Up to date only with the same revision AND the same epoch: a
            // client that never took this computer's identities gets them.
            if since_revision == Some(revision) && revision > 0 && known_epoch == epoch {
                return Ok(RpcResponse::UpToDate {
                    revision,
                    generation,
                    level: if v2 { crate::sharedfolder::LEVEL } else { 0 },
                    epoch,
                });
            }
            let mut snapshot = served_snapshot(store, v2, &epoch)?;
            snapshot.generation = generation;
            // The note follows the revision actually served.
            let _ = store.host_generation();
            Ok(RpcResponse::Snapshot(Box::new(snapshot)))
        }
        RpcRequest::FetchFileBytes {
            file_id,
            capture_id,
        } => {
            let bytes = store.pdf_bytes(file_id, capture_id)?;
            Ok(RpcResponse::FileBytes {
                data_base64: STANDARD.encode(&bytes),
            })
        }
        RpcRequest::FetchAttachmentBytes { id } => {
            let (_, bytes) = store.attachment_bytes(id)?;
            Ok(RpcResponse::FileBytes {
                data_base64: STANDARD.encode(&bytes),
            })
        }
        RpcRequest::Mutate {
            actor,
            mutation,
            client_schema,
            expected_generation,
            mutation_uid,
            idents,
            refs,
            leaves,
        } => {
            ensure!(
                !actor.trim().is_empty()
                    && actor.len() <= 120
                    && !actor.chars().any(char::is_control),
                "Identificação do integrante inválida."
            );
            let generation = store.host_generation()?;
            ensure!(
                expected_generation.is_empty() || expected_generation == generation,
                "{HISTORY_CHANGED}"
            );
            #[cfg(any(test, feature = "test-support"))]
            crate::idents::hooks::before_mutate(store);
            let receipted = valid_mutation_uid(&mutation_uid);
            // Already applied (its answer was lost on the way back): the same
            // answer, and nothing is applied again, whatever happened to the
            // item since.
            if receipted {
                if let Some(known) = known_mutation(store, &mutation_uid, &idents, v2, &epoch)
                    .map_err(not_a_refusal)?
                {
                    return Ok(known);
                }
            }
            // The proofs of a change of level 2 are checked, and each site
            // resolved here, before anything runs (frozen rules 5–7): a
            // number without identity holds only in the very frame it was
            // captured in. `None` is a change an older Ponte queued.
            let (mutation, target) = match &refs {
                Some(refs) => {
                    let here = crate::idrefs::FrameTag {
                        epoch: epoch.clone(),
                        revision: store.cabinet_revision()?,
                    };
                    let holds = refs.frame == here;
                    match refs.resolve(&mutation, None, &store.conn, holds, Some(&epoch)) {
                        // A manual edit's record is bound in the import's
                        // own transaction (adendo §9).
                        Ok((mutation, _, refs)) => {
                            (mutation, crate::idrefs::ManualTarget::of(&refs))
                        }
                        // Said as such, so the sender keeps it as a card
                        // without any number (review F3.0a2, finding 7).
                        Err(message) => return Ok(RpcResponse::ProofRefused { message }),
                    }
                }
                None => (mutation, None),
            };
            let mutation = store.keep_unseen_fields(mutation, client_schema)?;
            let applied = mutation.clone();
            // The rows it inserts here take the identities they have on the
            // client (V2), through a log that survives a crash after the
            // change's own effect (adendo §5).
            let durable = receipted && !idents.is_empty();
            if durable {
                crate::idents::open_carry(&store.conn, &mutation_uid, &idents)?;
            }
            let logged = replaying_to(&applied, leaves, || {
                store.run_logged(|store| {
                    if idents.is_empty() {
                        store.execute_bound(&actor, mutation, target.as_ref())
                    } else {
                        store.execute_replayed(&actor, mutation, target.as_ref())
                    }
                })
            });
            let carry_closed = crate::idents::close_carry(&store.conn);
            let logged = logged?;
            let reply = match logged.result {
                Ok(reply) => reply,
                Err(error) => {
                    logged.closed?;
                    carry_closed?;
                    crate::idents::end_carry(&store.conn, &mutation_uid)?;
                    return Err(error);
                }
            };
            // From here on the change is applied: a failure is not a refusal.
            carry_closed.map_err(not_a_refusal)?;
            logged.closed.map_err(not_a_refusal)?;
            let inserted = logged.inserted.map_err(not_a_refusal)?;
            // What it created is read now, in the library where it was just
            // applied, and kept with the answer: a repeat must give back
            // these numbers, not what a later state would suggest.
            let created = receipted
                .then(|| crate::idmap::created_ids(&*store, &applied, &reply).ok())
                .flatten();
            // The proof names the rows it inserted, by their final identity
            // (a duplicate import inserted none: frozen rule 9), and every id
            // of the reply, by the kind its request names (adendo §6 rule 4).
            let duplicate = duplicate_import(&reply);
            let mut sites: Vec<_> = created
                .iter()
                .flatten()
                .filter(|_| !duplicate)
                .filter(|c| inserted.contains_key(&(crate::idents::kind_of(c.kind).into(), c.id)))
                .map(|c| (c.kind, c.id))
                .collect();
            for site in crate::idrefs::reply_sites(&applied, &reply) {
                if !sites.contains(&site) {
                    sites.push(site);
                }
            }
            // The rekey, the receipt and the end of the log commit together.
            type Settled = (Vec<crate::idents::SlotIdent>, Vec<crate::idrefs::Ref>);
            let settle = || -> Result<Settled> {
                let tx = store.conn.unchecked_transaction()?;
                let given: Vec<_> =
                    crate::idents::rekey(&tx, &idents, &applied, &reply, &inserted)?
                        .applied
                        .into_iter()
                        .map(|(slot, _)| slot)
                        .collect();
                let proof = crate::idrefs::prove(&tx, sites.clone(), true)?;
                if receipted {
                    store.record_mutation_receipt(
                        &mutation_uid,
                        &StoredReceipt {
                            reply: reply.clone(),
                            created: created.clone(),
                            idents: given.clone(),
                            proof: proof.clone(),
                        },
                    )?;
                    crate::idents::end_carry(&tx, &mutation_uid)?;
                }
                tx.commit()?;
                Ok((given, proof))
            };
            let (given, proof) = match settle() {
                Ok(settled) => settled,
                // The log keeps it: the next arrival of the uid completes it.
                Err(error) if durable => return Err(not_a_refusal(error)),
                // Without the receipt a repeated send would only be applied
                // again, as before: the change itself is already done.
                Err(_) => (Vec::new(), Vec::new()),
            };
            #[cfg(any(test, feature = "test-support"))]
            let proof = if crate::idents::hooks::DROP_PROOF
                .take(store.conn.path().map(std::path::Path::new))
            {
                Vec::new()
            } else {
                proof
            };
            let mut snapshot = served_snapshot(store, v2, &epoch).map_err(not_a_refusal)?;
            snapshot.generation = generation;
            corrupt_for_test(store, &mut snapshot);
            // The note was made before the change: it now follows the
            // revision this answer carries, so a restart or a second opening
            // never finds the note behind what clients were told.
            let _ = store.host_generation();
            Ok(RpcResponse::Mutated {
                revision: snapshot.revision,
                reply,
                snapshot: Box::new(snapshot),
                created,
                idents: given,
                proof,
            })
        }
        RpcRequest::ReceiptOf {
            mutation_uid,
            idents,
        } => {
            ensure!(
                valid_mutation_uid(&mutation_uid),
                "Identificação da alteração inválida."
            );
            // It may be applied: a failure here is not a refusal either.
            Ok(known_mutation(store, &mutation_uid, &idents, v2, &epoch)
                .map_err(not_a_refusal)?
                .unwrap_or(RpcResponse::NotApplied))
        }
    }
}

/// Whether `reply` is an import that landed on a version already there.
fn duplicate_import(reply: &MutationReply) -> bool {
    matches!(reply, MutationReply::Receipt(r) if r.duplicate)
}

/// What the main computer answers for a change it may have applied under
/// `uid` (adendo §5 rule 3), whether it came as `Mutate` or `ReceiptOf`:
/// its receipt; else a carry whose effect committed without its rekey,
/// completed now with the compact record and answered `AlreadyApplied`;
/// else the compact record alone; `None`: never applied here. A change
/// sent before its rows existed on the sender (its answer lost) brings
/// their identities `carried` later: the rows it inserted here take them.
fn known_mutation(
    store: &mut Store,
    uid: &str,
    carried: &[crate::idents::SlotIdent],
    v2: bool,
    epoch: &str,
) -> Result<Option<RpcResponse>> {
    if let Some(receipt) = store.mutation_receipt(uid)? {
        // The rows it inserted keep the identities they have here (they may
        // be published already); the sender's are bound to them. A
        // duplicate import inserted none.
        if receipt.idents.is_empty() && !duplicate_import(&receipt.reply) {
            let created = receipt.created.as_deref().unwrap_or_default();
            crate::idents::bind_inserted(&store.conn, carried, created, &receipt.proof)?;
        }
        let mut snapshot = served_snapshot(store, v2, epoch)?;
        snapshot.generation = store.host_generation()?;
        corrupt_for_test(store, &mut snapshot);
        return Ok(Some(RpcResponse::Mutated {
            revision: snapshot.revision,
            reply: receipt.reply,
            snapshot: Box::new(snapshot),
            created: receipt.created,
            idents: receipt.idents,
            proof: receipt.proof,
        }));
    }
    if crate::idents::carry_pending(&store.conn, uid)? {
        let tx = store.conn.unchecked_transaction()?;
        crate::idents::complete_carry(&tx, uid)?;
        tx.execute(
            "INSERT OR IGNORE INTO applied_mutations(uid,created_at) VALUES(?1,?2)",
            params![uid, now_iso()],
        )?;
        tx.commit()?;
    }
    // Applied once, and the full answer is gone: it must not be applied
    // again, and the sender can only be told so.
    if store.mutation_was_applied(uid)? {
        return Ok(Some(RpcResponse::AlreadyApplied {
            revision: store.cabinet_revision()?,
            bound: crate::idents::bound_to(&store.conn, carried)?,
        }));
    }
    Ok(None)
}

/// Tests: the main computer named by `idents::hooks::CORRUPT_MUTATED`
/// answers one change with a snapshot whose identities do not check.
#[allow(unused_variables)]
fn corrupt_for_test(store: &Store, snapshot: &mut CabinetSnapshot) {
    #[cfg(any(test, feature = "test-support"))]
    {
        if crate::idents::hooks::CORRUPT_MUTATED.take(store.conn.path().map(std::path::Path::new)) {
            snapshot.idents.pop();
        }
    }
}

fn write_http_json(stream: &mut TcpStream, status: u16, body: &RpcResponse) -> Result<()> {
    let payload = serde_json::to_vec(body)?;
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        413 => "Payload Too Large",
        503 => "Service Unavailable",
        _ => "Internal Server Error",
    };
    let header = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        payload.len()
    );
    stream.write_all(header.as_bytes())?;
    stream.write_all(&payload)?;
    stream.flush()?;
    Ok(())
}

#[cfg(feature = "desktop")]
/// Result of one synchronization run on the background thread.
struct SyncOutcome {
    result: std::result::Result<SyncDone, String>,
    manual: bool,
}

#[cfg(feature = "desktop")]
/// Long-lived thread with its own database connection. The interface never
/// waits for the network: it posts a request and reads the outcome later.
/// One request to the background synchronization.
struct SyncRequest {
    force_full: bool,
    manual: bool,
    /// Passphrase kept only in the window (shared-folder mode, "not remembered").
    folder_key: Option<String>,
    /// The person confirmed that a library joining the folders is replaced.
    allow_replace: bool,
    /// And then "Substituir mesmo assim": although its safety copy is not a
    /// good one.
    accept_bad_copy: bool,
}

#[cfg(feature = "desktop")]
struct SyncWorker {
    requests: mpsc::Sender<SyncRequest>,
    outcomes: mpsc::Receiver<SyncOutcome>,
    /// The window asked ("Tentar de novo") to open the library again.
    reopen: Arc<AtomicBool>,
    /// Steps reported while a synchronization runs.
    progress: mpsc::Receiver<String>,
}

#[cfg(feature = "desktop")]
impl SyncWorker {
    fn start(db_path: PathBuf, repaint: Option<egui::Context>) -> Result<Self> {
        let (request_tx, request_rx) = mpsc::channel::<SyncRequest>();
        let (outcome_tx, outcome_rx) = mpsc::channel::<SyncOutcome>();
        let (progress_tx, progress_rx) = mpsc::channel::<String>();
        let reopen = Arc::new(AtomicBool::new(false));
        let asked = reopen.clone();
        std::thread::Builder::new()
            .name("ponte-sync".into())
            .spawn(move || {
                let mut store: Option<Store> = None;
                for request in request_rx {
                    keep_sync_library(&mut store, &db_path, asked.swap(false, Ordering::SeqCst));
                    let reporter = crate::ai::Reporter::new(
                        progress_tx.clone(),
                        Arc::new(AtomicBool::new(false)),
                    );
                    let busy = InFlight::sync();
                    let result = match store.as_mut() {
                        Some(store) => {
                            run_sync(store, &request, &reporter).map_err(|e| e.to_string())
                        }
                        None => Err("Não foi possível abrir o acervo para sincronizar.".into()),
                    };
                    drop(busy);
                    if outcome_tx
                        .send(SyncOutcome {
                            result,
                            manual: request.manual,
                        })
                        .is_err()
                    {
                        break;
                    }
                    if let Some(ctx) = &repaint {
                        ctx.request_repaint();
                    }
                }
            })
            .context("Não foi possível iniciar a sincronização em segundo plano.")?;
        Ok(Self {
            requests: request_tx,
            outcomes: outcome_rx,
            progress: progress_rx,
            reopen,
        })
    }

    /// The next exchange opens the library again first, without waiting.
    fn reopen(&self) {
        self.reopen.store(true, Ordering::SeqCst);
    }
}

#[cfg(feature = "desktop")]
/// The library the synchronization worker keeps, before an exchange: opened
/// when there is none; open only for consulting, opened again by the rule of
/// [`Store::retry_if_due`], or at once when the window `asked`.
fn keep_sync_library(store: &mut Option<Store>, db_path: &std::path::Path, asked: bool) {
    if asked && store.as_ref().is_none_or(|s| s.consulta().is_some()) {
        *store = Store::open(db_path).ok();
    } else if let Some(store) = store {
        store.retry_if_due();
    } else {
        *store = Store::open_service(db_path).ok();
    }
}

#[cfg(feature = "desktop")]
/// What a finished synchronization reports back to the window.
pub struct SyncDone {
    pub changed: bool,
    pub summary: String,
    /// What the person must know although the exchange worked (a safety copy
    /// that is not a good copy).
    pub notes: Vec<String>,
}

#[cfg(feature = "desktop")]
fn run_sync(
    store: &mut Store,
    request: &SyncRequest,
    reporter: &crate::ai::Reporter,
) -> Result<SyncDone> {
    let mut cfg = store.load_intranet_config()?;
    store.accept_bad_safety_copy = request.accept_bad_copy;
    let done = run_sync_inner(store, &mut cfg, request, reporter);
    store.accept_bad_safety_copy = false;
    done
}

#[cfg(feature = "desktop")]
fn run_sync_inner(
    store: &mut Store,
    cfg: &mut IntranetConfig,
    request: &SyncRequest,
    reporter: &crate::ai::Reporter,
) -> Result<SyncDone> {
    match cfg.mode {
        IntranetMode::SharedFolder => {
            if let Some(key) = &request.folder_key {
                if !key.is_empty() {
                    cfg.folder_key = key.clone();
                }
            }
            let key = cfg.folder_key.clone();
            let report = store.sync_with_folders(cfg, &key, request.allow_replace, reporter);
            let notes = store.take_replacement_notes();
            let report = report?;
            Ok(SyncDone {
                changed: report.changed,
                summary: report.summary(),
                notes,
            })
        }
        _ => {
            reporter.step("Sincronizando com o computador principal…");
            let result =
                store.sync_from_host_with_summary(request.force_full, request.allow_replace);
            let notes = store.take_replacement_notes();
            let (changed, summary) = result?;
            Ok(SyncDone {
                changed,
                summary,
                notes,
            })
        }
    }
}

#[cfg(feature = "desktop")]
#[derive(Default)]
pub struct IntranetPanel {
    pub open: bool,
    loaded: bool,
    draft: IntranetConfig,
    show_token: bool,
    message: String,
    error: bool,
    pub offline: bool,
    pub status_summary: String,
    server: Option<HostServer>,
    sync: Option<SyncWorker>,
    sync_in_flight: bool,
    last_sync_request: Option<Instant>,
    /// When the last synchronization finished and whether it succeeded.
    pub last_sync_finished: Option<(Instant, bool)>,
    /// Current step of the running synchronization, for the status bar.
    sync_step: String,
    /// Summary of the last folder exchange.
    last_summary: String,
    /// The folders already hold a library and this computer has its own:
    /// the person must confirm the replacement.
    replace_confirmation: Option<String>,
    allow_replace_next: bool,
    /// The question is the second step: the safety copy is not a good one.
    replace_bad_copy: bool,
    accept_bad_copy_next: bool,
    /// What the person must read about the last exchange, shown until
    /// dismissed (a success message never covers it).
    sticky_warning: Option<String>,
    show_folder_key: bool,
    folder_key_confirm: String,
    force_next_sync: bool,
    manual_sync: bool,
    pending_resolution: Option<(i64, ConflictResolution)>,
    /// The state of that card when the choice was made.
    pending_card: Option<CardKind>,
    /// The last conflict of a series (and its size) whose earlier ones the
    /// person is about to dismiss, waiting for the confirmation.
    pending_dismiss: Option<(i64, usize)>,
    /// A card asked to open the Lixeira; the app takes it (`take_open_trash`).
    open_trash: bool,
    /// Development only: the way of working to word the cards for, and
    /// whether the page shows only the conflicts.
    #[cfg(feature = "shots")]
    shots_mode: Option<IntranetMode>,
    #[cfg(feature = "shots")]
    shots_conflicts: bool,
    /// Development only: conflicts left out of the picture, so a tall card
    /// can be pictured in parts.
    #[cfg(feature = "shots")]
    shots_skip: usize,
    repaint: Option<egui::Context>,
    connection_code_input: String,
    /// Result of "Testar conexão": the address tested, success, text.
    connection_test: Option<(String, bool, String)>,
    /// This window opened a library only to be looked at: nothing starts.
    transport_off: bool,
    /// What is beside each shared file (size, copies of the cloud, old
    /// `-divergente-` copies): the last result of the worker that lists the
    /// folders, with how old it is and the paths it was made for.
    folder_scans: Option<(Instant, Vec<String>, Vec<crate::folder_health::FolderScan>)>,
    /// The scan that is running (one at a time): its answer arrives here.
    scan_rx: Option<mpsc::Receiver<(Vec<String>, Vec<crate::folder_health::FolderScan>)>>,
    /// An exchange ended or a deletion happened: the next scan is due now.
    scan_invalid: bool,
    /// What the scans already learned of the content of the old copies.
    scan_memo: Arc<crate::folder_health::HashMemo>,
    /// Old `-divergente-` copies the person was asked about (the shared file
    /// they belong to, and them as they were listed), waiting for the answer.
    archive_question: Option<(PathBuf, Vec<crate::folder_health::Found>)>,
    /// The deletion that is running on a worker: whether it left files and
    /// what to say.
    archive_rx: Option<mpsc::Receiver<(bool, String)>>,
}

#[cfg(feature = "desktop")]
const SYNC_INTERVAL: Duration = Duration::from_secs(4);
#[cfg(feature = "desktop")]
/// Shared folders are re-read every few minutes; the cloud client needs
/// that long to carry a file anyway. Opening the Ponte and "Sincronizar
/// agora" do not wait.
const FOLDER_SYNC_INTERVAL: Duration = Duration::from_secs(5 * 60);
#[cfg(feature = "desktop")]
/// A change made here goes to the folders without waiting for the five
/// minutes: once nothing has changed for this long (changes made in a row
/// travel together)...
const FOLDER_CHANGE_QUIET: Duration = Duration::from_secs(30);
#[cfg(feature = "desktop")]
/// ...and no sooner than this after the previous exchange, so steady
/// editing does not rewrite (and upload) the whole file every few seconds.
const FOLDER_CHANGE_MIN_GAP: Duration = Duration::from_secs(2 * 60);

#[cfg(feature = "desktop")]
impl IntranetPanel {
    /// Lets the background thread wake the window when a sync finishes.
    pub fn attach_repaint(&mut self, ctx: &egui::Context) {
        if self.repaint.is_none() {
            self.repaint = Some(ctx.clone());
        }
    }

    /// A conflict card asked for the Lixeira (Ajustes ▸ Lixeira): true once.
    pub fn take_open_trash(&mut self) -> bool {
        std::mem::take(&mut self.open_trash)
    }

    pub fn syncing(&self) -> bool {
        self.sync_in_flight
    }

    /// No exchange and no main computer in this window (a library open only
    /// to be looked at): what runs stops, and nothing starts until it is
    /// turned back on (then the saved configuration is started again).
    pub fn set_transport_off(&mut self, off: bool) {
        self.transport_off = off;
        if off {
            self.server = None;
            self.sync = None;
            self.sync_in_flight = false;
        }
    }

    /// Whether the panel runs no exchange and no main computer (tests).
    #[cfg(test)]
    pub(crate) fn transport_is_off(&self) -> bool {
        self.transport_off
    }

    /// Tests: the passphrase the window holds for this session only.
    #[cfg(test)]
    pub(crate) fn draft_folder_key(&mut self) -> &mut String {
        &mut self.draft.folder_key
    }

    /// "Tentar de novo" of the window: the synchronization worker, which
    /// keeps a library of its own, opens it again too.
    pub fn reopen_sync_library(&self) {
        if let Some(worker) = &self.sync {
            worker.reopen();
        }
    }

    /// Whether this window is serving as the main computer.
    pub fn serving(&self) -> bool {
        self.server.is_some()
    }

    /// Whether this window runs a main computer or a synchronization thread.
    pub fn sync_threads_running(&self) -> bool {
        self.server.is_some() || self.sync.is_some()
    }

    /// Asks for a full synchronization on the next refresh, reporting the
    /// result in this window.
    pub fn request_full_sync(&mut self) {
        self.force_next_sync = true;
        self.manual_sync = true;
        self.last_sync_request = None;
    }

    pub fn initialize(&mut self, store: &mut Store, db_path: &std::path::Path) {
        if self.transport_off || store.transport_off() {
            if let Ok(cfg) = store.load_intranet_config() {
                self.draft = cfg;
            }
            self.status_summary =
                "Aberto só para olhar: este acervo não sincroniza nesta janela.".into();
            return;
        }
        if let Ok(cfg) = store.load_intranet_config() {
            self.draft = cfg.clone();
            self.loaded = true;
            if cfg.mode == IntranetMode::Host && cfg.auto_start_host && self.server.is_none() {
                match HostServer::start(db_path.to_path_buf(), &cfg.bind_addr) {
                    Ok(srv) => {
                        self.status_summary = format!(
                            "Computador principal ativo em {} • Integrante: {}",
                            srv.local_addr(),
                            cfg.member_name
                        );
                        self.server = Some(srv);
                    }
                    Err(e) => {
                        self.error = true;
                        self.message =
                            format!("Não foi possível iniciar o computador principal: {e}");
                    }
                }
            } else if cfg.mode.queues_changes() {
                self.refresh_client(store, db_path);
            }
        }
    }

    /// Saves what the person edited in the window without clobbering what
    /// the background synchronization recorded meanwhile (revision, last
    /// sync, lineage): the window's copy of the configuration may be older
    /// than the stored one.
    fn save_draft(&mut self, store: &mut Store) -> Result<()> {
        if let Ok(stored) = store.load_intranet_config() {
            self.draft.synced_revision = stored.synced_revision;
            self.draft.last_sync_at = stored.last_sync_at;
            self.draft.folder_lineage = stored.folder_lineage;
            self.draft.host_generation = stored.host_generation;
            self.draft.folder_identity = stored.folder_identity;
            self.draft.synced_level = stored.synced_level;
            if self.draft.folder_writer.trim().is_empty() {
                self.draft.folder_writer = stored.folder_writer;
            }
        }
        store.save_intranet_config(&self.draft)
    }

    /// Brings the window's copy up to date after a synchronization.
    fn refresh_draft_bookkeeping(&mut self, store: &Store) {
        if let Ok(stored) = store.load_intranet_config() {
            self.draft.synced_revision = stored.synced_revision;
            self.draft.last_sync_at = stored.last_sync_at;
            self.draft.folder_lineage = stored.folder_lineage;
            self.draft.host_generation = stored.host_generation;
            self.draft.folder_identity = stored.folder_identity;
            self.draft.synced_level = stored.synced_level;
        }
    }

    /// What is beside each folder of the draft: the last result of the worker
    /// that lists them, for the folders now chosen, and whether a scan is
    /// running. Nothing of the cloud is touched on the thread that draws: a
    /// scan starts on a worker when none is running and one is due (no
    /// result, the folders changed, an exchange ended, or the result is a
    /// minute old).
    fn folder_scans(&mut self) -> (Vec<crate::folder_health::FolderScan>, bool) {
        if self.transport_off {
            return (Vec::new(), false);
        }
        if let Some(rx) = &self.archive_rx {
            match rx.try_recv() {
                Ok((left_some, text)) => {
                    self.error = left_some;
                    self.message = text;
                    self.archive_rx = None;
                    self.scan_invalid = true;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.archive_rx = None;
                    self.scan_invalid = true;
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        if let Some(rx) = &self.scan_rx {
            match rx.try_recv() {
                Ok((paths, scans)) => {
                    self.folder_scans = Some((Instant::now(), paths, scans));
                    self.scan_rx = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => self.scan_rx = None,
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        let paths = self.draft.folder_files.clone();
        if paths.is_empty() {
            return (Vec::new(), false);
        }
        let listed = self
            .folder_scans
            .as_ref()
            .map(|(at, for_paths, _)| (at.elapsed(), *for_paths == paths));
        if crate::folder_health::scan_due(listed, self.scan_rx.is_some(), self.scan_invalid) {
            let (tx, rx) = mpsc::channel();
            let memo = Arc::clone(&self.scan_memo);
            let repaint = self.repaint.clone();
            let worker_paths = paths.clone();
            let started = std::thread::Builder::new()
                .name("ponte-pastas".into())
                .spawn(move || {
                    let scans = crate::folder_health::scan_all(
                        &worker_paths,
                        std::time::SystemTime::now(),
                        &memo,
                    );
                    let _ = tx.send((worker_paths, scans));
                    if let Some(ctx) = repaint {
                        ctx.request_repaint();
                    }
                })
                .is_ok();
            if started {
                self.scan_rx = Some(rx);
                self.scan_invalid = false;
            }
        }
        let scans = self
            .folder_scans
            .as_ref()
            .filter(|(_, for_paths, _)| *for_paths == paths)
            .map(|(_, _, scans)| scans.clone())
            .unwrap_or_default();
        (scans, self.scan_rx.is_some())
    }

    /// Deletes, on a worker, the old copies the person confirmed (see
    /// `folder_health::delete_old_archives`: each is checked again through
    /// the handle that deletes it).
    fn delete_archives(&mut self, real: PathBuf, chosen: Vec<crate::folder_health::Found>) {
        // The panel of a library that only looks, or that is open only for
        // consulting, deletes nothing in the folders.
        if self.transport_off {
            self.error = true;
            self.message = "Neste momento o Ponte não mexe nas pastas compartilhadas.".into();
            return;
        }
        let (tx, rx) = mpsc::channel();
        let paths = self.draft.folder_files.clone();
        let repaint = self.repaint.clone();
        let started = std::thread::Builder::new()
            .name("ponte-apagar".into())
            .spawn(move || {
                let (deleted, skipped) = crate::folder_health::delete_old_archives(
                    &real,
                    &chosen,
                    &paths,
                    std::time::SystemTime::now(),
                );
                let count = plural(
                    deleted.len(),
                    "cópia antiga apagada",
                    "cópias antigas apagadas",
                );
                let text = if skipped.is_empty() {
                    format!("{count}.")
                } else {
                    format!("{count}; não apagada(s): {}.", skipped.join("; "))
                };
                let _ = tx.send((!skipped.is_empty(), text));
                if let Some(ctx) = repaint {
                    ctx.request_repaint();
                }
            })
            .is_ok();
        if started {
            self.archive_rx = Some(rx);
        } else {
            self.error = true;
            self.message = "Não foi possível iniciar a limpeza das cópias antigas.".into();
        }
    }

    /// The notes under the folders: how full the file is, copies the cloud
    /// made of it and old copies kept aside. Nothing is deleted here without
    /// the question being answered.
    fn folder_health_notes(
        &mut self,
        ui: &mut egui::Ui,
        scans: &[crate::folder_health::FolderScan],
        scanning: bool,
    ) {
        use crate::theme::{self, icon};
        use crate::widgets::{self, Tone};
        let several = scans.len() > 1;
        let named = |scan: &crate::folder_health::FolderScan, text: String| {
            if several {
                format!("{}: {text}", scan.path.display())
            } else {
                text
            }
        };
        if scanning {
            ui.add_space(theme::S2);
            widgets::small_muted(
                ui,
                if scans.is_empty() {
                    "Verificando as pastas…"
                } else {
                    "Verificando as pastas de novo… o que aparece abaixo é da última verificação."
                },
            );
        }
        for scan in scans {
            let warnings = [
                scan.size.and_then(crate::folder_health::size_warning),
                crate::folder_health::conflict_warning(scan),
                crate::folder_health::unrecognised_note(scan),
            ];
            for text in warnings.into_iter().flatten() {
                ui.add_space(theme::S2);
                soft_note(ui, Tone::Warn, icon::WARNING, &named(scan, text));
            }
            for copy in &scan.conflict_copies {
                if let Some(description) = &copy.description {
                    widgets::small_muted(ui, format!("{}: {description}.", copy.name));
                }
            }
            if scan.old_archives.is_empty() {
                continue;
            }
            let asking = self
                .archive_question
                .as_ref()
                .is_some_and(|(real, _)| *real == scan.path);
            ui.add_space(theme::S2);
            if self.archive_rx.is_some() {
                widgets::small_muted(ui, "Apagando as cópias antigas…");
            } else if asking {
                let found = self
                    .archive_question
                    .as_ref()
                    .map(|(_, found)| found.clone())
                    .unwrap_or_default();
                soft_note(
                    ui,
                    Tone::Danger,
                    icon::WARNING,
                    &crate::folder_health::archives_question(&found),
                );
                ui.horizontal(|ui| {
                    if ui.add(widgets::danger("Apagar")).clicked() {
                        self.archive_question = None;
                        self.delete_archives(scan.path.clone(), found.clone());
                    }
                    if ui.add(widgets::secondary("Cancelar")).clicked() {
                        self.archive_question = None;
                    }
                });
            } else {
                let names: Vec<&str> = scan.old_archives.iter().map(|f| f.name.as_str()).collect();
                widgets::small_muted(
                    ui,
                    named(
                        scan,
                        format!(
                            "{} com mais de {} dias, que o Ponte guardou quando o arquivo divergiu e conferiu agora: {}. O Ponte não as apaga sozinho.",
                            plural(names.len(), "cópia", "cópias"),
                            crate::folder_health::OLD_ARCHIVE_DAYS,
                            names.join(", ")
                        ),
                    ),
                );
                if ui
                    .add(widgets::secondary("Apagar estas cópias antigas…"))
                    .on_hover_text(
                        "Pede confirmação e mostra o nome de cada cópia antes de apagar.",
                    )
                    .clicked()
                {
                    self.archive_question = Some((scan.path.clone(), scan.old_archives.clone()));
                }
            }
        }
    }

    /// The "Pasta compartilhada" part of the window: folders, password and
    /// the main row.
    fn shared_folder_section(
        &mut self,
        ui: &mut egui::Ui,
        store: &mut Store,
        db_path: &std::path::Path,
        refresh_needed: &mut bool,
    ) {
        use crate::theme::{self, icon};
        use crate::widgets::{self, Tone};
        let saved_revision = store
            .load_intranet_config()
            .map(|c| c.synced_revision)
            .unwrap_or(0);
        let first_time = saved_revision == 0;
        let dirty = self.has_unsaved_draft(store);
        let (scans, scanning) = self.folder_scans();

        widgets::card(ui, |ui| {
            ui.horizontal(|ui| {
                widgets::section(ui, "Pastas");
                crate::help_ui::help(ui, "Os computadores trocam o acervo por um arquivo protegido pela sua senha, guardado nas pastas que você escolher: Google Drive, OneDrive, pendrive, pasta da rede. Pode ser mais de uma pasta; o Ponte usa a cópia mais recente e grava em todas as que alcançar.");
            });
            widgets::small_muted(ui, "O arquivo ponte-sync.ponte fica dentro de cada pasta (desde a 0.52, o acervo vai em ponte-sync-formato9.ponte, ao lado dele).");
            ui.add_space(theme::S2);
            let mut remove: Option<usize> = None;
            for (index, path) in self.draft.folder_files.clone().iter().enumerate() {
                let generic_hint = "Confira se a pasta está disponível neste computador.";
                let header = if self.transport_off {
                    // Not even read: nothing of the folders is touched.
                    Err(anyhow::anyhow!(TRANSPORT_OFF))
                } else {
                    crate::folder_health::library_header(std::path::Path::new(path))
                };
                let (line, pill_text, tone, what_to_do) = match header {
                    Ok(Some(header)) => {
                        let (pill, tone, what) = folder_pill(&header, first_time, saved_revision);
                        (crate::sharedfolder::describe(&header), pill, tone, what)
                    }
                    Ok(None) => {
                        if std::path::Path::new(path)
                            .parent()
                            .is_some_and(|p| p.is_dir())
                        {
                            (
                                "Pasta acessível; arquivo ainda não criado.".to_owned(),
                                "Arquivo a criar",
                                Tone::Info,
                                None,
                            )
                        } else {
                            let hint = if path.to_lowercase().contains("google drive") {
                                "Abra o Google Drive e espere a pasta aparecer."
                            } else {
                                generic_hint
                            };
                            (
                                "Pasta fora de alcance agora.".to_owned(),
                                "Fora de alcance",
                                Tone::Danger,
                                Some(hint),
                            )
                        }
                    }
                    Err(error) => (
                        error.to_string(),
                        "Com problema",
                        Tone::Danger,
                        Some(generic_hint),
                    ),
                };
                if index > 0 {
                    ui.separator();
                }
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width((ui.available_width() - 230.0).max(160.0));
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(path)
                                    .font(theme::font_strong(theme::SIZE_BODY)),
                            )
                            .wrap(),
                        );
                        widgets::small_muted(ui, line);
                        if let Some(size) = scans
                            .iter()
                            .find(|scan| scan.path.as_os_str() == path.as_str())
                            .and_then(|scan| scan.size)
                        {
                            widgets::small_muted(ui, crate::folder_health::size_line(size));
                        }
                        if let Some(hint) = what_to_do {
                            widgets::small_muted(ui, hint);
                        }
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.add(widgets::quiet("Remover")).clicked() {
                            remove = Some(index);
                        }
                        ui.horizontal(|ui| widgets::pill(ui, pill_text, tone));
                    });
                });
            }
            if let Some(index) = remove {
                self.draft.folder_files.remove(index);
            }
            if self.draft.folder_files.is_empty() {
                widgets::muted(ui, "Nenhuma pasta escolhida ainda.");
            }
            self.folder_health_notes(ui, &scans, scanning);
            if self.draft.folder_files.len() < 8 {
                ui.add_space(theme::S2);
                if ui
                    .add(widgets::secondary(format!("{} Adicionar pasta…", icon::FOLDER)))
                    .on_hover_text("Escolha a pasta (do Drive, do OneDrive, do pendrive…) e mantenha o nome ponte-sync.ponte. Se o arquivo já existe ali, pode escolhê-lo: ele não é apagado.")
                    .clicked()
                {
                    // Choosing writes nothing: an existing file is read at the
                    // first exchange, never replaced by this choice.
                    if let Some(path) = crate::windows_ui::choose_file_place(
                        "Pasta do arquivo de sincronização (um arquivo que já existe é mantido)",
                        "ponte-sync.ponte",
                        &[("Arquivo de sincronização do Ponte", "*.ponte")],
                    ) {
                        let text = path.display().to_string();
                        if !self.draft.folder_files.contains(&text) {
                            self.draft.folder_files.push(text);
                        }
                    }
                }
            }
        });
        ui.add_space(theme::S3);

        widgets::card(ui, |ui| {
            widgets::section(ui, "Senha de sincronização");
            ui.add_space(theme::S2);
            widgets::field_label(ui, "Senha");
            // Both fields share one width, whatever the window: the repeat
            // lines up under the password it repeats.
            let width = (ui.available_width() - 100.0).max(160.0);
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.draft.folder_key)
                        .password(!self.show_folder_key)
                        .desired_width(width),
                );
                ui.checkbox(&mut self.show_folder_key, "Mostrar");
            });
            if first_time {
                ui.add_space(theme::S2);
                widgets::field_label(ui, "Repita a senha");
                ui.add(
                    egui::TextEdit::singleline(&mut self.folder_key_confirm)
                        .password(!self.show_folder_key)
                        .desired_width(width),
                );
                widgets::small_muted(ui, "Mínimo de 8 caracteres. A mesma senha vai ser pedida no outro computador. Anote-a em lugar seguro: sem ela, o arquivo é irrecuperável.");
            }
            ui.add_space(theme::S2);
            ui.checkbox(&mut self.draft.remember_folder_key, "Guardar a senha neste computador")
                .on_hover_text("Fica guardada neste computador, protegida pela sua conta do Windows. Desmarcada, vale só até fechar o Ponte.");
        });
        ui.add_space(theme::S3);

        self.replace_confirmation_block(ui, store, db_path, refresh_needed);

        ui.horizontal_wrapped(|ui| {
            let can_sync = !self.sync_in_flight && !self.draft.folder_files.is_empty();
            if ui
                .add_enabled(
                    can_sync,
                    widgets::primary(format!("{} Salvar e sincronizar agora", icon::SYNC)),
                )
                .clicked()
            {
                let mut problem = None;
                if first_time && self.draft.folder_key != self.folder_key_confirm {
                    problem = Some("As duas senhas não coincidem.".to_owned());
                }
                if let Err(error) = crate::sharedfolder::validate_password(&self.draft.folder_key) {
                    problem = Some(error.to_string());
                }
                match problem {
                    Some(text) => {
                        self.error = true;
                        self.message = text;
                    }
                    None => match self.save_draft(store) {
                        Ok(()) => {
                            self.error = false;
                            self.message = "Sincronizando com as pastas…".into();
                            self.request_full_sync();
                            *refresh_needed = self.refresh_client(store, db_path);
                        }
                        Err(error) => {
                            self.error = true;
                            self.message = error.to_string();
                        }
                    },
                }
            }
            if ui.add(widgets::secondary("Salvar configuração")).clicked() {
                self.save_configuration(store, db_path, refresh_needed);
            }
            if dirty {
                widgets::pill(ui, "Não salvo", Tone::Warn);
            }
            if self.sync_in_flight {
                ui.spinner();
                widgets::small_muted(
                    ui,
                    if self.sync_step.is_empty() {
                        "sincronizando…"
                    } else {
                        self.sync_step.as_str()
                    },
                );
            }
        });
        if !self.last_summary.is_empty() {
            widgets::small_muted(ui, format!("Última sincronização: {}.", self.last_summary));
        }
        ui.add_space(theme::S2);
        egui::CollapsingHeader::new("Como funciona")
            .id_salt("folder-how")
            .show(ui, |ui| {
                widgets::small_muted(ui, "Espere a nuvem terminar de sincronizar antes de abrir o Ponte no outro computador. Sem a senha o arquivo não abre em lugar nenhum, nem para os autores do Ponte.");
                widgets::small_muted(ui, "O que você importa ou edita fica salvo neste computador e vai para as pastas ao sincronizar: ao abrir o Ponte, a cada 5 minutos, e em “Sincronizar agora”. Ao fechar, o Ponte avisa se algo ainda não foi enviado.");
            });
    }

    /// True while the form differs from the saved configuration (the
    /// bookkeeping the synchronization writes is left out).
    fn has_unsaved_draft(&self, store: &Store) -> bool {
        let Ok(saved) = store.load_intranet_config() else {
            return false;
        };
        let d = &self.draft;
        if d.mode != saved.mode || d.member_name.trim() != saved.member_name.trim() {
            return true;
        }
        // Only what the chosen mode uses counts (a never-saved configuration
        // draws a new random key at each load).
        match d.mode {
            IntranetMode::Local => false,
            IntranetMode::Host => {
                d.bind_addr != saved.bind_addr
                    || d.cabinet_token != saved.cabinet_token
                    || d.auto_start_host != saved.auto_start_host
            }
            IntranetMode::Client => {
                d.host_url != saved.host_url || d.cabinet_token != saved.cabinet_token
            }
            IntranetMode::SharedFolder => {
                d.folder_files != saved.folder_files
                    || d.remember_folder_key != saved.remember_folder_key
                    || (d.remember_folder_key && d.folder_key != saved.folder_key)
            }
        }
    }

    /// The card at the top: how this computer works now, from the SAVED
    /// configuration, its health, the last exchange and the one action.
    fn state_card(
        &mut self,
        ui: &mut egui::Ui,
        store: &mut Store,
        db_path: &std::path::Path,
        refresh_needed: &mut bool,
    ) {
        use crate::theme;
        use crate::widgets::{self, Tone};
        let Ok(saved) = store.load_intranet_config() else {
            return;
        };
        let conflicts = store.list_sync_conflicts().map(|v| v.len()).unwrap_or(0);
        let outbox = store.list_offline_outbox().map(|v| v.len()).unwrap_or(0);
        let sentence = match saved.mode {
            IntranetMode::Local => "Só neste computador.".to_owned(),
            IntranetMode::Host => match &self.server {
                Some(server) => format!(
                    "Este é o computador principal — disponível em {}.",
                    server.local_addr()
                ),
                None => "Este é o computador principal — parado.".to_owned(),
            },
            IntranetMode::Client => {
                if self.offline {
                    "Sem conexão com o computador principal.".to_owned()
                } else if self.last_sync_finished.is_some() {
                    format!("Conectado ao computador principal em {}.", saved.host_url)
                } else {
                    format!("Usando o computador principal em {}.", saved.host_url)
                }
            }
            IntranetMode::SharedFolder => format!(
                "Pasta compartilhada: {}.",
                plural(saved.folder_paths().len(), "pasta", "pastas")
            ),
        };
        let (health, tone) = if conflicts > 0 {
            (
                plural(conflicts, "edição em conflito", "edições em conflito"),
                Tone::Danger,
            )
        } else if saved.mode == IntranetMode::Local {
            ("Só neste computador".to_owned(), Tone::Neutral)
        } else if outbox > 0 {
            (
                plural(outbox, "alteração a enviar", "alterações a enviar"),
                Tone::Warn,
            )
        } else if self.sync_in_flight {
            ("Sincronizando…".to_owned(), Tone::Info)
        } else if saved.mode == IntranetMode::Host {
            if self.server.is_some() {
                ("Disponível".to_owned(), Tone::Ok)
            } else {
                ("Parado".to_owned(), Tone::Warn)
            }
        } else if self.offline {
            let text = if saved.mode == IntranetMode::SharedFolder {
                "Pasta fora de alcance"
            } else {
                "Sem conexão"
            };
            (text.to_owned(), Tone::Warn)
        } else {
            ("Em dia".to_owned(), Tone::Ok)
        };
        let last = if saved.mode.queues_changes() && !saved.last_sync_at.trim().is_empty() {
            let when = crate::labels::datetime(&saved.last_sync_at);
            Some(match crate::labels::elapsed(&saved.last_sync_at) {
                Some(ago) => format!("Última sincronização: {when} ({ago})."),
                None => format!("Última sincronização: {when}."),
            })
        } else {
            None
        };
        widgets::card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(&sentence).font(theme::font_strong(theme::SIZE_BODY)),
                    )
                    .wrap(),
                );
                widgets::pill(ui, health, tone);
            });
            if let Some(last) = &last {
                widgets::small_muted(ui, last);
            }
            if saved.mode.queues_changes() {
                widgets::small_muted(ui, crate::folder_health::NOT_SYNCED);
            }
            let can_sync = match saved.mode {
                IntranetMode::SharedFolder => {
                    !self.sync_in_flight && !saved.folder_files.is_empty()
                }
                IntranetMode::Client => !self.sync_in_flight,
                _ => false,
            };
            if saved.mode.queues_changes() {
                ui.add_space(theme::S2);
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(
                            can_sync,
                            widgets::secondary(format!("{} Sincronizar agora", theme::icon::SYNC)),
                        )
                        .on_hover_text("Sincroniza agora com o que está salvo na configuração.")
                        .clicked()
                    {
                        self.error = false;
                        self.message = "Sincronizando…".into();
                        self.request_full_sync();
                        *refresh_needed = self.refresh_client(store, db_path);
                    }
                    if self.sync_in_flight {
                        ui.spinner();
                        widgets::small_muted(
                            ui,
                            if self.sync_step.is_empty() {
                                "sincronizando…"
                            } else {
                                self.sync_step.as_str()
                            },
                        );
                    }
                });
            }
        });
        ui.add_space(theme::S3);
        if saved.mode == IntranetMode::Client {
            self.replace_confirmation_block(ui, store, db_path, refresh_needed);
        }
    }

    /// The question that waits for the person before this library is
    /// replaced by another history (folders being joined, a main computer
    /// that went back to an older copy).
    fn replace_confirmation_block(
        &mut self,
        ui: &mut egui::Ui,
        store: &mut Store,
        db_path: &std::path::Path,
        refresh_needed: &mut bool,
    ) {
        use crate::theme::{self, icon};
        use crate::widgets;
        let Some(text) = self.replace_confirmation.clone() else {
            return;
        };
        soft_note(ui, widgets::Tone::Warn, icon::WARNING, &text);
        let bad_copy = self.replace_bad_copy;
        ui.horizontal(|ui| {
            let label = if bad_copy {
                "Substituir mesmo assim"
            } else {
                "Substituir o acervo deste computador e sincronizar"
            };
            if ui.add(widgets::danger(label)).clicked() {
                self.allow_replace_next = true;
                self.accept_bad_copy_next = bad_copy;
                self.replace_confirmation = None;
                self.replace_bad_copy = false;
                self.request_full_sync();
                *refresh_needed = self.refresh_client(store, db_path);
            }
            if ui.add(widgets::secondary("Cancelar")).clicked() {
                self.replace_confirmation = None;
                self.replace_bad_copy = false;
            }
        });
        ui.add_space(theme::S3);
    }

    /// The "Salvar configuração" action, shared by every mode.
    fn save_configuration(
        &mut self,
        store: &mut Store,
        db_path: &std::path::Path,
        refresh_needed: &mut bool,
    ) {
        match self.save_draft(store) {
            Ok(()) => {
                self.error = false;
                self.message = "Configuração salva.".into();
                if self.draft.mode != IntranetMode::Host && self.server.is_some() {
                    self.server = None;
                    self.message
                        .push_str(" Este computador deixou de estar disponível para a equipe.");
                }
                if self.draft.mode.queues_changes() {
                    self.last_sync_request = None;
                    *refresh_needed = self.refresh_client(store, db_path);
                }
            }
            Err(e) => {
                self.error = true;
                self.message = e.to_string();
            }
        }
    }

    /// Text for the status bar while a synchronization runs.
    pub fn sync_step(&self) -> &str {
        &self.sync_step
    }

    pub fn folder_mode(&self, store: &Store) -> bool {
        store
            .load_intranet_config()
            .is_ok_and(|cfg| cfg.mode == IntranetMode::SharedFolder)
    }

    /// Changes made here and not yet carried to the folders.
    pub fn unsent_folder_changes(&self, store: &Store) -> usize {
        if !self.folder_mode(store) {
            return 0;
        }
        store
            .offline_outbox_status()
            .map(|(count, _)| count)
            .unwrap_or(0)
    }

    pub fn host_running(&self) -> bool {
        self.server.is_some()
    }

    /// Non-blocking: collects the outcome of the previous background sync and,
    /// when due, posts the next request. Returns true when the library changed.
    pub fn refresh_client(&mut self, store: &mut Store, db_path: &std::path::Path) -> bool {
        if self.transport_off || store.transport_off() {
            return false;
        }
        let Ok(cfg) = store.load_intranet_config() else {
            return false;
        };
        if !cfg.mode.queues_changes() {
            self.offline = false;
            self.sync_in_flight = false;
            self.sync_step.clear();
            return false;
        }
        let mut changed = false;
        if let Some(worker) = &self.sync {
            if let Some(step) = worker.progress.try_iter().last() {
                self.sync_step = step;
            }
            match worker.outcomes.try_recv() {
                Ok(outcome) => {
                    self.sync_in_flight = false;
                    self.apply_sync_outcome(store, &cfg, outcome);
                    changed = matches!(self.last_sync_finished, Some((_, true)));
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.sync = None;
                    self.sync_in_flight = false;
                }
            }
        }
        // The folders are checked seldom (a cloud client has to carry the
        // file anyway); the host over HTTP every few seconds, as before.
        let interval = if cfg.mode == IntranetMode::SharedFolder {
            FOLDER_SYNC_INTERVAL
        } else {
            SYNC_INTERVAL
        };
        let elapsed = self.last_sync_request.map(|at| at.elapsed());
        // After a failed exchange (folder out of reach, passphrase,
        // copy not arrived yet) the five-minute rhythm returns: retrying
        // would read the whole file again for nothing.
        let changes_waiting = cfg.mode == IntranetMode::SharedFolder
            && !self.offline
            && elapsed.is_some_and(|e| e >= FOLDER_CHANGE_MIN_GAP)
            && store.offline_outbox_status().is_ok_and(|(count, newest)| {
                count > 0
                    && chrono::DateTime::parse_from_rfc3339(&newest).is_ok_and(|t| {
                        chrono::Utc::now().signed_duration_since(t)
                            >= chrono::Duration::from_std(FOLDER_CHANGE_QUIET).unwrap_or_default()
                    })
            });
        let due = elapsed.is_none_or(|e| e >= interval) || changes_waiting;
        if self.replace_confirmation.is_some() && !self.manual_sync {
            // Waiting for the person's decision: no automatic retries.
            return changed;
        }
        if !self.sync_in_flight && due {
            if self.sync.is_none() {
                match SyncWorker::start(db_path.to_path_buf(), self.repaint.clone()) {
                    Ok(worker) => self.sync = Some(worker),
                    Err(e) => {
                        // Counted as an attempt, so the next one waits too.
                        self.last_sync_request = Some(Instant::now());
                        self.offline = true;
                        self.status_summary = e.to_string();
                        return false;
                    }
                }
            }
            if let Some(worker) = &self.sync {
                let force = std::mem::take(&mut self.force_next_sync);
                let manual = std::mem::take(&mut self.manual_sync);
                let request = SyncRequest {
                    force_full: force,
                    manual,
                    folder_key: Some(self.draft.folder_key.clone()).filter(|k| !k.is_empty()),
                    allow_replace: std::mem::take(&mut self.allow_replace_next),
                    accept_bad_copy: std::mem::take(&mut self.accept_bad_copy_next),
                };
                if worker.requests.send(request).is_ok() {
                    self.sync_in_flight = true;
                    self.sync_step = "Iniciando…".into();
                    self.last_sync_request = Some(Instant::now());
                } else {
                    self.sync = None;
                }
            }
        }
        changed
    }

    fn apply_sync_outcome(
        &mut self,
        store: &mut Store,
        cfg: &IntranetConfig,
        outcome: SyncOutcome,
    ) {
        let conflicts = store.list_sync_conflicts().map(|v| v.len()).unwrap_or(0);
        let outbox = store.list_offline_outbox().map(|v| v.len()).unwrap_or(0);
        self.sync_step.clear();
        // The file changed (or could not): what is beside it is listed again,
        // by the worker; the last result stays on the card meanwhile.
        self.scan_invalid = true;
        self.refresh_draft_bookkeeping(store);
        if cfg.mode == IntranetMode::SharedFolder {
            match outcome.result {
                Ok(done) => {
                    self.offline = false;
                    self.replace_confirmation = None;
                    self.last_sync_finished = Some((Instant::now(), done.changed));
                    self.last_summary = done.summary.clone();
                    let when = store
                        .load_intranet_config()
                        .map(|c| crate::labels::datetime(&c.last_sync_at))
                        .unwrap_or_default();
                    self.status_summary =
                        format!("Pasta compartilhada • {} • {}", done.summary, when);
                    if outcome.manual {
                        self.error = false;
                        self.message = format!("Sincronização concluída: {}.", done.summary);
                    }
                    if !done.notes.is_empty() {
                        self.sticky_warning = Some(done.notes.join(" "));
                    }
                }
                Err(error) => {
                    self.offline = true;
                    self.last_sync_finished = Some((Instant::now(), false));
                    if let Some(rest) = error.strip_prefix(CONFIRM_BAD_COPY) {
                        self.replace_confirmation = Some(rest.trim().to_owned());
                        self.replace_bad_copy = true;
                        self.status_summary =
                            "Pasta compartilhada • a cópia de segurança não é boa: aguardando sua decisão (ver Ajustes ▸ Equipe e sincronização)"
                                .into();
                        self.error = false;
                        self.message.clear();
                    } else if let Some(rest) = error.strip_prefix("[confirmar-substituicao] ") {
                        self.replace_confirmation = Some(rest.to_owned());
                        self.status_summary =
                            "Pasta compartilhada • aguardando sua confirmação (ver Ajustes ▸ Equipe e sincronização)"
                                .into();
                        self.error = false;
                        self.message.clear();
                    } else {
                        let mut extras = format!(
                            " • {} aguardando envio",
                            plural(outbox, "alteração", "alterações")
                        );
                        if conflicts > 0 {
                            extras.push_str(&format!(
                                " • ⚠ {}",
                                plural(conflicts, "conflito de edição", "conflitos de edição")
                            ));
                        }
                        self.status_summary =
                            format!("Pasta compartilhada fora de alcance{extras}");
                        if outcome.manual {
                            self.error = true;
                            self.message = format!("Não foi possível sincronizar agora: {error}");
                        }
                    }
                }
            }
            return;
        }
        match outcome.result {
            Ok(SyncDone {
                changed,
                summary,
                notes,
            }) => {
                if !notes.is_empty() {
                    self.sticky_warning = Some(notes.join(" "));
                }
                self.offline = false;
                store.note_host_reachability(true);
                self.last_sync_finished = Some((Instant::now(), changed));
                let mut suffix = String::new();
                if !summary.is_empty() {
                    suffix.push_str(&format!(" • {}", summary.trim_end_matches('.')));
                }
                if conflicts > 0 {
                    suffix.push_str(&format!(
                        " • ⚠ {} para decidir",
                        plural(conflicts, "conflito de edição", "conflitos de edição")
                    ));
                }
                if outbox > 0 {
                    suffix.push_str(&format!(
                        " • {} a enviar",
                        plural(outbox, "alteração", "alterações")
                    ));
                }
                self.status_summary = format!(
                    "Conectado ao computador principal ({}) • você: {} • sincronizado agora{suffix}",
                    cfg.host_url, cfg.member_name
                );
                if outcome.manual {
                    self.error = false;
                    self.message = if summary.is_empty() {
                        "Acervo sincronizado com o computador principal.".into()
                    } else {
                        format!("Acervo sincronizado com o computador principal. {summary}")
                    };
                }
            }
            Err(error) if error.starts_with(CONFIRM_BAD_COPY) => {
                // Nothing was replaced: the safety copy is not a good one.
                self.last_sync_finished = Some((Instant::now(), false));
                self.replace_confirmation = Some(
                    error
                        .strip_prefix(CONFIRM_BAD_COPY)
                        .unwrap_or(&error)
                        .trim()
                        .to_owned(),
                );
                self.replace_bad_copy = true;
                self.error = false;
                self.message.clear();
            }
            Err(error) if error.starts_with(CONFIRM_REPLACE) => {
                // The main computer answered: it is its history that broke
                // with this copy. Nothing was sent or replaced.
                self.offline = false;
                store.note_host_reachability(true);
                self.last_sync_finished = Some((Instant::now(), false));
                self.replace_confirmation = Some(
                    error
                        .strip_prefix(CONFIRM_REPLACE)
                        .unwrap_or(&error)
                        .trim()
                        .to_owned(),
                );
                self.status_summary = format!(
                    "Computador principal ({}) • aguardando sua confirmação (ver Ajustes ▸ Equipe e sincronização)",
                    cfg.host_url
                );
                self.error = false;
                self.message.clear();
            }
            Err(error) => {
                self.offline = true;
                store.note_host_reachability(false);
                self.last_sync_finished = Some((Instant::now(), false));
                let mut extras = format!(
                    " • trabalhando neste computador ({} aguardando envio)",
                    plural(outbox, "alteração", "alterações")
                );
                if conflicts > 0 {
                    extras.push_str(&format!(
                        " • ⚠ {}",
                        plural(conflicts, "conflito de edição", "conflitos de edição")
                    ));
                }
                self.status_summary = format!(
                    "Computador principal fora de alcance ({}){extras}",
                    cfg.host_url
                );
                if outcome.manual {
                    self.error = true;
                    self.message = format!("Não foi possível sincronizar agora: {error}");
                }
            }
        }
    }

    pub fn banner_text(&self, store: &Store) -> String {
        let Ok(cfg) = store.load_intranet_config() else {
            return "Acervo local • conteúdo protegido para este usuário do Windows".into();
        };
        let conflicts = store.list_sync_conflicts().map(|v| v.len()).unwrap_or(0);
        let outbox = store.list_offline_outbox().map(|v| v.len()).unwrap_or(0);
        let mut badge = String::new();
        if conflicts > 0 {
            badge.push_str(&format!(
                " • ⚠ {} aguardando decisão (abra Ajustes ▸ Equipe e sincronização)",
                plural(conflicts, "edição em conflito", "edições em conflito")
            ));
        } else if outbox > 0 && cfg.mode == IntranetMode::Client {
            badge.push_str(&format!(
                " • {} a enviar quando o computador principal voltar a responder",
                plural(outbox, "alteração", "alterações")
            ));
        }
        match cfg.mode {
            IntranetMode::SharedFolder => {
                if !self.status_summary.is_empty() {
                    format!("{}{badge}", self.status_summary)
                } else {
                    let pending = if outbox > 0 {
                        format!(" • {} a enviar", plural(outbox, "alteração", "alterações"))
                    } else {
                        String::new()
                    };
                    format!(
                        "Pasta compartilhada ({}) • revisão {}{pending}{badge}",
                        plural(cfg.folder_paths().len(), "pasta", "pastas"),
                        cfg.synced_revision
                    )
                }
            }
            IntranetMode::Local => format!(
                "Acervo local ({}) • conteúdo protegido para este usuário do Windows{badge}",
                cfg.member_name
            ),
            IntranetMode::Host => {
                let rev = store.cabinet_revision().unwrap_or(0);
                if let Some(srv) = &self.server {
                    format!(
                        "Computador principal ativo ({}) • Integrante: {} • Revisão #{rev}{badge}",
                        srv.local_addr(),
                        cfg.member_name
                    )
                } else {
                    format!(
                        "Computador principal configurado (parado) • Integrante: {} • Revisão #{rev}{badge}",
                        cfg.member_name
                    )
                }
            }
            IntranetMode::Client => {
                if !self.status_summary.is_empty() {
                    self.status_summary.clone()
                } else {
                    format!(
                        "Computador principal configurado: {} • Integrante: {}{badge}",
                        cfg.host_url, cfg.member_name
                    )
                }
            }
        }
    }

    /// The team and synchronization settings in their own window.
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        store: &mut Store,
        db_path: &std::path::Path,
    ) -> bool {
        if !self.open {
            return false;
        }
        let mut open = self.open;
        let mut refresh_needed = false;

        egui::Window::new("Equipe e sincronização")
            .open(&mut open)
            .default_size([720.0, 740.0])
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("team-window-scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        refresh_needed = self.ui(ui, store, db_path);
                    });
            });

        self.open = open;
        refresh_needed
    }

    /// The same content, drawn in place (the Ajustes area embeds it).
    /// Returns true when the library changed.
    pub fn ui(&mut self, ui: &mut egui::Ui, store: &mut Store, db_path: &std::path::Path) -> bool {
        use crate::theme::{self, icon};
        use crate::widgets::{self, Tone};
        if let Some(warning) = self.sticky_warning.clone() {
            soft_note(ui, Tone::Warn, icon::WARNING, &warning);
            if ui.add(widgets::quiet("Entendi")).clicked() {
                self.sticky_warning = None;
            }
        }
        if self.transport_off {
            widgets::small_muted(
                ui,
                "Este acervo está aberto só para olhar: nesta janela ele não sincroniza nem atende outros computadores, seja qual for a configuração guardada. Ele volta a sincronizar só quando passar a ser o acervo em uso deste computador.",
            );
        }
        if !self.loaded {
            if let Ok(cfg) = store.load_intranet_config() {
                self.draft = cfg;
                self.loaded = true;
            }
        }
        let mut refresh_needed = false;

        #[cfg(feature = "shots")]
        if self.shots_conflicts {
            self.conflicts_card(ui, store, db_path, &mut refresh_needed);
            return refresh_needed;
        }

        self.state_card(ui, store, db_path, &mut refresh_needed);
        let dirty = self.has_unsaved_draft(store);

        ui.horizontal_wrapped(|ui| {
            widgets::small_muted(ui, "A equipe trabalha no mesmo acervo usando um dos computadores do gabinete como principal, na rede interna.");
            crate::help_ui::help(ui, "Nada vai para a nuvem. Cada computador guarda a sua cópia protegida do acervo e conversa com o principal pela rede interna, com um código de acesso do gabinete.");
        });
        ui.add_space(theme::S2);

        widgets::card(ui, |ui| {
            widgets::field_label(ui, "Seu nome na equipe");
            ui.add(
                egui::TextEdit::singleline(&mut self.draft.member_name)
                    .desired_width(ui.available_width().min(420.0)),
            )
            .on_hover_text(
                "Aparece no histórico de alterações e como responsável ao assumir tarefas.",
            );
        });
        ui.add_space(theme::S3);

        widgets::card(ui, |ui| {
            widgets::section(ui, "Como este computador trabalha");
            ui.add_space(theme::S2);
            let modes = [
                (
                    IntranetMode::Local,
                    "Só neste computador",
                    "O Ponte usa só o acervo deste computador.",
                ),
                (
                    IntranetMode::Host,
                    "Computador principal",
                    "Os outros computadores se conectam a este.",
                ),
                (
                    IntranetMode::Client,
                    "Conectar ao computador principal",
                    "Usa o acervo do computador principal.",
                ),
                (
                    IntranetMode::SharedFolder,
                    "Pasta compartilhada",
                    "Meus computadores trocam o acervo por pastas.",
                ),
            ];
            let current = self.draft.mode;
            let mut chosen = None;
            if ui.available_width() >= 680.0 {
                for pair in modes.chunks(2) {
                    ui.columns(2, |columns| {
                        for (column, (mode, title, line)) in columns.iter_mut().zip(pair) {
                            if option_card(column, current == *mode, title, line) {
                                chosen = Some(*mode);
                            }
                        }
                    });
                    ui.add_space(theme::S1);
                }
            } else {
                for (mode, title, line) in modes {
                    if option_card(ui, current == mode, title, line) {
                        chosen = Some(mode);
                    }
                    ui.add_space(theme::S1);
                }
            }
            if let Some(mode) = chosen {
                self.draft.mode = mode;
            }
        });
        ui.add_space(theme::S3);

        match self.draft.mode {
            IntranetMode::SharedFolder => {
                self.shared_folder_section(ui, store, db_path, &mut refresh_needed);
            }
            IntranetMode::Local => {
                widgets::card(ui, |ui| {
                    widgets::section(ui, "Só neste computador");
                    ui.add_space(theme::S1);
                    ui.label("Neste modo, o Ponte opera apenas no acervo deste computador.");
                    if self.server.is_some() {
                        ui.add_space(theme::S2);
                        if ui
                            .add(widgets::secondary("Parar serviço do computador principal"))
                            .clicked()
                        {
                            self.server = None;
                            self.message = "Serviço do computador principal encerrado.".into();
                            self.error = false;
                        }
                    }
                });
                ui.add_space(theme::S3);
                ui.horizontal(|ui| {
                    if ui.add(widgets::primary("Salvar configuração")).clicked() {
                        self.save_configuration(store, db_path, &mut refresh_needed);
                    }
                    if dirty {
                        widgets::pill(ui, "Não salvo", Tone::Warn);
                    }
                });
            }
            IntranetMode::Host => {
                let port = self
                    .draft
                    .bind_addr
                    .rsplit_once(':')
                    .and_then(|(_, p)| p.parse::<u16>().ok())
                    .unwrap_or(DEFAULT_PORT);
                let hints = local_intranet_hints(port);
                let saved_token = store
                    .load_intranet_config()
                    .map(|c| c.cabinet_token)
                    .unwrap_or_default();
                widgets::card(ui, |ui| {
                    widgets::section(ui, "Este computador como principal");
                    ui.add_space(theme::S2);
                    ui.checkbox(
                        &mut self.draft.auto_start_host,
                        "Ficar disponível para a equipe sempre que o Ponte abrir",
                    );
                    ui.add_space(theme::S2);
                    ui.horizontal_wrapped(|ui| {
                        if let Some(srv) = &self.server {
                            widgets::pill(
                                ui,
                                format!("Disponível para a equipe em {}", srv.local_addr()),
                                Tone::Ok,
                            );
                            if ui.add(widgets::secondary("Parar")).clicked() {
                                self.server = None;
                                self.message = "Este computador deixou de estar disponível para a equipe.".into();
                                self.error = false;
                            }
                        } else if ui
                            .add_enabled(
                                !self.transport_off,
                                widgets::primary("Salvar e ficar disponível agora"),
                            )
                            .clicked()
                        {
                            match self.save_draft(store) {
                                Ok(()) => match HostServer::start(db_path.to_path_buf(), &self.draft.bind_addr) {
                                    Ok(srv) => {
                                        self.message = format!(
                                            "Disponível em {}. Copie o código de conexão e envie aos colegas.",
                                            srv.local_addr()
                                        );
                                        self.error = false;
                                        self.server = Some(srv);
                                    }
                                    Err(e) => {
                                        self.message = e.to_string();
                                        self.error = true;
                                    }
                                },
                                Err(e) => {
                                    self.message = e.to_string();
                                    self.error = true;
                                }
                            }
                        }
                        if ui
                            .add(widgets::secondary(format!("{} Copiar código de conexão", icon::COPY)))
                            .on_hover_text("Um texto único com endereço e chave. Os colegas colam no Ponte deles em Ajustes ▸ Equipe e sincronização.")
                            .clicked()
                        {
                            let addr = hints.first().cloned().unwrap_or_else(|| format!("http://127.0.0.1:{port}"));
                            let code = connection_code(&addr, &self.draft.cabinet_token);
                            ui.ctx().copy_text(format!(
                                "Código de conexão do Ponte (gabinete):\n{code}\n\nNo seu Ponte: Ajustes ▸ Equipe e sincronização ▸ “Conectar ao computador principal” ▸ cole o código."
                            ));
                            self.message = if self.draft.cabinet_token.trim() != saved_token.trim() && self.server.is_some() {
                                "Código copiado com a nova chave. Atenção: até você salvar, o computador principal ainda aceita só a chave anterior.".into()
                            } else {
                                "Código de conexão copiado. Envie aos colegas por um canal seguro.".into()
                            };
                            self.error = false;
                        }
                        if ui.add(widgets::secondary("Salvar configuração")).clicked() {
                            self.save_configuration(store, db_path, &mut refresh_needed);
                        }
                        if dirty {
                            widgets::pill(ui, "Não salvo", Tone::Warn);
                        }
                    });
                    if hints.len() > 1 {
                        ui.add_space(theme::S1);
                        widgets::small_muted(
                            ui,
                            format!(
                                "Endereços deste computador na rede: {}",
                                hints.join("  ou  ")
                            ),
                        );
                    }
                    ui.add_space(theme::S2);
                    soft_note(
                        ui,
                        Tone::Info,
                        icon::INFO,
                        &format!("Se os outros computadores não conseguirem conectar, peça ao suporte para liberar a porta {port} do Firewall do Windows neste computador, só para a rede interna."),
                    )
                    .on_hover_text("Comando para quem administra o computador:\nnetsh advfirewall firewall add rule name=\"Ponte\" dir=in action=allow protocol=TCP localport=PORTA profile=private,domain".replace("PORTA", &port.to_string()));
                    ui.add_space(theme::S2);
                    egui::CollapsingHeader::new("Mais opções")
                        .id_salt("host-advanced")
                        .show(ui, |ui| {
                            widgets::field_label(ui, "Endereço de escuta");
                            ui.add(
                                egui::TextEdit::singleline(&mut self.draft.bind_addr)
                                    .desired_width(ui.available_width().min(360.0)),
                            )
                            .on_hover_text("IP:porta onde este computador atende a equipe. 0.0.0.0 significa todas as redes deste computador.");
                            ui.add_space(theme::S2);
                            widgets::field_label(ui, "Chave do gabinete");
                            ui.horizontal(|ui| {
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.draft.cabinet_token)
                                        .password(!self.show_token)
                                        .desired_width(300.0),
                                );
                                ui.checkbox(&mut self.show_token, "Mostrar");
                                if ui.add(widgets::secondary("Gerar nova chave")).clicked() {
                                    self.draft.cabinet_token = generate_token();
                                }
                            });
                            if self.draft.cabinet_token.trim() != saved_token.trim() {
                                soft_note(
                                    ui,
                                    Tone::Warn,
                                    icon::WARNING,
                                    "Ao salvar a nova chave, todos os colegas precisarão colar um novo código de conexão.",
                                );
                            }
                        });
                    egui::CollapsingHeader::new("Como funciona")
                        .id_salt("host-how")
                        .show(ui, |ui| {
                            widgets::small_muted(ui, "Os outros computadores do gabinete se conectam a este pela rede interna, com o código de conexão.");
                            widgets::small_muted(ui, "Se este computador for desligado, qualquer outro já conectado pode assumir como principal. Cada computador conectado mantém uma cópia completa e protegida do acervo.");
                        });
                });
            }
            IntranetMode::Client => {
                widgets::card(ui, |ui| {
                    ui.horizontal(|ui| {
                        widgets::section(ui, "Conectar ao computador principal");
                        crate::help_ui::help(ui, "O que você importa ou edita aqui vai para o computador principal. Se ele estiver desligado, fica salvo neste computador e é enviado quando a conexão voltar.");
                    });
                    ui.add_space(theme::S2);
                    widgets::field_label(ui, "Código de conexão");
                    ui.horizontal(|ui| {
                        let width = (ui.available_width() - 130.0).max(160.0);
                        ui.add(
                            egui::TextEdit::singleline(&mut self.connection_code_input)
                                .hint_text("cole aqui o código recebido (ponte://conectar?…)")
                                .desired_width(width),
                        );
                        if ui.add(widgets::secondary("Usar código")).clicked() {
                            match parse_connection_code(&self.connection_code_input) {
                                Some((host, key)) => {
                                    self.draft.host_url = host;
                                    self.draft.cabinet_token = key;
                                    self.connection_code_input.clear();
                                    match ping_host_from(store, &self.draft) {
                                        Ok((_, host_member, docs, _)) => {
                                            self.message = format!(
                                                "Código válido: computador principal de {host_member}, com {}. Clique em “Salvar e sincronizar acervo agora” para começar.",
                                                plural(docs, "documento", "documentos")
                                            );
                                            self.error = false;
                                            self.offline = false;
                                        }
                                        Err(e) => {
                                            self.message = format!("O código foi lido, mas o computador principal não respondeu: {e}");
                                            self.error = true;
                                        }
                                    }
                                }
                                None => {
                                    self.message = "Código não reconhecido. Peça ao colega do computador principal para copiar de novo em Ajustes ▸ Equipe e sincronização ▸ “Copiar código de conexão”.".into();
                                    self.error = true;
                                }
                            }
                        }
                    });
                    ui.add_space(theme::S2);
                    egui::CollapsingHeader::new("Informar endereço e chave separadamente")
                        .id_salt("client-advanced")
                        .show(ui, |ui| {
                            widgets::field_label(ui, "Endereço do computador principal");
                            ui.add(
                                egui::TextEdit::singleline(&mut self.draft.host_url)
                                    .desired_width(ui.available_width().min(360.0)),
                            )
                            .on_hover_text("Ex.: http://192.168.1.10:7878");
                            ui.add_space(theme::S2);
                            widgets::field_label(ui, "Chave do gabinete");
                            ui.horizontal(|ui| {
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.draft.cabinet_token)
                                        .password(!self.show_token)
                                        .desired_width(300.0),
                                );
                                ui.checkbox(&mut self.show_token, "Mostrar");
                            });
                        });
                });
                ui.add_space(theme::S3);
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(
                            !self.sync_in_flight,
                            widgets::primary(format!("{} Salvar e sincronizar acervo agora", icon::SYNC)),
                        )
                        .clicked()
                    {
                        match self.save_draft(store) {
                            Ok(()) => {
                                self.error = false;
                                self.message = "Sincronizando com o computador principal…".into();
                                self.request_full_sync();
                                refresh_needed = self.refresh_client(store, db_path);
                            }
                            Err(e) => {
                                self.error = true;
                                self.message = e.to_string();
                            }
                        }
                    }
                    if ui.add(widgets::secondary("Testar conexão")).clicked() {
                        let url = self.draft.host_url.clone();
                        match ping_host_from(store, &self.draft) {
                            Ok((_, host_member, docs, tasks)) => {
                                self.connection_test = Some((
                                    url,
                                    true,
                                    format!(
                                        "Conexão feita com o computador principal (de {host_member}: {} e {}).",
                                        plural(docs, "documento", "documentos"),
                                        plural(tasks, "tarefa", "tarefas")
                                    ),
                                ));
                                self.offline = false;
                            }
                            Err(e) => {
                                self.connection_test = Some((
                                    url,
                                    false,
                                    format!(
                                        "Não foi possível conectar: {}. Confira se o computador principal está ligado com o Ponte aberto, se o endereço e a chave estão certos e se os dois computadores estão na mesma rede.",
                                        e.to_string().trim_end_matches('.')
                                    ),
                                ));
                            }
                        }
                    }
                    if ui.add(widgets::secondary("Salvar configuração")).clicked() {
                        self.save_configuration(store, db_path, &mut refresh_needed);
                    }
                    if dirty {
                        widgets::pill(ui, "Não salvo", Tone::Warn);
                    }
                    if self.sync_in_flight {
                        ui.spinner();
                        widgets::small_muted(ui, "sincronizando…");
                    }
                });
                if let Some((url, ok, text)) = &self.connection_test {
                    if *url == self.draft.host_url {
                        ui.add_space(theme::S2);
                        let (tone, glyph) = if *ok {
                            (Tone::Ok, icon::CHECK)
                        } else {
                            (Tone::Danger, icon::ERROR)
                        };
                        soft_note(ui, tone, glyph, text);
                    }
                }
            }
        }

        if !self.message.is_empty() {
            ui.add_space(theme::S3);
            let tone = if self.error { Tone::Danger } else { Tone::Info };
            let (fg, bg) = tone.colors();
            let mut close = false;
            egui::Frame::new()
                .fill(bg)
                .corner_radius(egui::CornerRadius::same(theme::RADIUS))
                .inner_margin(egui::Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    // `horizontal` fixes the row to its content's height.
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new(if self.error { icon::ERROR } else { icon::INFO })
                                .size(18.0)
                                .color(fg),
                        );
                        let text_width = (ui.available_width() - 36.0).max(80.0);
                        ui.scope(|ui| {
                            ui.set_max_width(text_width);
                            ui.add(
                                egui::Label::new(egui::RichText::new(&self.message).color(fg))
                                    .wrap(),
                            );
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if widgets::icon_button(ui, icon::CLOSE, "Fechar o aviso").clicked() {
                                close = true;
                            }
                        });
                    });
                });
            if close {
                self.message.clear();
            }
        }

        let outbox = store.list_offline_outbox().unwrap_or_default();
        self.conflicts_card(ui, store, db_path, &mut refresh_needed);

        if !outbox.is_empty() {
            ui.add_space(theme::S3);
            widgets::card(ui, |ui| {
                ui.horizontal(|ui| {
                    widgets::section(ui, "Alterações a enviar");
                    widgets::pill(ui, outbox.len().to_string(), Tone::Info);
                });
                ui.add_space(theme::S1);
                ui.label(format!(
                    "Alterações feitas neste computador enquanto o computador principal estava desligado ({}). Serão enviadas automaticamente quando a conexão voltar.",
                    outbox.len()
                ));
                ui.add_space(theme::S2);
                egui::ScrollArea::vertical()
                    .id_salt("offline_outbox_scroll")
                    .max_height(140.0)
                    // Never squeezed below its own height by the page around it.
                    .min_scrolled_height(140.0)
                    .show(ui, |ui| {
                        for (index, entry) in outbox.iter().enumerate() {
                            if index > 0 {
                                ui.separator();
                            }
                            ui.horizontal_wrapped(|ui| {
                                ui.label(&entry.label);
                                widgets::small_muted(
                                    ui,
                                    format!(
                                        "{} por {}",
                                        crate::labels::datetime(&entry.created_at),
                                        entry.actor
                                    ),
                                );
                            });
                        }
                    });
            });
        }

        ui.add_space(theme::S3);
        widgets::card(ui, |ui| {
            ui.collapsing("Histórico recente de atividade da equipe", |ui| match store
                .list_team_events(30)
            {
                Ok(events) => {
                    if events.is_empty() {
                        widgets::muted(ui, "Nenhuma atividade registrada ainda.");
                    }
                    egui::ScrollArea::vertical()
                        .max_height(200.0)
                        .min_scrolled_height(200.0)
                        .show(ui, |ui| {
                            for (index, ev) in events.into_iter().enumerate() {
                                if index > 0 {
                                    ui.separator();
                                }
                                ui.horizontal_wrapped(|ui| {
                                    widgets::small_muted(
                                        ui,
                                        crate::labels::datetime(&ev.created_at),
                                    );
                                    ui.label(
                                        egui::RichText::new(&ev.actor)
                                            .font(theme::font_strong(theme::SIZE_BODY)),
                                    );
                                    ui.label(&ev.details);
                                });
                            }
                        });
                }
                Err(e) => {
                    widgets::muted(ui, format!("Não foi possível ler o histórico: {e}"));
                }
            });
        });
        refresh_needed
    }
}

/// "Alteração de Servidor A, ...": where the change came from, in words.
pub fn conflict_origin_text(
    mode: IntranetMode,
    conflict: &SyncConflict,
    origin: ConflictOrigin,
) -> String {
    let who = if conflict.actor.trim().is_empty() {
        String::new()
    } else {
        format!(" de {}", conflict.actor.trim())
    };
    let date = crate::labels::datetime(&conflict.created_at);
    match (origin, mode) {
        (ConflictOrigin::Folder, _) => format!(
            "Alteração{who} recebida pela pasta compartilhada; o conflito foi percebido em {date}."
        ),
        (ConflictOrigin::ThisComputer, IntranetMode::SharedFolder) => {
            format!("Alteração{who} feita neste computador; o conflito foi percebido em {date}.")
        }
        (ConflictOrigin::ThisComputer, _) => format!(
            "Alteração{who} feita sem conexão neste computador; o conflito foi percebido em {date}."
        ),
    }
}

/// Whether the two sides of this kind of change can be compared field by field.
#[cfg(feature = "desktop")]
fn comparable_conflict(mutation: &IntranetMutation) -> bool {
    matches!(
        mutation,
        IntranetMutation::SaveNote { .. }
            | IntranetMutation::SaveTask { .. }
            | IntranetMutation::SaveWorkContext { .. }
            | IntranetMutation::SaveSaiopAttendance { .. }
            | IntranetMutation::SaveResource { .. }
            | IntranetMutation::SaveResourceUse { .. }
            | IntranetMutation::SaveCategory { .. }
            | IntranetMutation::SaveProject { .. }
    )
}

#[cfg(feature = "desktop")]
type ConflictAction = Option<(i64, ConflictResolution, bool)>;

/// The state a card was in when the person picked a choice: a choice made in
/// one state is dropped when the card turns into another (a synchronization
/// can block the item or make both sides equal in between).
#[cfg(feature = "desktop")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CardKind {
    Ordinary,
    Blocked,
    Equal,
    Unresolved,
}

#[cfg(feature = "desktop")]
impl IntranetPanel {
    fn conflict_mode(&self, store: &Store) -> IntranetMode {
        #[cfg(feature = "shots")]
        if let Some(mode) = self.shots_mode {
            return mode;
        }
        store
            .load_intranet_config()
            .map(|cfg| cfg.mode)
            .unwrap_or_default()
    }

    /// The card "Edições em conflito": one block per item, with what it is,
    /// where it came from and only the choices that can work.
    fn conflicts_card(
        &mut self,
        ui: &mut egui::Ui,
        store: &mut Store,
        db_path: &std::path::Path,
        refresh_needed: &mut bool,
    ) {
        use crate::theme;
        use crate::widgets::{self, Tone};
        let all = store.conflict_views().unwrap_or_default();
        #[cfg(feature = "shots")]
        let skip = self.shots_skip;
        #[cfg(not(feature = "shots"))]
        let skip = 0;
        let views: Vec<&ConflictView> = all.iter().skip(skip).collect();
        if views.is_empty() {
            return;
        }
        let mode = self.conflict_mode(store);
        let infos: Vec<ConflictInfo> = views.iter().map(|v| v.info.clone()).collect();
        let groups = group_conflicts(&infos);
        let mut action: ConflictAction = None;
        let mut dismiss: Option<(i64, Vec<i64>)> = None;
        ui.add_space(theme::S3);
        widgets::card(ui, |ui| {
            ui.horizontal(|ui| {
                widgets::section(ui, "Edições em conflito");
                widgets::pill(ui, views.len().to_string(), Tone::Danger);
            });
            ui.add_space(theme::S1);
            ui.label(ConflictWords::intro(mode, views.len()));
            ui.add_space(theme::S2);
            for group in &groups {
                self.conflict_group(ui, mode, &views, group, &mut action, &mut dismiss);
                ui.add_space(theme::S2);
            }
        });

        if let Some((last_id, ids)) = dismiss {
            match store.dismiss_earlier_conflicts(last_id, &ids) {
                Ok(count) => {
                    self.error = false;
                    self.message = if count == 1 {
                        "1 aviso anterior dispensado.".to_owned()
                    } else {
                        format!("{count} avisos anteriores dispensados.")
                    };
                    self.last_sync_request = None;
                    let _ = self.refresh_client(store, db_path);
                }
                Err(error) => {
                    self.error = true;
                    let info = views.iter().find(|v| v.info.id == last_id).map(|v| &v.info);
                    self.message = explain_resolve_error(mode, info, &error.to_string());
                }
            }
            *refresh_needed = true;
        }
        if let Some((id, resolution, quiet)) = action {
            let Some(view) = views.iter().find(|v| v.conflict.id == id) else {
                return;
            };
            match store.resolve_sync_conflict(id, resolution) {
                Ok(()) => {
                    self.error = false;
                    self.message = if quiet {
                        "Aviso encerrado. Nada mudou no acervo.".to_owned()
                    } else {
                        ConflictWords::new(mode, view.info.origin)
                            .done(resolution)
                            .to_owned()
                    };
                    self.last_sync_request = None;
                    let _ = self.refresh_client(store, db_path);
                    *refresh_needed = true;
                }
                Err(error) => {
                    self.error = true;
                    self.message =
                        explain_resolve_error(mode, Some(&view.info), &error.to_string());
                    *refresh_needed = true;
                }
            }
        }
    }

    fn conflict_group(
        &mut self,
        ui: &mut egui::Ui,
        mode: IntranetMode,
        views: &[&ConflictView],
        group: &[usize],
        action: &mut ConflictAction,
        dismiss: &mut Option<(i64, Vec<i64>)>,
    ) {
        use crate::theme::{self, icon};
        use crate::widgets::{self, Tone};
        let Some(&last) = group.last() else {
            return;
        };
        let last_id = views[last].conflict.id;
        if group.len() == 1 && self.pending_dismiss.is_some_and(|(id, _)| id == last_id) {
            self.pending_dismiss = None;
        }
        egui::Frame::new()
            .fill(theme::c().sunken)
            .corner_radius(egui::CornerRadius::same(theme::RADIUS))
            .inner_margin(egui::Margin::same(12))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                if group.len() == 1 {
                    self.conflict_item(ui, mode, views[last], None, true, action);
                    return;
                }
                // A series: same kind of change, item, origin and device, so
                // the last one is the final state.
                let head = &views[last].info;
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        egui::RichText::new(&head.title).font(theme::font_strong(theme::SIZE_BODY)),
                    );
                    widgets::pill(ui, format!("{} alterações", group.len()), Tone::Info);
                });
                if !head.document_line.is_empty() {
                    widgets::small_muted(ui, head.document_line.clone());
                }
                widgets::small_muted(
                    ui,
                    "A última alteração é a que vale; as anteriores podem ser dispensadas.",
                );
                if let Some(block) = &head.block {
                    ui.add_space(theme::S1);
                    soft_note(ui, Tone::Warn, icon::WARNING, &block_note(block, head.noun));
                    if block.can_open_trash() {
                        ui.add_space(theme::S1);
                        if ui
                            .add(widgets::primary(format!("{} Abrir a Lixeira", icon::TRASH)))
                            .clicked()
                        {
                            self.open_trash = true;
                        }
                    }
                }
                ui.add_space(theme::S1);
                let earlier = group.len() - 1;
                if self.pending_dismiss == Some((last_id, group.len())) {
                    soft_note(
                        ui,
                        Tone::Warn,
                        icon::WARNING,
                        &if earlier == 1 {
                            "Dispensar a alteração anterior? Ela será descartada e nada muda no acervo; só a última continua para você decidir.".to_owned()
                        } else {
                            format!("Dispensar as {earlier} alterações anteriores? Elas serão descartadas e nada muda no acervo; só a última continua para você decidir.")
                        },
                    );
                    ui.add_space(theme::S1);
                    ui.horizontal(|ui| {
                        if ui.add(widgets::primary("Confirmar")).clicked() {
                            *dismiss = Some((
                                last_id,
                                group[..earlier]
                                    .iter()
                                    .map(|i| views[*i].conflict.id)
                                    .collect(),
                            ));
                            self.pending_dismiss = None;
                        }
                        if ui.add(widgets::secondary("Cancelar")).clicked() {
                            self.pending_dismiss = None;
                        }
                    });
                } else if ui
                    .add(widgets::secondary("Dispensar as anteriores…"))
                    .on_hover_text("Descarta os avisos das alterações mais antigas deste item; a última continua na lista.")
                    .clicked()
                {
                    self.pending_dismiss = Some((last_id, group.len()));
                }
                for (position, index) in group.iter().enumerate() {
                    ui.add_space(theme::S2);
                    egui::Frame::new()
                        .fill(theme::c().surface)
                        .corner_radius(egui::CornerRadius::same(theme::RADIUS))
                        .inner_margin(egui::Margin::same(12))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            self.conflict_item(
                                ui,
                                mode,
                                views[*index],
                                Some(position + 1),
                                false,
                                action,
                            );
                        });
                }
            });
    }

    /// One conflict: what it is, where it came from, the differences and the
    /// choices that can work. `ordinal` is its place in a series;
    /// `block_note_here` says whether a blocked item explains itself on this
    /// card (a series explains it once, on top).
    fn conflict_item(
        &mut self,
        ui: &mut egui::Ui,
        mode: IntranetMode,
        view: &ConflictView,
        ordinal: Option<usize>,
        block_note_here: bool,
        action: &mut ConflictAction,
    ) {
        use crate::theme::{self, icon};
        use crate::widgets::{self, Tone};
        let conflict = &view.conflict;
        let info = &view.info;
        let words = ConflictWords::new(mode, info.origin);
        let differences = &view.differences;
        let both_sides = differences
            .iter()
            .filter(|d| d.changed_by() == "pelos dois lados")
            .count();
        let one_side = differences.len() - both_sides;
        match ordinal {
            None => {
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(&info.title).font(theme::font_strong(theme::SIZE_BODY)),
                    )
                    .wrap(),
                );
                if !info.document_line.is_empty() {
                    ui.add(egui::Label::new(egui::RichText::new(&info.document_line)).wrap());
                }
            }
            Some(n) => {
                ui.label(
                    egui::RichText::new(format!("{n}ª alteração"))
                        .font(theme::font_strong(theme::SIZE_BODY)),
                );
                ui.add(egui::Label::new(egui::RichText::new(&view.change_text)).wrap());
            }
        }
        widgets::small_muted(ui, conflict_origin_text(mode, conflict, info.origin));
        ui.add_space(theme::S2);

        // Waiting for a synchronization: nothing can be told or chosen.
        if info.waiting_sync {
            soft_note(ui, Tone::Warn, icon::WARNING, &waiting_sync_note(mode));
            return;
        }
        let kind = if conflict.unresolved || info.reapply_unsafe {
            CardKind::Unresolved
        } else if info.block.is_some() {
            CardKind::Blocked
        } else if info.equal {
            CardKind::Equal
        } else {
            CardKind::Ordinary
        };
        let comparable = comparable_conflict(&conflict.mutation);
        if !differences.is_empty() {
            egui::Grid::new(("conflict-diff", conflict.id))
                .striped(true)
                .num_columns(4)
                .spacing([theme::S3, theme::S1])
                .max_col_width(220.0)
                .show(ui, |ui| {
                    for head in [
                        "Campo",
                        words.other_column(),
                        words.mine_column(),
                        "Alterado",
                    ] {
                        widgets::field_label(ui, head);
                    }
                    ui.end_row();
                    for d in differences {
                        ui.label(
                            egui::RichText::new(&d.label)
                                .font(theme::font_strong(theme::SIZE_BODY)),
                        );
                        ui.add(
                            egui::Label::new(if d.host.is_empty() {
                                "(vazio)"
                            } else {
                                &d.host
                            })
                            .wrap(),
                        );
                        ui.add(
                            egui::Label::new(if d.local.is_empty() {
                                "(vazio)"
                            } else {
                                &d.local
                            })
                            .wrap(),
                        );
                        widgets::small_muted(ui, words.changed_by(d.changed_by()));
                        ui.end_row();
                    }
                });
            ui.add_space(theme::S2);
        } else if kind == CardKind::Equal {
            ui.label("As duas alterações são iguais: não há o que escolher.");
            ui.add_space(theme::S2);
        } else if kind == CardKind::Ordinary && comparable {
            widgets::small_muted(ui, "O Ponte não encontrou diferenças nos campos mostrados, mas não pôde garantir que as duas versões são iguais. Confira antes de escolher.");
            ui.add_space(theme::S2);
        }
        if info.unchecked {
            soft_note(
                ui,
                Tone::Warn,
                icon::WARNING,
                "Não foi possível conferir agora se o item ainda está no acervo. Se a escolha falhar, o Ponte explicará o motivo.",
            );
            ui.add_space(theme::S2);
        }
        let quiet = kind != CardKind::Ordinary;
        // A choice made when the card was in another state is dropped.
        let mut pending_here = self.pending_resolution.filter(|(id, _)| *id == conflict.id);
        if pending_here.is_some() && self.pending_card != Some(kind) {
            self.pending_resolution = None;
            self.pending_card = None;
            pending_here = None;
        }
        let choose = |panel: &mut Self, resolution: ConflictResolution| {
            panel.pending_resolution = Some((conflict.id, resolution));
            panel.pending_card = Some(kind);
        };
        match pending_here {
            Some((_, resolution)) => {
                let description = match kind {
                    CardKind::Equal => {
                        "Encerrar o aviso: as duas alterações são iguais e nada muda no acervo."
                            .to_owned()
                    }
                    CardKind::Blocked | CardKind::Unresolved => {
                        "Dispensar o aviso: a alteração não será aplicada e nada muda no acervo."
                            .to_owned()
                    }
                    CardKind::Ordinary => words.confirmation(resolution, one_side, both_sides),
                };
                soft_note(ui, Tone::Warn, icon::WARNING, &description);
                ui.add_space(theme::S1);
                ui.horizontal(|ui| {
                    if ui.add(widgets::primary("Confirmar")).clicked() {
                        *action = Some((conflict.id, resolution, quiet));
                        self.pending_resolution = None;
                        self.pending_card = None;
                    }
                    if ui.add(widgets::secondary("Cancelar")).clicked() {
                        self.pending_resolution = None;
                        self.pending_card = None;
                    }
                });
            }
            None if kind == CardKind::Blocked => {
                if let Some(block) = &info.block {
                    if block_note_here {
                        soft_note(ui, Tone::Warn, icon::WARNING, &block_note(block, info.noun));
                        ui.add_space(theme::S1);
                    }
                    ui.horizontal_wrapped(|ui| {
                        if block_note_here
                            && block.can_open_trash()
                            && ui
                                .add(widgets::primary(format!("{} Abrir a Lixeira", icon::TRASH)))
                                .clicked()
                        {
                            self.open_trash = true;
                        }
                        if ui
                            .add(widgets::secondary("Dispensar o aviso"))
                            .on_hover_text(
                                "Descarta esta alteração e encerra o aviso. Nada muda no acervo.",
                            )
                            .clicked()
                        {
                            choose(self, ConflictResolution::KeepHost);
                        }
                    });
                }
            }
            None if kind == CardKind::Unresolved => {
                if let Some(edit) = crate::renumber::manual_edit_in(conflict) {
                    // What the person wrote is not lost with the notice: it is
                    // here to be read and copied.
                    ui.add(egui::Label::new(egui::RichText::new(&conflict.reason)).wrap());
                    ui.add_space(theme::S1);
                    widgets::field_label(
                        ui,
                        &format!(
                            "Texto da edição do registro “{}” (número {} neste computador)",
                            edit.title, edit.number
                        ),
                    );
                    egui::ScrollArea::vertical()
                        .id_salt(("refused-edit-text", conflict.id))
                        .max_height(180.0)
                        .show(ui, |ui| {
                            ui.add(egui::Label::new(&edit.text).wrap().selectable(true));
                        });
                    ui.add_space(theme::S1);
                    if ui
                        .add(widgets::secondary("Copiar o texto"))
                        .on_hover_text("Copia o texto da edição para a área de transferência.")
                        .clicked()
                    {
                        ui.ctx().copy_text(edit.text.clone());
                    }
                    ui.add_space(theme::S1);
                    widgets::small_muted(
                        ui,
                        if edit.deleted {
                            "O registro foi excluído. O texto fica aqui caso ainda seja necessário: copie-o, se quiser, ou dispense o aviso."
                        } else {
                            "Esta edição não será aplicada por número, para não cair em outro registro. Cole o texto no registro certo e, depois, dispense o aviso."
                        },
                    );
                } else if let Some(text) = old_copy_change(conflict) {
                    // A change of an old copy (format 8) that was not
                    // replayed: what it carried, to be read and copied.
                    widgets::small_muted(
                        ui,
                        "Esta alteração foi feita numa versão anterior do Ponte depois que a pasta foi atualizada e não foi aplicada. Refaça-a no lugar certo, se ainda for preciso, e dispense o aviso.",
                    );
                    egui::ScrollArea::vertical()
                        .id_salt(("old-copy-change", conflict.id))
                        .max_height(180.0)
                        .show(ui, |ui| {
                            ui.add(egui::Label::new(text).wrap().selectable(true));
                        });
                    if ui.add(widgets::secondary("Copiar o texto")).clicked() {
                        ui.ctx().copy_text(text.to_owned());
                    }
                } else {
                    widgets::small_muted(ui, "Esta alteração dependia de um item criado sem conexão que não chegou ao acervo da equipe. Ela não pode ser reaplicada: refaça-a, se ainda for necessária, e dispense o aviso.");
                }
                ui.add_space(theme::S1);
                if ui.add(widgets::secondary("Dispensar o aviso")).clicked() {
                    choose(self, ConflictResolution::KeepHost);
                }
            }
            None if kind == CardKind::Equal => {
                if ui.add(widgets::primary("Encerrar o aviso")).clicked() {
                    choose(self, ConflictResolution::KeepHost);
                }
            }
            None => {
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add(widgets::secondary("Combinar as duas versões…"))
                        .on_hover_text(words.merge_hover())
                        .clicked()
                    {
                        choose(self, ConflictResolution::Merge);
                    }
                    if ui
                        .add(widgets::secondary(words.keep_mine_button()))
                        .on_hover_text(words.keep_mine_hover())
                        .clicked()
                    {
                        choose(self, ConflictResolution::KeepLocal);
                    }
                    if ui
                        .add(widgets::secondary(words.keep_other_button()))
                        .on_hover_text(words.keep_other_hover())
                        .clicked()
                    {
                        choose(self, ConflictResolution::KeepHost);
                    }
                });
            }
        }
    }
}

/// A short note in a soft-coloured frame: icon and text.
#[cfg(feature = "desktop")]
fn soft_note(
    ui: &mut egui::Ui,
    tone: crate::widgets::Tone,
    icon: &str,
    text: &str,
) -> egui::Response {
    let (fg, bg) = tone.colors();
    egui::Frame::new()
        .fill(bg)
        .corner_radius(egui::CornerRadius::same(crate::theme::RADIUS))
        .inner_margin(egui::Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(icon).size(18.0).color(fg));
                ui.add(egui::Label::new(egui::RichText::new(text).color(fg)).wrap());
            });
        })
        .response
}

/// One way of working: a card with a radio, the chosen one tinted and
/// outlined. Returns true when it was clicked.
#[cfg(feature = "desktop")]
fn option_card(ui: &mut egui::Ui, selected: bool, title: &str, line: &str) -> bool {
    use crate::theme;
    let p = theme::c();
    let (fill, stroke) = if selected {
        (p.primary_soft, egui::Stroke::new(1.5, p.primary))
    } else {
        (p.surface, egui::Stroke::new(1.0, p.outline))
    };
    let response = egui::Frame::new()
        .fill(fill)
        .stroke(stroke)
        .corner_radius(egui::CornerRadius::same(theme::RADIUS))
        .inner_margin(egui::Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_min_height(38.0);
            ui.horizontal(|ui| {
                let (dot, _) = ui.allocate_exact_size(egui::vec2(20.0, 20.0), egui::Sense::hover());
                let center = egui::pos2(dot.center().x, dot.top() + 10.0);
                let ring = if selected { p.primary } else { p.muted };
                ui.painter()
                    .circle_stroke(center, 8.0, egui::Stroke::new(1.5, ring));
                if selected {
                    ui.painter().circle_filled(center, 4.5, p.primary);
                }
                ui.vertical(|ui| {
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(title).font(theme::font_strong(theme::SIZE_BODY)),
                        )
                        .selectable(false),
                    );
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(line)
                                .size(theme::SIZE_SMALL)
                                .color(p.muted),
                        )
                        .selectable(false),
                    );
                });
            });
        })
        .response;
    // Reachable with Tab; Space or Enter chooses it, and the focus shows.
    let choice = ui
        .interact(
            response.rect,
            ui.auto_id_with(("team-mode", title)),
            egui::Sense::click(),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if choice.has_focus() {
        crate::widgets::outline(ui, choice.rect.expand(2.0), p.primary);
    }
    choice.clicked()
}

/// N3a2: the synchronization worker tries the update again (tests only).
#[cfg(all(test, feature = "desktop"))]
#[path = "n3a2_sync_tests.rs"]
mod n3a2_sync_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::sample_capture;

    #[test]
    fn a_request_part_must_arrive_before_its_deadline() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let mut sender = TcpStream::connect(address).unwrap();
        let (accepted, _) = listener.accept().unwrap();
        sender.write_all(b"POST").unwrap();
        let mut reader = DeadlineReader {
            stream: accepted,
            deadline: Instant::now() + Duration::from_secs(5),
        };
        let mut buf = [0u8; 16];
        assert_eq!(reader.read(&mut buf).unwrap(), 4, "bytes in time are read");
        // Nothing else arrives: the read gives up when the part is due, not
        // after a fixed timeout per byte.
        reader.deadline = Instant::now() + Duration::from_millis(200);
        let started = Instant::now();
        let error = reader.read(&mut buf).unwrap_err();
        assert!(
            matches!(
                error.kind(),
                std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
            ),
            "{error:?}"
        );
        assert!(started.elapsed() < Duration::from_secs(3));
        reader.deadline = Instant::now() - Duration::from_millis(1);
        assert_eq!(
            reader.read(&mut buf).unwrap_err().kind(),
            std::io::ErrorKind::TimedOut
        );
    }

    #[test]
    fn debug_output_of_the_configuration_hides_the_secrets() {
        let config = IntranetConfig {
            cabinet_token: "ponte-chave-secreta".into(),
            folder_key: "senha-da-pasta".into(),
            member_name: "SERVIDOR-A".into(),
            ..IntranetConfig::default()
        };
        let shown = format!("{config:?}");
        assert!(
            shown.contains("SERVIDOR-A") && shown.contains("<oculto>"),
            "{shown}"
        );
        assert!(
            !shown.contains("ponte-chave-secreta") && !shown.contains("senha-da-pasta"),
            "{shown}"
        );
    }

    #[test]
    fn host_and_client_sync_mutations_detect_conflicts_and_support_failover() {
        let dir = tempfile::tempdir().unwrap();
        let host_db_path = dir.path().join("host.sqlite3");
        let client_db_path = dir.path().join("client.sqlite3");

        let token = generate_token();
        let mut host_store = Store::open(&host_db_path).unwrap();
        let mut host_cfg = IntranetConfig {
            mode: IntranetMode::Host,
            member_name: "CARLO_ANFITRIAO".into(),
            bind_addr: "127.0.0.1:0".into(),
            host_url: "http://127.0.0.1:7878".into(),
            cabinet_token: token.clone(),
            auto_start_host: true,
            synced_revision: 0,
            last_sync_at: String::new(),
            ..IntranetConfig::default()
        };
        host_store.save_intranet_config(&host_cfg).unwrap();

        let mut server = HostServer::start(host_db_path.clone(), "127.0.0.1:0").unwrap();
        let bound_url = format!("http://{}", server.local_addr());
        host_cfg.bind_addr = server.local_addr().to_string();
        host_store.save_intranet_config(&host_cfg).unwrap();

        let mut client_store = Store::open(&client_db_path).unwrap();
        let client_cfg = IntranetConfig {
            mode: IntranetMode::Client,
            member_name: "MARIA_CLIENTE".into(),
            bind_addr: "127.0.0.1:0".into(),
            host_url: bound_url.clone(),
            cabinet_token: token.clone(),
            auto_start_host: false,
            synced_revision: 0,
            last_sync_at: String::new(),
            ..IntranetConfig::default()
        };
        client_store.save_intranet_config(&client_cfg).unwrap();

        // 1. Client imports a document with a PDF bundle through the Host!
        let mut capture = sample_capture();
        let pdf_url = "https://www.sigadoc.mt.gov.br/arquivos/teste.pdf".to_owned();
        capture.references.push(crate::model::DocumentReference {
            label: "PDF Intranet".into(),
            url: pdf_url.clone(),
            kind: "attachment".into(),
        });
        let pdf_input = FileInput {
            url: pdf_url,
            data_base64: STANDARD.encode(include_bytes!("../tests/fixtures/document.pdf")),
        };
        let receipt = client_store.import_bundle(&capture, &[pdf_input]).unwrap();
        assert!(!receipt.duplicate);

        // Both Host and Client have the document, task, and PDF encrypted in their respective stores!
        assert_eq!(host_store.list_documents("").unwrap().len(), 1);
        assert_eq!(client_store.list_documents("").unwrap().len(), 1);
        let files = client_store.list_files(receipt.capture_id).unwrap();
        assert_eq!(files.len(), 1);
        assert!(client_store
            .pdf_bytes(files[0].id, receipt.capture_id)
            .unwrap()
            .starts_with(b"%PDF-"));

        // 1b. Client attaches a file through the Host; both keep it sealed and
        // the client receives the bytes with the snapshot (hash-checked).
        let owner = crate::attachments::Owner::Document(receipt.document_id);
        let attachment_id = client_store
            .add_attachment(
                owner,
                "despacho.txt",
                "foto do despacho",
                b"texto do despacho\n",
            )
            .unwrap();
        let host_list = host_store.list_attachments(owner).unwrap();
        assert_eq!(host_list.len(), 1);
        assert_eq!(host_list[0].id, attachment_id);
        assert_eq!(host_list[0].added_by, "MARIA_CLIENTE");
        let client_list = client_store.list_attachments(owner).unwrap();
        assert_eq!(client_list.len(), 1);
        assert_eq!(client_list[0].description, "foto do despacho");
        assert_eq!(
            client_store.attachment_bytes(attachment_id).unwrap().1,
            b"texto do despacho\n"
        );
        client_store
            .update_attachment_description(attachment_id, "despacho assinado")
            .unwrap();
        assert_eq!(
            host_store.list_attachments(owner).unwrap()[0].description,
            "despacho assinado"
        );
        // Trash through the host hides it on both sides; restore brings it back.
        let target = TrashTarget {
            kind: TrashKind::Attachment,
            id: attachment_id,
        };
        client_store.trash_item(target.clone()).unwrap();
        assert!(host_store.list_attachments(owner).unwrap().is_empty());
        assert!(client_store.list_attachments(owner).unwrap().is_empty());
        client_store.restore_item(target).unwrap();
        assert_eq!(client_store.list_attachments(owner).unwrap().len(), 1);
        // Limits are enforced by the host with the same guidance.
        let big = vec![b'a'; crate::attachments::MAX_ATTACHMENT_BYTES + 1];
        let refused = client_store
            .add_attachment(owner, "grande.txt", "", &big)
            .unwrap_err()
            .to_string();
        assert!(refused.contains("8 MB"), "{refused}");

        // 2. Optimistic Concurrency Control on Task (while online):
        // Both Host and Client load Task #1 at version 0.
        let mut client_task = client_store.list_tasks().unwrap().remove(0);
        let base_ver = client_store
            .item_version("task", client_task.id)
            .unwrap()
            .version;

        // Host updates the task first (version becomes 1):
        let mut host_task = host_store.list_tasks().unwrap().remove(0);
        host_task.title = "Atualizada pelo Anfitrião".into();
        host_task.assignee = "CARLO_ANFITRIAO".into();
        host_store
            .save_task_checked(&host_task, Some(base_ver))
            .unwrap();

        // Client tries to save using stale `base_ver` while online -> must be rejected with conflict error!
        client_task.title = "Edição concorrente desatualizada".into();
        let conflict = client_store.save_task_checked(&client_task, Some(base_ver));
        assert!(conflict.is_err());
        assert!(conflict
            .unwrap_err()
            .to_string()
            .contains("Conflito de edição simultânea"));

        // Client syncs, sees Host's update, and saves on top of the new version (version 1 -> 2):
        assert!(client_store.sync_from_host(false).unwrap());
        let mut synced_task = client_store.list_tasks().unwrap().remove(0);
        assert_eq!(synced_task.title, "Atualizada pelo Anfitrião");
        assert_eq!(synced_task.assignee, "CARLO_ANFITRIAO");
        let new_ver = client_store
            .item_version("task", synced_task.id)
            .unwrap()
            .version;
        assert_eq!(new_ver, 1);

        synced_task.notes = "Complementado por Servidor A após revisão".into();
        synced_task.assignee = "MARIA_CLIENTE".into();
        client_store
            .save_task_checked(&synced_task, Some(new_ver))
            .unwrap();
        assert_eq!(
            host_store.list_tasks().unwrap()[0].notes,
            "Complementado por Servidor A após revisão"
        );

        // 3. Offline work while Host is stopped + Mutual Sync + Conflict Detection & Merge!
        server.stop();
        assert!(client_store.sync_from_host(false).is_err());

        // Client continues working normally while Host is offline:
        // (a) Client edits the document note twice while offline (coalesced in outbox keeping initial base version 0):
        client_store
            .save_note(
                receipt.document_id,
                "Primeira anotação offline de Servidor A",
            )
            .unwrap();
        client_store
            .save_note(
                receipt.document_id,
                "Parecer técnico elaborado por Servidor A offline",
            )
            .unwrap();
        assert_eq!(
            client_store
                .load_document(receipt.document_id)
                .unwrap()
                .note,
            "Parecer técnico elaborado por Servidor A offline"
        );
        // (b) Client creates a new task while offline (no conflict):
        let mut offline_new_task = Task::new(receipt.document_id);
        offline_new_task.title = "Diligência criada por Servidor A sem servidor".into();
        offline_new_task.assignee = "MARIA_CLIENTE".into();
        client_store.save_task(&offline_new_task).unwrap();
        assert_eq!(client_store.list_offline_outbox().unwrap().len(), 2);

        // Meanwhile, on the Host PC (before reconnecting), Servidor B also edits the same document's note!
        host_store
            .save_note(
                receipt.document_id,
                "Despacho urgente registrado por Servidor B no Anfitrião",
            )
            .unwrap();

        // Now Host comes back online!
        let mut server2 = HostServer::start(host_db_path.clone(), "127.0.0.1:0").unwrap();
        let mut reconnected_cfg = client_store.load_intranet_config().unwrap();
        reconnected_cfg.host_url = format!("http://{}", server2.local_addr());
        client_store.save_intranet_config(&reconnected_cfg).unwrap();

        // Client triggers mutual sync (`sync_from_host`):
        // - `offline_new_task` has no conflict and is pushed to Host automatically!
        // - `save_note` collides with Servidor B's concurrent edit on Host and is moved to `offline_conflicts`!
        assert!(client_store.sync_from_host(false).unwrap());
        assert_eq!(client_store.list_offline_outbox().unwrap().len(), 0);
        assert_eq!(host_store.list_tasks().unwrap().len(), 2);
        assert!(host_store
            .list_tasks()
            .unwrap()
            .iter()
            .any(|t| t.title == "Diligência criada por Servidor A sem servidor"));

        let conflicts = client_store.list_sync_conflicts().unwrap();
        assert_eq!(conflicts.len(), 1);
        assert!(conflicts[0].item_label.contains("Notas do documento"));
        assert!(conflicts[0]
            .local_summary
            .contains("Parecer técnico elaborado por Servidor A offline"));
        assert!(conflicts[0]
            .host_summary
            .contains("Despacho urgente registrado por Servidor B no Anfitrião"));

        // Servidor A chooses to MERGE both versions (`ConflictResolution::Merge`):
        client_store
            .resolve_sync_conflict(conflicts[0].id, ConflictResolution::Merge)
            .unwrap();
        assert_eq!(client_store.list_sync_conflicts().unwrap().len(), 0);

        let merged_host_note = host_store.load_document(receipt.document_id).unwrap().note;
        let merged_client_note = client_store
            .load_document(receipt.document_id)
            .unwrap()
            .note;
        assert_eq!(merged_host_note, merged_client_note);
        assert!(
            merged_host_note.contains("Despacho urgente registrado por Servidor B no Anfitrião")
        );
        assert!(merged_host_note.contains("Parecer técnico elaborado por Servidor A offline"));
        server2.stop();

        // 4. Contingency failover: Client switches to Host mode and continues seamlessly!
        let mut failover_cfg = client_store.load_intranet_config().unwrap();
        failover_cfg.mode = IntranetMode::Host;
        failover_cfg.bind_addr = "127.0.0.1:0".into();
        client_store.save_intranet_config(&failover_cfg).unwrap();
        client_store
            .save_note(
                receipt.document_id,
                "Nota gravada após assumir como Anfitrião",
            )
            .unwrap();
        assert_eq!(
            client_store
                .load_document(receipt.document_id)
                .unwrap()
                .note,
            "Nota gravada após assumir como Anfitrião"
        );

        // 5. Verify no plaintext markers leak in either SQLite database file on disk:
        host_store
            .conn
            .execute_batch("PRAGMA wal_checkpoint(FULL);")
            .unwrap();
        client_store
            .conn
            .execute_batch("PRAGMA wal_checkpoint(FULL);")
            .unwrap();
        for db_file in [&host_db_path, &client_db_path] {
            let raw = std::fs::read(db_file).unwrap();
            for secret in [
                token.as_str(),
                "CARLO_ANFITRIAO",
                "MARIA_CLIENTE",
                "Complementado por Servidor A",
                "Parecer técnico elaborado por Servidor A offline",
                "Diligência criada por Servidor A sem servidor",
                capture.title.as_str(),
            ] {
                assert!(
                    !raw.windows(secret.len()).any(|w| w == secret.as_bytes()),
                    "Plaintext leaked on disk: {secret}"
                );
            }
        }
    }

    fn folder_config(member: &str, files: Vec<String>) -> IntranetConfig {
        IntranetConfig {
            mode: IntranetMode::SharedFolder,
            member_name: member.into(),
            folder_files: files,
            folder_key: "senha-de-teste-123".into(),
            ..IntranetConfig::default()
        }
    }

    #[test]
    fn a_save_in_folder_mode_is_queued_without_blaming_a_main_computer() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("Drive").join("ponte-sync.ponte");
        let mut store = Store::open(&dir.path().join("a.sqlite3")).unwrap();
        store
            .save_intranet_config(&folder_config("Casa", vec![file.display().to_string()]))
            .unwrap();
        let document = store
            .import_capture(&crate::model::sample_capture())
            .unwrap()
            .document_id;
        let before = store.list_offline_outbox().unwrap().len();
        store.take_offline_queued();

        store
            .save_note(document, "Nota em pasta compartilhada")
            .unwrap();

        assert!(store.list_offline_outbox().unwrap().len() > before);
        assert_eq!(
            store.take_offline_queued(),
            0,
            "o aviso de computador principal fora de alcance não vale para a pasta compartilhada"
        );
    }

    #[test]
    fn a_folder_copy_overwritten_from_an_old_base_heals_from_the_guard_copy() {
        let dir = tempfile::tempdir().unwrap();
        let drive = dir.path().join("Drive").join("ponte-sync.ponte");
        std::fs::create_dir_all(drive.parent().unwrap()).unwrap();
        let files = vec![drive.display().to_string()];
        let reporter = crate::ai::Reporter::silent();
        let key = "senha-de-teste-123";
        let sync = |store: &mut Store| {
            let cfg = store.load_intranet_config().unwrap();
            store.sync_with_folders(&cfg, key, false, &reporter)
        };

        // A: two documents and the first copy; B joins.
        let mut a = Store::open(&dir.path().join("a.sqlite3")).unwrap();
        a.save_intranet_config(&folder_config("Casa", files.clone()))
            .unwrap();
        let one = a.import_capture(&crate::model::sample_capture()).unwrap();
        let mut other = crate::model::sample_capture();
        other.request_id = uuid::Uuid::new_v4().to_string();
        other.document_number = "SEFAZ-PRO-2026/00999".into();
        other.source_url = other.source_url.replace("00001", "00999");
        let two = a.import_capture(&other).unwrap();
        sync(&mut a).unwrap();
        let mut b = Store::open(&dir.path().join("b.sqlite3")).unwrap();
        b.save_intranet_config(&folder_config("Celular", files.clone()))
            .unwrap();
        sync(&mut b).unwrap();
        let old_copy = std::fs::read(&drive).unwrap();

        // 1. Same revision: A writes a note; B, from a cached (old) copy,
        // writes another one over it.
        a.save_note(one.document_id, "Nota de A").unwrap();
        sync(&mut a).unwrap();
        std::fs::write(&drive, &old_copy).unwrap();
        b.save_note(two.document_id, "Nota de B").unwrap();
        sync(&mut b).unwrap();
        let report = sync(&mut a).unwrap();
        assert_eq!(
            report.conflicts,
            0,
            "{:?}",
            a.list_sync_conflicts().unwrap()
        );
        assert_eq!(a.load_document(one.document_id).unwrap().note, "Nota de A");
        assert_eq!(a.load_document(two.document_id).unwrap().note, "Nota de B");
        sync(&mut b).unwrap();
        assert_eq!(
            b.load_document(one.document_id).unwrap().note,
            "Nota de A",
            "A's note came back to the folder"
        );

        // 2. Two revisions behind: A writes twice, B overwrites from an even
        // older copy. Before, A waited forever; now it merges.
        let older = std::fs::read(&drive).unwrap();
        a.save_note(one.document_id, "A, segunda").unwrap();
        sync(&mut a).unwrap();
        a.save_note(one.document_id, "A, terceira").unwrap();
        sync(&mut a).unwrap();
        std::fs::write(&drive, &older).unwrap();
        // B's own guard copy is as old as that file here.
        b.save_note(two.document_id, "B, segunda").unwrap();
        sync(&mut b).unwrap();
        sync(&mut a).unwrap();
        assert_eq!(
            a.load_document(one.document_id).unwrap().note,
            "A, terceira"
        );
        assert_eq!(a.load_document(two.document_id).unwrap().note, "B, segunda");

        // 3. Only the cloud lagging: the folder shows an older copy with
        // nothing new in it. A waits, as before.
        let lagging = std::fs::read(&drive).unwrap();
        a.save_note(one.document_id, "A, quarta").unwrap();
        sync(&mut a).unwrap();
        std::fs::write(&drive, &lagging).unwrap();
        let error = sync(&mut a).unwrap_err().to_string();
        assert!(error.contains("ainda não recebeu"), "{error}");
        assert_eq!(a.load_document(one.document_id).unwrap().note, "A, quarta");
    }

    #[test]
    fn two_computers_exchange_the_library_through_folders_and_reconcile_conflicts() {
        let dir = tempfile::tempdir().unwrap();
        let drive = dir.path().join("Drive").join("ponte-sync.ponte");
        let pen = dir.path().join("Pendrive").join("ponte-sync.ponte");
        std::fs::create_dir_all(drive.parent().unwrap()).unwrap();
        let files = vec![drive.display().to_string(), pen.display().to_string()];
        let reporter = crate::ai::Reporter::silent();
        let key = "senha-de-teste-123";

        // Computer A: a document with an attachment, then the first copy.
        let mut a = Store::open(&dir.path().join("a.sqlite3")).unwrap();
        a.save_intranet_config(&folder_config("Casa", files.clone()))
            .unwrap();
        let cfg_a = a.load_intranet_config().unwrap();
        let receipt = a.import_capture(&crate::model::sample_capture()).unwrap();
        a.add_attachment(
            crate::attachments::Owner::Document(receipt.document_id),
            "oficio.pdf",
            "cópia",
            b"%PDF-1.4 anexo sintetico",
        )
        .unwrap();
        a.save_note(receipt.document_id, "Nota inicial").unwrap();
        assert_eq!(
            a.list_offline_outbox().unwrap().len(),
            3,
            "every change queued for the folders"
        );
        let report = a.sync_with_folders(&cfg_a, key, false, &reporter).unwrap();
        assert!(report.created);
        assert_eq!(
            report.written_to.len(),
            1,
            "the pen drive folder does not exist yet"
        );
        assert_eq!(report.unreachable.len(), 1);
        assert!(a.list_offline_outbox().unwrap().is_empty());
        let header = crate::sharedfolder::read_header(&drive).unwrap().unwrap();
        assert!(header.revision > 0);
        let cfg_a = a.load_intranet_config().unwrap();
        assert_eq!(cfg_a.synced_revision, header.revision);
        assert!(!cfg_a.folder_lineage.is_empty());

        // Computer B joins with an empty library: receives everything.
        let mut b = Store::open(&dir.path().join("b.sqlite3")).unwrap();
        b.save_intranet_config(&folder_config("Trabalho", files.clone()))
            .unwrap();
        let cfg_b = b.load_intranet_config().unwrap();
        let report = b.sync_with_folders(&cfg_b, key, false, &reporter).unwrap();
        assert!(report.changed);
        assert_eq!(b.list_documents("").unwrap().len(), 1);
        let detail = b.load_document(receipt.document_id).unwrap();
        assert_eq!(detail.note, "Nota inicial");
        let attachments = b
            .list_attachments(crate::attachments::Owner::Document(receipt.document_id))
            .unwrap();
        assert_eq!(attachments.len(), 1);
        assert_eq!(
            b.attachment_bytes(attachments[0].id).unwrap().1,
            b"%PDF-1.4 anexo sintetico"
        );
        assert!(
            b.sync_with_folders(&b.load_intranet_config().unwrap(), key, false, &reporter)
                .unwrap()
                .written_to
                .is_empty(),
            "up to date: nothing rewritten"
        );

        // Wrong password and a copy of another library are refused.
        assert!(b
            .sync_with_folders(&cfg_b, "outra-senha-999", false, &reporter)
            .is_err());

        // Both edit the same note; B also adds a task. B syncs first.
        b.save_note(receipt.document_id, "Nota inicial\nAcréscimo do trabalho")
            .unwrap();
        let mut task = crate::tasks::Task::new(receipt.document_id);
        task.title = "Tarefa criada no trabalho".into();
        b.save_task(&task).unwrap();
        a.save_note(receipt.document_id, "Nota inicial\nAcréscimo de casa")
            .unwrap();
        let cfg_b = b.load_intranet_config().unwrap();
        let report = b.sync_with_folders(&cfg_b, key, false, &reporter).unwrap();
        assert_eq!(report.pushed, 2);
        let revision_after_b = crate::sharedfolder::read_header(&drive)
            .unwrap()
            .unwrap()
            .revision;
        assert!(revision_after_b > header.revision);

        // A syncs: its note conflicts, the task arrives, the file is rewritten.
        let cfg_a = a.load_intranet_config().unwrap();
        let report = a.sync_with_folders(&cfg_a, key, false, &reporter).unwrap();
        assert_eq!(report.conflicts, 1);
        assert!(a
            .list_tasks()
            .unwrap()
            .iter()
            .any(|t| t.title == "Tarefa criada no trabalho"));
        assert_eq!(
            a.load_document(receipt.document_id).unwrap().note,
            "Nota inicial\nAcréscimo do trabalho"
        );
        let conflicts = a.list_sync_conflicts().unwrap();
        assert_eq!(conflicts.len(), 1);
        a.resolve_sync_conflict(conflicts[0].id, ConflictResolution::Merge)
            .unwrap();
        let merged = a.load_document(receipt.document_id).unwrap().note;
        assert!(
            merged.contains("Acréscimo do trabalho") && merged.contains("Acréscimo de casa"),
            "{merged}"
        );
        let cfg_a = a.load_intranet_config().unwrap();
        let report = a.sync_with_folders(&cfg_a, key, false, &reporter).unwrap();
        assert_eq!(report.pushed, 1);
        assert!(report.conflicts == 0);

        // B receives the merged note; a second folder appears and catches up.
        std::fs::create_dir_all(pen.parent().unwrap()).unwrap();
        let cfg_b = b.load_intranet_config().unwrap();
        let report = b.sync_with_folders(&cfg_b, key, false, &reporter).unwrap();
        assert_eq!(b.load_document(receipt.document_id).unwrap().note, merged);
        assert!(
            report.written_to.iter().any(|p| p.contains("Pendrive")),
            "{:?}",
            report.written_to
        );
        let drive_header = crate::sharedfolder::read_header(&drive).unwrap().unwrap();
        let pen_header = crate::sharedfolder::read_header(&pen).unwrap().unwrap();
        assert_eq!(drive_header.revision, pen_header.revision);

        // Diverged copies: A writes only to the pen drive, B only to the drive;
        // the next full sync reconciles both changes without losing either.
        let mut a_pen_only = a.load_intranet_config().unwrap();
        a_pen_only.folder_files = vec![pen.display().to_string()];
        a.save_intranet_config(&a_pen_only).unwrap();
        a.save_note(receipt.document_id, &format!("{merged}\nSó pelo pendrive"))
            .unwrap();
        a.sync_with_folders(&a_pen_only, key, false, &reporter)
            .unwrap();
        let mut b_drive_only = b.load_intranet_config().unwrap();
        b_drive_only.folder_files = vec![drive.display().to_string()];
        b.save_intranet_config(&b_drive_only).unwrap();
        let mut other = crate::tasks::Task::new(receipt.document_id);
        other.title = "Tarefa só pelo Drive".into();
        b.save_task(&other).unwrap();
        b.sync_with_folders(&b_drive_only, key, false, &reporter)
            .unwrap();
        let mut b_both = b.load_intranet_config().unwrap();
        b_both.folder_files = files.clone();
        b.save_intranet_config(&b_both).unwrap();
        let report = b.sync_with_folders(&b_both, key, false, &reporter).unwrap();
        assert_eq!(report.merged_foreign, 1, "the pen drive's note reaches B");
        assert!(b
            .load_document(receipt.document_id)
            .unwrap()
            .note
            .ends_with("Só pelo pendrive"));
        assert!(b
            .list_tasks()
            .unwrap()
            .iter()
            .any(|t| t.title == "Tarefa só pelo Drive"));
        assert_eq!(report.written_to.len(), 2);

        // A joining computer with its own documents must confirm the replacement.
        let mut c = Store::open(&dir.path().join("c.sqlite3")).unwrap();
        let mut own = crate::model::sample_capture();
        own.document_number = "SEFAZ-PRO-2026/00099".into();
        own.source_url =
            "https://www.sigadoc.mt.gov.br/sigaex/app/expediente/doc?sigla=SEFAZ-PRO-2026%2F00099"
                .into();
        c.import_capture(&own).unwrap();
        c.save_intranet_config(&folder_config("Notebook", files.clone()))
            .unwrap();
        let cfg_c = c.load_intranet_config().unwrap();
        let error = c
            .sync_with_folders(&cfg_c, key, false, &reporter)
            .unwrap_err()
            .to_string();
        assert!(error.starts_with("[confirmar-substituicao]"), "{error}");
        c.sync_with_folders(&cfg_c, key, true, &reporter).unwrap();
        assert_eq!(c.list_documents("").unwrap().len(), 1);

        // A computer whose bookkeeping was lost, but which wrote a copy
        // itself, is not joining: it reconciles without the question.
        c.save_note(receipt.document_id, "Nota gravada por C")
            .unwrap();
        let cfg_c = c.load_intranet_config().unwrap();
        c.sync_with_folders(&cfg_c, key, false, &reporter).unwrap();
        let mut forgotten = c.load_intranet_config().unwrap();
        forgotten.synced_revision = 0;
        forgotten.folder_lineage.clear();
        c.save_intranet_config(&forgotten).unwrap();
        c.save_note(receipt.document_id, "Nota depois do esquecimento")
            .unwrap();
        c.sync_with_folders(&forgotten, key, false, &reporter)
            .unwrap();
        assert!(c.load_intranet_config().unwrap().synced_revision > 0);
        assert!(c
            .load_document(receipt.document_id)
            .unwrap()
            .note
            .ends_with("esquecimento"));

        // Nothing readable in the transport files.
        for path in [&drive, &pen] {
            let raw = std::fs::read(path).unwrap();
            assert!(!raw.windows(5).any(|w| w == b"Nota "));
            assert!(!raw.windows(8).any(|w| w == b"sintetico"));
        }
    }

    fn manual_attendance(reference: &str, subject: &str) -> crate::saiop::SaiopAttendance {
        let mut att = crate::saiop::SaiopAttendance::new_manual();
        att.reference_raw = reference.into();
        att.reference_norm = crate::saiop::normalize_reference(reference);
        att.subject = subject.into();
        att
    }

    #[test]
    fn changes_to_items_created_offline_follow_the_numbers_the_team_gave_them() {
        let dir = tempfile::tempdir().unwrap();
        let drive = dir.path().join("Drive").join("ponte-sync.ponte");
        let pen = dir.path().join("Pendrive").join("ponte-sync.ponte");
        std::fs::create_dir_all(drive.parent().unwrap()).unwrap();
        std::fs::create_dir_all(pen.parent().unwrap()).unwrap();
        let files = vec![drive.display().to_string(), pen.display().to_string()];
        let reporter = crate::ai::Reporter::silent();
        let key = "senha-de-teste-123";
        let mut a = Store::open(&dir.path().join("a.sqlite3")).unwrap();
        a.save_intranet_config(&folder_config("Casa", files.clone()))
            .unwrap();
        let receipt = a.import_capture(&sample_capture()).unwrap();
        a.sync_with_folders(&a.load_intranet_config().unwrap(), key, false, &reporter)
            .unwrap();
        let mut b = Store::open(&dir.path().join("b.sqlite3")).unwrap();
        b.save_intranet_config(&folder_config("Trabalho", files.clone()))
            .unwrap();
        b.sync_with_folders(&b.load_intranet_config().unwrap(), key, false, &reporter)
            .unwrap();

        // Both create a task and an atendimento before exchanging: each
        // library gives them the same numbers.
        let mut from_b = Task::new(receipt.document_id);
        from_b.title = "Tarefa de B".into();
        let b_task = b.save_task(&from_b).unwrap();
        let b_att = b
            .save_saiop_attendance(&manual_attendance("PROC-B", "Atendimento de B"), None)
            .unwrap();
        let mut from_a = Task::new(receipt.document_id);
        from_a.title = "Tarefa de A".into();
        let a_task = a.save_task(&from_a).unwrap();
        let a_att = a
            .save_saiop_attendance(&manual_attendance("PROC-A", "Atendimento de A"), None)
            .unwrap();
        assert_eq!(
            (a_task, a_att),
            (b_task, b_att),
            "the scenario needs colliding numbers"
        );
        // A keeps working on what it created: edits, an attachment, a link
        // between the new task and the new atendimento.
        let mut edited = a
            .list_tasks()
            .unwrap()
            .into_iter()
            .find(|t| t.id == a_task)
            .unwrap();
        edited.title = "Tarefa de A, revista".into();
        a.save_task(&edited).unwrap();
        a.add_attachment(
            crate::attachments::Owner::Task(a_task),
            "nota.txt",
            "",
            b"anexo de A",
        )
        .unwrap();
        let mut att = a
            .list_saiop_attendances()
            .unwrap()
            .into_iter()
            .find(|x| x.id == a_att)
            .unwrap();
        att.observation = "Observação de A".into();
        att.task_ids = vec![a_task];
        a.save_saiop_attendance(&att, None).unwrap();

        // B exchanges first; then A.
        b.sync_with_folders(&b.load_intranet_config().unwrap(), key, false, &reporter)
            .unwrap();
        let report = a
            .sync_with_folders(&a.load_intranet_config().unwrap(), key, false, &reporter)
            .unwrap();
        assert_eq!(
            report.conflicts,
            0,
            "{:?}",
            a.list_sync_conflicts().unwrap()
        );
        b.sync_with_folders(&b.load_intranet_config().unwrap(), key, false, &reporter)
            .unwrap();

        for store in [&a, &b] {
            let tasks = store.list_tasks().unwrap();
            let b_side = tasks.iter().find(|t| t.title == "Tarefa de B").unwrap();
            let a_side = tasks
                .iter()
                .find(|t| t.title == "Tarefa de A, revista")
                .expect("A's edit reached A's task");
            assert_ne!(a_side.id, b_side.id);
            assert!(!tasks.iter().any(|t| t.title == "Tarefa de A"));
            assert!(store
                .list_attachments(crate::attachments::Owner::Task(b_side.id))
                .unwrap()
                .is_empty());
            assert_eq!(
                store
                    .list_attachments(crate::attachments::Owner::Task(a_side.id))
                    .unwrap()
                    .len(),
                1
            );
            let atts = store.list_saiop_attendances().unwrap();
            let of_b = atts
                .iter()
                .find(|x| x.subject == "Atendimento de B")
                .unwrap();
            let of_a = atts
                .iter()
                .find(|x| x.subject == "Atendimento de A")
                .unwrap();
            assert!(of_b.observation.is_empty(), "B's atendimento untouched");
            assert_eq!(of_a.observation, "Observação de A");
            assert_eq!(of_a.task_ids, vec![a_side.id]);
        }

        // Diverged copies. A works with the pen drive only: creates a task
        // and edits it, and that copy is what A now matches. B works with the
        // Drive only and makes more changes, so the Drive copy wins (newest)
        // and A's pen drive changes come in as changes of another copy. A
        // then edits its task again and exchanges with both folders: its
        // numbers refer to the pen drive copy, not to the one being built.
        let mut a_pen = a.load_intranet_config().unwrap();
        a_pen.folder_files = vec![pen.display().to_string()];
        a.save_intranet_config(&a_pen).unwrap();
        let mut pen_task = Task::new(receipt.document_id);
        pen_task.title = "Pelo pendrive".into();
        let pen_id = a.save_task(&pen_task).unwrap();
        let find = |store: &Store, id: i64| {
            store
                .list_tasks()
                .unwrap()
                .into_iter()
                .find(|t| t.id == id)
                .unwrap()
        };
        let mut pen_task = find(&a, pen_id);
        pen_task.notes = "Editada sem conexão".into();
        a.save_task(&pen_task).unwrap();
        a.sync_with_folders(&a_pen, key, false, &reporter).unwrap();
        let mut b_drive = b.load_intranet_config().unwrap();
        b_drive.folder_files = vec![drive.display().to_string()];
        b.save_intranet_config(&b_drive).unwrap();
        let mut drive_task = Task::new(receipt.document_id);
        drive_task.title = "Pelo Drive".into();
        assert_eq!(b.save_task(&drive_task).unwrap(), pen_id);
        b.save_note(receipt.document_id, "Nota pelo Drive").unwrap();
        b.save_note(receipt.document_id, "Nota pelo Drive, revista")
            .unwrap();
        let mut second = Task::new(receipt.document_id);
        second.title = "Outra pelo Drive".into();
        b.save_task(&second).unwrap();
        b.sync_with_folders(&b_drive, key, false, &reporter)
            .unwrap();
        assert!(
            crate::sharedfolder::read_header(&drive)
                .unwrap()
                .unwrap()
                .revision
                > crate::sharedfolder::read_header(&pen)
                    .unwrap()
                    .unwrap()
                    .revision,
            "the scenario needs the Drive copy to win"
        );
        // Changing the folders before editing must not lose track of the copy
        // A matches.
        let mut a_both = a.load_intranet_config().unwrap();
        a_both.folder_files = files.clone();
        a.save_intranet_config(&a_both).unwrap();
        let mut pen_task = find(&a, pen_id);
        pen_task.outcome = "Concluída depois".into();
        a.save_task(&pen_task).unwrap();
        let report = a.sync_with_folders(&a_both, key, false, &reporter).unwrap();
        assert_eq!(
            report.merged_foreign, 2,
            "creation and edit from the pen drive"
        );
        assert_eq!(
            report.conflicts,
            0,
            "{:?}",
            a.list_sync_conflicts().unwrap()
        );
        b.sync_with_folders(&b.load_intranet_config().unwrap(), key, false, &reporter)
            .unwrap();
        for store in [&a, &b] {
            let tasks = store.list_tasks().unwrap();
            let drive_side = tasks.iter().find(|t| t.title == "Pelo Drive").unwrap();
            let pen_side = tasks.iter().find(|t| t.title == "Pelo pendrive").unwrap();
            assert_ne!(drive_side.id, pen_side.id);
            assert!(drive_side.notes.is_empty(), "B's task untouched");
            assert!(drive_side.outcome.is_empty(), "B's task untouched");
            assert_eq!(pen_side.notes, "Editada sem conexão");
            assert_eq!(pen_side.outcome, "Concluída depois");
        }
    }

    #[test]
    fn an_offline_client_s_new_items_get_the_main_computer_s_numbers() {
        let dir = tempfile::tempdir().unwrap();
        let host_db_path = dir.path().join("host.sqlite3");
        let token = generate_token();
        let mut host = Store::open(&host_db_path).unwrap();
        host.save_intranet_config(&IntranetConfig {
            mode: IntranetMode::Host,
            member_name: "ANFITRIAO".into(),
            bind_addr: "127.0.0.1:0".into(),
            host_url: "http://127.0.0.1:7878".into(),
            cabinet_token: token.clone(),
            ..IntranetConfig::default()
        })
        .unwrap();
        let mut server = HostServer::start(host_db_path.clone(), "127.0.0.1:0").unwrap();
        let mut client = Store::open(&dir.path().join("client.sqlite3")).unwrap();
        let mut client_cfg = IntranetConfig {
            mode: IntranetMode::Client,
            member_name: "SERVIDOR-A".into(),
            bind_addr: "127.0.0.1:0".into(),
            host_url: format!("http://{}", server.local_addr()),
            cabinet_token: token.clone(),
            ..IntranetConfig::default()
        };
        client.save_intranet_config(&client_cfg).unwrap();
        let receipt = client.import_capture(&sample_capture()).unwrap();
        let mut second = sample_capture();
        second.document_number = "SEFAZ-PRO-2026/00777".into();
        second.source_url =
            "https://www.sigadoc.mt.gov.br/sigaex/app/expediente/doc?sigla=SEFAZ-PRO-2026%2F00777"
                .into();
        second.request_id = uuid::Uuid::new_v4().to_string();
        let receipt2 = client.import_capture(&second).unwrap();
        server.stop();

        // Offline: a new task, its edit and an attachment to it.
        let mut task = Task::new(receipt.document_id);
        task.title = "Tarefa de Servidor A".into();
        let local_id = client.save_task(&task).unwrap();
        let mut task = client
            .list_tasks()
            .unwrap()
            .into_iter()
            .find(|t| t.id == local_id)
            .unwrap();
        task.notes = "Editada sem conexão".into();
        client.save_task(&task).unwrap();
        client
            .add_attachment(
                crate::attachments::Owner::Task(local_id),
                "nota.txt",
                "",
                b"anexo de Servidor A",
            )
            .unwrap();
        // Meanwhile the main computer creates a task with the same number.
        let mut hosts = Task::new(receipt.document_id);
        hosts.title = "Tarefa do anfitrião".into();
        assert_eq!(host.save_task(&hosts).unwrap(), local_id);

        // Back online: everything lands on the right items.
        let mut server = HostServer::start(host_db_path.clone(), "127.0.0.1:0").unwrap();
        client_cfg = client.load_intranet_config().unwrap();
        client_cfg.host_url = format!("http://{}", server.local_addr());
        client.save_intranet_config(&client_cfg).unwrap();
        client.sync_from_host(false).unwrap();
        assert!(client.list_offline_outbox().unwrap().is_empty());
        assert!(client.list_sync_conflicts().unwrap().is_empty());
        let tasks = host.list_tasks().unwrap();
        let of_host = tasks
            .iter()
            .find(|t| t.title == "Tarefa do anfitrião")
            .unwrap();
        let of_maria = tasks
            .iter()
            .find(|t| t.title == "Tarefa de Servidor A")
            .unwrap();
        assert!(of_host.notes.is_empty(), "the host's task untouched");
        assert_eq!(of_maria.notes, "Editada sem conexão");
        assert!(host
            .list_attachments(crate::attachments::Owner::Task(of_host.id))
            .unwrap()
            .is_empty());
        assert_eq!(
            host.list_attachments(crate::attachments::Owner::Task(of_maria.id))
                .unwrap()
                .len(),
            1
        );
        assert_eq!(client.list_tasks().unwrap().len(), tasks.len());

        // A refused creation turns the changes that depend on it into a
        // notice that cannot be applied, never into an edit of another item.
        server.stop();
        let mut doomed = Task::new(receipt2.document_id);
        doomed.title = "Tarefa recusada".into();
        let doomed_id = client.save_task(&doomed).unwrap();
        let mut doomed = client
            .list_tasks()
            .unwrap()
            .into_iter()
            .find(|t| t.id == doomed_id)
            .unwrap();
        doomed.notes = "Edição órfã".into();
        client.save_task(&doomed).unwrap();
        host.trash_item(TrashTarget {
            kind: TrashKind::Document,
            id: receipt2.document_id,
        })
        .unwrap();
        let count = |store: &Store| -> i64 {
            store
                .conn
                .query_row("SELECT count(*) FROM tasks", [], |r| r.get(0))
                .unwrap()
        };
        let before = count(&host);
        let mut server = HostServer::start(host_db_path.clone(), "127.0.0.1:0").unwrap();
        client_cfg = client.load_intranet_config().unwrap();
        client_cfg.host_url = format!("http://{}", server.local_addr());
        client.save_intranet_config(&client_cfg).unwrap();
        client.sync_from_host(false).unwrap();
        let conflicts = client.list_sync_conflicts().unwrap();
        assert_eq!(conflicts.len(), 2, "{conflicts:?}");
        let orphan = conflicts
            .iter()
            .find(|c| c.unresolved)
            .expect("orphan edit");
        assert!(client
            .resolve_sync_conflict(orphan.id, ConflictResolution::KeepLocal)
            .is_err());
        client
            .resolve_sync_conflict(orphan.id, ConflictResolution::KeepHost)
            .unwrap();
        assert_eq!(count(&host), before, "nothing created nor edited there");
        assert!(host
            .list_tasks()
            .unwrap()
            .iter()
            .all(|t| t.notes != "Edição órfã"));
        server.stop();
    }

    #[test]
    fn a_silent_peer_does_not_hold_the_main_computer() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("host.sqlite3");
        let token = generate_token();
        let mut host = Store::open(&db).unwrap();
        host.save_intranet_config(&IntranetConfig {
            mode: IntranetMode::Host,
            member_name: "ANFITRIAO".into(),
            bind_addr: "127.0.0.1:0".into(),
            host_url: "http://127.0.0.1:7878".into(),
            cabinet_token: token.clone(),
            ..IntranetConfig::default()
        })
        .unwrap();
        let mut server = HostServer::start(db.clone(), "127.0.0.1:0").unwrap();
        let cfg = IntranetConfig {
            mode: IntranetMode::Client,
            member_name: "SERVIDOR-A".into(),
            host_url: format!("http://{}", server.local_addr()),
            cabinet_token: token,
            ..IntranetConfig::default()
        };
        let wait_for = |count: usize| {
            let started = Instant::now();
            while server.slots.in_use() != count && started.elapsed() < Duration::from_secs(5) {
                std::thread::sleep(Duration::from_millis(10));
            }
            assert_eq!(server.slots.in_use(), count);
        };

        // Connections that never send anything do not delay another request.
        let mut idle: Vec<TcpStream> = (1..MAX_CONNECTIONS_PER_PEER)
            .map(|_| TcpStream::connect(server.local_addr()).unwrap())
            .collect();
        wait_for(MAX_CONNECTIONS_PER_PEER - 1);
        let started = Instant::now();
        ping_host(&cfg).unwrap();
        assert!(started.elapsed() < Duration::from_secs(10));

        // With every slot of this computer taken, a request is told to come
        // back later: a change would wait in the queue, not become a conflict.
        idle.push(TcpStream::connect(server.local_addr()).unwrap());
        wait_for(MAX_CONNECTIONS_PER_PEER);
        match send_rpc_classified(&cfg, &RpcRequest::Ping) {
            Err(RpcError::Unreachable(message)) => {
                assert!(message.contains("muitas conexões"), "{message}")
            }
            Err(RpcError::Rejected(message)) => panic!("refused: {message}"),
            Ok(_) => panic!("served beyond the limit"),
        }

        // Closed connections give their slots back.
        drop(idle);
        wait_for(0);
        ping_host(&cfg).unwrap();
        server.stop();
    }

    #[test]
    fn a_change_queued_during_a_synchronization_keeps_the_library_it_was_made_on() {
        let dir = tempfile::tempdir().unwrap();
        let team = Store::open(&dir.path().join("team.sqlite3")).unwrap();
        let copy = team.export_snapshot().unwrap();
        let mut here = Store::open(&dir.path().join("here.sqlite3")).unwrap();
        let folder = dir.path().join("ponte-sync.ponte").display().to_string();
        here.save_intranet_config(&folder_config("Casa", vec![folder]))
            .unwrap();
        let receipt = here.import_capture(&sample_capture()).unwrap();
        let queued: Vec<(i64, String)> = here
            .list_offline_outbox()
            .unwrap()
            .iter()
            .map(|e| (e.id, e.uid.clone()))
            .collect();
        assert_eq!(queued.len(), 1);
        let replace = |store: &mut Store, sent: &[(i64, String)]| {
            store.apply_snapshot_and(
                &copy,
                |_, _| unreachable!(),
                |_| unreachable!(),
                |tx| ensure_queue_settled(tx, sent),
            )
        };
        // The import was queued after the exchange listed the queue (empty).
        let error = replace(&mut here, &[]).unwrap_err().to_string();
        assert_eq!(error, QUEUE_GREW);
        assert_eq!(here.list_documents("").unwrap().len(), 1, "rolled back");
        assert!(here.load_document(receipt.document_id).is_ok());
        // A row rewritten while it was sent (new uid) is neither settled
        // nor deleted: it holds a newer edit.
        let (id, uid) = queued[0].clone();
        delete_sent_outbox(&here.conn, id, "outra-versao").unwrap();
        assert_eq!(here.offline_outbox_status().unwrap().0, 1);
        assert_eq!(
            replace(&mut here, &[(id, "outra-versao".into())])
                .unwrap_err()
                .to_string(),
            QUEUE_GREW
        );
        // Once it was among the changes sent, the replacement goes through.
        replace(&mut here, &queued).unwrap();
        let _ = uid;
        assert!(here.list_documents("").unwrap().is_empty());
    }

    #[test]
    fn work_templates_and_generation_records_travel_with_the_library() {
        use crate::work_templates::{
            BlockMode, BlockRef, Example, ExampleStatus, GenerationRecord, InstructionBlock,
            Outcome, Scope, Status, UsedBlock, WorkTemplate,
        };
        let dir = tempfile::tempdir().unwrap();
        let drive = dir.path().join("Drive").join("ponte-sync.ponte");
        std::fs::create_dir_all(drive.parent().unwrap()).unwrap();
        let files = vec![drive.display().to_string()];
        let reporter = crate::ai::Reporter::silent();
        let key = "senha-de-teste-123";

        // A publishes a shared template with a mandatory block and an
        // approved example, generates a draft with it and saves the draft.
        let mut a = Store::open(&dir.path().join("a.sqlite3")).unwrap();
        a.save_intranet_config(&folder_config("Casa", files.clone()))
            .unwrap();
        let mut block = InstructionBlock::new("Linguagem", "estilo", "Use frases curtas.");
        block.scope = Scope::Shared;
        let block = a.save_block(&block, None).unwrap();
        a.set_block_status(&block.uid, Status::Published, None)
            .unwrap();
        let mut template =
            WorkTemplate::new("Ofício padrão", "resposta", "Ref. {{numero_documento}}");
        template.scope = Scope::Shared;
        template.versions[0].block_refs.push(BlockRef {
            block_uid: block.uid.clone(),
            version: None,
            mode: BlockMode::Mandatory,
        });
        let template = a.save_template(&template, None).unwrap();
        let template = a
            .set_template_status(&template.uid, Status::Published, None)
            .unwrap();
        let example = a
            .save_example(
                &Example {
                    template_uid: template.uid.clone(),
                    title: "Caso aprovado".into(),
                    reply: "Resposta exemplar".into(),
                    status: ExampleStatus::Approved,
                    ..Default::default()
                },
                None,
            )
            .unwrap();
        // A file of the example, with its extracted text, travels too.
        let file_id = a
            .add_attachment(
                crate::attachments::Owner::Example(example.id),
                "modelo-2024.txt",
                "",
                b"Texto do arquivo de exemplo",
            )
            .unwrap();
        a.extract_attachment_text(file_id).unwrap();
        let receipt = a.import_capture(&sample_capture()).unwrap();
        let record = GenerationRecord {
            uid: uuid::Uuid::new_v4().simple().to_string(),
            document_id: receipt.document_id,
            capture_id: receipt.capture_id,
            template_uid: Some(template.uid.clone()),
            template_version: Some(1),
            template_name: template.name.clone(),
            blocks: vec![UsedBlock {
                uid: block.uid.clone(),
                name: block.name.clone(),
                version: 1,
                mode: "Obrigatória".into(),
                text: "Use frases curtas.".into(),
            }],
            model: "modelo-teste".into(),
            outcome: Outcome::Accepted,
            ..Default::default()
        };
        a.record_generation(&record).unwrap();
        let draft_id = a
            .save_draft_full(
                receipt.document_id,
                receipt.capture_id,
                "resposta",
                "MINUTA PARA REVISÃO gerada",
                &[],
                Some(&crate::model::DraftProvenance {
                    generation_uid: Some(record.uid.clone()),
                    template_uid: Some(template.uid.clone()),
                    template_version: Some(1),
                    template_name: template.name.clone(),
                    model: "modelo-teste".into(),
                    ..Default::default()
                }),
            )
            .unwrap();
        a.sync_with_folders(&a.load_intranet_config().unwrap(), key, false, &reporter)
            .unwrap();

        // B receives everything, with the same identities and versions.
        let mut b = Store::open(&dir.path().join("b.sqlite3")).unwrap();
        b.save_intranet_config(&folder_config("Trabalho", files.clone()))
            .unwrap();
        b.sync_with_folders(&b.load_intranet_config().unwrap(), key, false, &reporter)
            .unwrap();
        let on_b = b.template_by_uid(&template.uid).unwrap().unwrap();
        assert_eq!(on_b.status, Status::Published);
        assert_eq!(on_b.current_version, 1);
        assert_eq!(
            on_b.published_version().unwrap().block_refs[0].version,
            Some(1)
        );
        assert!(
            on_b.offered_for("resposta", "Trabalho"),
            "shared: visible to B"
        );
        assert_eq!(
            b.block_by_uid(&block.uid).unwrap().unwrap().current_version,
            1
        );
        let examples = b.examples_of(&template.uid).unwrap();
        assert_eq!(examples.len(), 1);
        assert_eq!(examples[0].status, ExampleStatus::Approved);
        let files = b.example_files(&examples[0]).unwrap();
        assert_eq!(files.len(), 1, "the file and its text arrived");
        assert_eq!(files[0].text, "Texto do arquivo de exemplo");
        assert_eq!(
            b.attachment_bytes(file_id).unwrap().1,
            b"Texto do arquivo de exemplo"
        );
        let generations = b.generations_for_document(receipt.document_id).unwrap();
        assert_eq!(generations.len(), 1);
        assert_eq!(generations[0].draft_id, Some(draft_id));
        assert_eq!(generations[0].blocks[0].text, "Use frases curtas.");
        let drafts = b.load_document(receipt.document_id).unwrap().drafts;
        assert_eq!(
            drafts[0].provenance.as_ref().unwrap().template_version,
            Some(1)
        );

        // B revises the template (a queued change replayed on A's side):
        // version 2 is published, and the draft made with version 1 still
        // says version 1, whose text is intact.
        let mut revised = on_b.clone();
        let mut next = on_b.published_version().unwrap().clone();
        next.sections[0].guidance = "Texto revisto por B".into();
        revised.versions.push(next);
        b.save_template(&revised, None).unwrap();
        b.set_template_status(&template.uid, Status::Published, None)
            .unwrap();
        b.sync_with_folders(&b.load_intranet_config().unwrap(), key, false, &reporter)
            .unwrap();
        let report = a
            .sync_with_folders(&a.load_intranet_config().unwrap(), key, false, &reporter)
            .unwrap();
        assert_eq!(
            report.conflicts,
            0,
            "{:?}",
            a.list_sync_conflicts().unwrap()
        );
        let on_a = a.template_by_uid(&template.uid).unwrap().unwrap();
        assert_eq!(on_a.current_version, 2);
        assert_eq!(
            on_a.version(1).unwrap().sections[0].guidance,
            "Ref. {{numero_documento}}"
        );
        assert_eq!(
            on_a.version(2).unwrap().sections[0].guidance,
            "Texto revisto por B"
        );
        let drafts = a.load_document(receipt.document_id).unwrap().drafts;
        assert_eq!(
            drafts[0].provenance.as_ref().unwrap().template_version,
            Some(1)
        );
        assert!(a.template_in_use(&template.uid).unwrap());
        assert!(a.delete_template(&template.uid).is_err());

        // A personal template of A is carried but not offered to B.
        let personal = a
            .save_template(&WorkTemplate::new("Só meu", "resposta", "Texto"), None)
            .unwrap();
        a.set_template_status(&personal.uid, Status::Published, None)
            .unwrap();
        a.sync_with_folders(&a.load_intranet_config().unwrap(), key, false, &reporter)
            .unwrap();
        b.sync_with_folders(&b.load_intranet_config().unwrap(), key, false, &reporter)
            .unwrap();
        let personal_on_b = b.template_by_uid(&personal.uid).unwrap().unwrap();
        assert!(personal_on_b.offered_for("resposta", "Casa"));
        assert!(!personal_on_b.offered_for("resposta", "Trabalho"));
    }

    #[test]
    fn old_conflict_without_base_preserves_host_planning() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("planning.sqlite3")).unwrap();
        let mut task = Task::standalone();
        task.title = "Host".into();
        task.scheduled_start = "2026-11-19T09:00".into();
        task.scheduled_end = "2026-11-19T10:00".into();
        task.estimate_minutes = 60;
        task.reminder_offsets_minutes = vec![15];
        let id = store.save_task(&task).unwrap();
        let mut local = store
            .list_tasks()
            .unwrap()
            .into_iter()
            .find(|t| t.id == id)
            .unwrap();
        local.title = "Offline".into();
        local.scheduled_start.clear();
        local.scheduled_end.clear();
        local.estimate_minutes = 0;
        local.reminder_offsets_minutes.clear();
        let IntranetMutation::SaveTask { task: merged, .. } = store
            .build_merged_mutation(
                "Ana",
                IntranetMutation::SaveTask {
                    task: local,
                    expected_version: None,
                    no_project: false,
                },
                None,
            )
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(merged.title, "Offline");
        assert_eq!(merged.scheduled_start, task.scheduled_start);
        assert_eq!(merged.estimate_minutes, 60);
        assert_eq!(merged.reminder_offsets_minutes, vec![15]);
    }
    #[test]
    fn merged_completed_task_does_not_restore_removed_dependency() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("merge-deps.sqlite3")).unwrap();
        let mut dependency = Task::standalone();
        dependency.title = "Dependency".into();
        let dependency_id = store.save_task(&dependency).unwrap();
        let mut task = Task::standalone();
        task.title = "Task".into();
        task.dependencies = vec![dependency_id];
        let id = store.save_task(&task).unwrap();
        let base = store
            .list_tasks()
            .unwrap()
            .into_iter()
            .find(|t| t.id == id)
            .unwrap();
        let mut host = base.clone();
        host.dependencies.clear();
        host.status = "concluida".into();
        store.save_task(&host).unwrap();
        let mut local = base.clone();
        local.title = "Offline".into();
        let IntranetMutation::SaveTask { task: merged, .. } = store
            .build_merged_mutation(
                "Ana",
                IntranetMutation::SaveTask {
                    task: local,
                    expected_version: None,
                    no_project: false,
                },
                Some(&IntranetMutation::SaveTask {
                    task: base,
                    expected_version: None,
                    no_project: false,
                }),
            )
            .unwrap()
        else {
            panic!()
        };
        assert!(merged.dependencies.is_empty());
        assert_eq!(merged.status, "concluida");
        store.save_task(&merged).unwrap();
    }

    #[test]
    fn resent_create_with_existing_uid_maps_to_existing_task() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("retry.sqlite3")).unwrap();
        let mut task = Task::standalone();
        task.title = "Original".into();
        let id = store.save_task(&task).unwrap();
        let mut host = store
            .list_tasks()
            .unwrap()
            .into_iter()
            .find(|t| t.id == id)
            .unwrap();
        host.notes = "Altera??o no principal".into();
        store.save_task(&host).unwrap();
        task.title = "Altera??o reenviada".into();
        let reply = store
            .execute_mutation(
                "Outro",
                IntranetMutation::SaveTask {
                    task,
                    expected_version: None,
                    no_project: false,
                },
            )
            .unwrap();
        assert!(matches!(reply, MutationReply::Id(found) if found == id));
        let tasks = store.list_tasks().unwrap();
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].title, "Altera??o reenviada");
        assert!(tasks[0].notes.contains("Altera??o no principal"));
    }

    #[test]
    fn checklist_rename_vs_toggle_is_recorded() {
        let base = vec![(false, "original".into())];
        let host = vec![(true, "original".into())];
        let local = vec![(false, "renamed".into())];
        let mut kept = Vec::new();
        let result = merge_checklist(Some(&base), &host, &local, &mut kept);
        assert!(result.contains(&(true, "original".into())));
        assert!(!kept.is_empty());
    }

    #[test]
    fn checklist_delete_vs_toggle_keeps_item() {
        let base = vec![(false, "item".into())];
        let mut kept = Vec::new();
        assert_eq!(
            merge_checklist(Some(&base), &[(true, "item".into())], &[], &mut kept),
            vec![(true, "item".into())]
        );
        assert!(!kept.is_empty());
    }

    #[test]
    fn checklist_merge_keeps_duplicate_texts() {
        let base = vec![(false, "item".into()), (false, "item".into())];
        let host = vec![(true, "item".into()), (false, "item".into())];
        let mut kept = Vec::new();
        assert_eq!(merge_checklist(Some(&base), &host, &base, &mut kept), host);
    }

    #[test]
    fn three_way_lists_keep_removals_and_unchecks() {
        assert!(merge_dependencies(Some(&[7]), &[], &[7]).is_empty());
        assert_eq!(merge_dependencies(None, &[7], &[8]), vec![7, 8]);
        let base = vec![(true, "uncheck".into()), (false, "delete".into())];
        let host = vec![(true, "uncheck".into())];
        let local = vec![(false, "uncheck".into()), (false, "delete".into())];
        assert_eq!(
            merge_checklist(Some(&base), &host, &local, &mut Vec::new()),
            vec![(false, "uncheck".into())]
        );
    }

    #[test]
    fn three_way_merge_keeps_each_side_s_change_and_records_double_changes() {
        // Scalar: only one side changed → that side wins, nothing recorded.
        assert_eq!(pick(Some(&"a"), &"a", &"b"), ("b", false));
        assert_eq!(pick(Some(&"a"), &"b", &"a"), ("b", false));
        assert_eq!(pick(Some(&"a"), &"b", &"c"), ("c", true));
        assert_eq!(pick(None, &"b", &"c"), ("c", true));
        assert_eq!(pick(None, &"b", &"b"), ("b", false));
        // Text: both changed → both kept.
        assert_eq!(pick_text(Some("x"), "x", "y", "Ana"), "y");
        assert_eq!(pick_text(Some("x"), "y", "x", "Ana"), "y");
        let merged = pick_text(Some("x"), "host", "local", "Ana");
        assert!(merged.contains("host") && merged.contains("local"));

        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("merge.sqlite3")).unwrap();
        let receipt = store.import_capture(&sample_capture()).unwrap();
        let base = store.list_tasks().unwrap().remove(0);
        // Host changed the assignee; the offline edit changed the title and
        // the priority; both changed the status.
        let mut host = base.clone();
        host.assignee = "SERVIDOR-B".into();
        host.status = "em analise".into();
        store.save_task(&host).unwrap();
        let mut local = base.clone();
        local.title = "Título revisto offline".into();
        local.priority = "alta".into();
        local.status = "aguardando".into();
        local.notes = "Observação feita sem conexão".into();
        let merged = store
            .build_merged_mutation(
                "SERVIDOR-A",
                IntranetMutation::SaveTask {
                    task: local.clone(),
                    expected_version: None,
                    no_project: false,
                },
                Some(&IntranetMutation::SaveTask {
                    task: base.clone(),
                    expected_version: None,
                    no_project: false,
                }),
            )
            .unwrap();
        let IntranetMutation::SaveTask { task, .. } = merged else {
            panic!("variant preserved");
        };
        assert_eq!(task.title, "Título revisto offline");
        assert_eq!(task.priority, "alta");
        assert_eq!(task.assignee, "SERVIDOR-B");
        assert_eq!(task.status, "aguardando", "local wins when both changed");
        assert!(task.notes.contains("Observação feita sem conexão"));
        assert!(
            task.notes.contains("Em análise"),
            "the host value of a double-changed field is recorded: {}",
            task.notes
        );
        assert_eq!(task.document_id, Some(receipt.document_id));

        // The differences shown to the person name who changed each field.
        let conflict = SyncConflict {
            id: 0,
            created_at: now_iso(),
            actor: "SERVIDOR-A".into(),
            item_label: "Tarefa".into(),
            local_summary: String::new(),
            host_summary: String::new(),
            reason: String::new(),
            mutation: IntranetMutation::SaveTask {
                task: local,
                expected_version: None,
                no_project: false,
            },
            base: Some(IntranetMutation::SaveTask {
                task: base,
                expected_version: None,
                no_project: false,
            }),
            unresolved: false,
            identity: Vec::new(),
            mutation_uid: String::new(),
            resolved_at: String::new(),
            refs: None,
        };
        let diffs = store.conflict_differences(&conflict);
        let by_label = |label: &str| {
            diffs
                .iter()
                .find(|d| d.label == label)
                .unwrap_or_else(|| panic!("{label} missing from {diffs:?}"))
        };
        assert_eq!(by_label("Título").changed_by(), "só por você");
        assert_eq!(
            by_label("Responsável").changed_by(),
            "só no computador principal"
        );
        assert_eq!(by_label("Situação").changed_by(), "pelos dois lados");
        assert_eq!(by_label("Situação").host, "Em análise");
        assert_eq!(by_label("Situação").local, "Aguardando");
    }

    #[test]
    fn connection_code_round_trips_and_rejects_bad_input() {
        let token = generate_token();
        let code = connection_code("http://192.168.1.10:7878", &token);
        assert!(code.starts_with("ponte://conectar?host="));
        let (host, key) = parse_connection_code(&code).unwrap();
        assert_eq!(host, "http://192.168.1.10:7878");
        assert_eq!(key, token);
        // Pasted inside a message, with surrounding text.
        let pasted = format!("Oi! Use este código:\n{code}\nObrigado.");
        assert_eq!(parse_connection_code(&pasted).unwrap().0, host);
        // Public addresses and short keys are refused like in the form.
        assert!(parse_connection_code(&connection_code("http://8.8.8.8:7878", &token)).is_none());
        assert!(
            parse_connection_code(&connection_code("http://192.168.1.10:7878", "curta")).is_none()
        );
        assert!(parse_connection_code("ponte://conectar?host=x").is_none());
        assert!(parse_connection_code("qualquer coisa").is_none());
    }

    #[test]
    fn rejects_public_urls_and_unauthorized_tokens() {
        assert!(validate_host_url("http://8.8.8.8:7878").is_err());
        assert!(validate_host_url("https://example.com:7878").is_err());
        assert!(validate_host_url("http://192.168.1.25:7878").is_ok());
        assert!(validate_host_url("http://10.0.0.5:7878").is_ok());
        assert!(validate_host_url("http://172.20.1.1:7878").is_ok());
        assert!(validate_host_url("http://pc-gabinete:7878").is_ok());
        assert!(validate_bind_addr("8.8.8.8:7878").is_err());
        assert!(validate_bind_addr("0.0.0.0:7878").is_ok());
    }
}

/// Development only: the views of this screen pictured by `--shots`, by
/// name. The tour calls `shots_open` with each one on a fresh panel.
#[cfg(feature = "shots")]
pub const SHOTS: &[&str] = &[
    "pasta",
    "principal",
    "conectar",
    "conectar-teste",
    "conectar-falha",
    "local",
    "conflitos",
    "conflitos-principal",
    "conflitos-grupo",
    "conflitos-lixeira",
];

#[cfg(feature = "shots")]
impl IntranetPanel {
    /// Puts the panel in the state called `view` (see `SHOTS`): the mode
    /// is chosen in the form only, nothing is saved or started.
    pub fn shots_open(&mut self, store: &mut crate::storage::Store, view: &str) {
        if let Ok(cfg) = store.load_intranet_config() {
            self.draft = cfg;
        }
        self.loaded = true;
        self.open = true;
        self.shots_conflicts = view.starts_with("conflitos");
        self.shots_skip = match view {
            "conflitos-grupo" => 1,
            "conflitos-lixeira" => 3,
            _ => 0,
        };
        self.shots_mode = match view {
            "conflitos" | "conflitos-grupo" | "conflitos-lixeira" => {
                Some(IntranetMode::SharedFolder)
            }
            "conflitos-principal" => Some(IntranetMode::Client),
            _ => None,
        };
        if self.shots_conflicts {
            if let Err(error) = crate::shots_data::conflicts_scenario(store) {
                eprintln!("amostra dos conflitos: {error:#}");
            }
        }
        self.draft.mode = match view {
            "pasta" => {
                self.draft.folder_files =
                    vec![r"C:\Users\Exemplo\Google Drive\Ponte\ponte-sync.ponte".to_owned()];
                IntranetMode::SharedFolder
            }
            "principal" => IntranetMode::Host,
            "conectar" | "conectar-teste" | "conectar-falha" => {
                // A made-up result: nothing is contacted.
                let url = self.draft.host_url.clone();
                self.connection_test = match view {
                    "conectar-teste" => Some((
                        url,
                        true,
                        "Conexão feita com o computador principal (de Servidor A: 7 documentos e 10 tarefas).".to_owned(),
                    )),
                    "conectar-falha" => Some((
                        url,
                        false,
                        "Não foi possível conectar: sem resposta. Confira se o computador principal está ligado com o Ponte aberto, se o endereço e a chave estão certos e se os dois computadores estão na mesma rede.".to_owned(),
                    )),
                    _ => None,
                };
                IntranetMode::Client
            }
            _ => IntranetMode::Local,
        };
    }
}

#[cfg(test)]
mod standalone_task_sync_tests {
    use super::*;
    use crate::tasks::Task;

    const KEY: &str = "senha-de-teste-123";

    fn config(member: &str, files: &[String]) -> IntranetConfig {
        IntranetConfig {
            mode: IntranetMode::SharedFolder,
            member_name: member.into(),
            folder_files: files.to_vec(),
            folder_key: KEY.into(),
            ..IntranetConfig::default()
        }
    }

    fn sync(store: &mut Store) {
        let cfg = store.load_intranet_config().unwrap();
        store
            .sync_with_folders(&cfg, KEY, false, &crate::ai::Reporter::silent())
            .unwrap();
    }

    /// Two computers that already share a library with one document.
    fn pair(dir: &std::path::Path) -> (Store, Store, i64) {
        let folder = dir.join("Drive").join("ponte-sync.ponte");
        std::fs::create_dir_all(folder.parent().unwrap()).unwrap();
        let files = vec![folder.display().to_string()];
        let mut a = Store::open(&dir.join("a.sqlite3")).unwrap();
        a.save_intranet_config(&config("Casa", &files)).unwrap();
        let document = a
            .import_capture(&crate::model::sample_capture())
            .unwrap()
            .document_id;
        sync(&mut a);
        let mut b = Store::open(&dir.join("b.sqlite3")).unwrap();
        b.save_intranet_config(&config("Trabalho", &files)).unwrap();
        sync(&mut b);
        assert_eq!(b.list_documents("").unwrap().len(), 1);
        (a, b, document)
    }

    fn standalone(title: &str) -> Task {
        let mut task = Task::standalone();
        task.title = title.into();
        task
    }

    fn find(store: &Store, title: &str) -> Task {
        store
            .list_tasks()
            .unwrap()
            .into_iter()
            .find(|t| t.title == title)
            .unwrap_or_else(|| panic!("task {title:?} missing"))
    }

    #[test]
    fn folder_old_copy_keeps_local_planning_and_uid() {
        let dir = tempfile::tempdir().unwrap();
        let (mut a, _, _) = pair(dir.path());
        let parent = a.save_task(&standalone("Pai")).unwrap();
        let mut task = standalone("Planejada");
        task.parent_task_id = Some(parent);
        task.scheduled_start = "2026-11-17T10:00".into();
        task.scheduled_end = "2026-11-17T11:00".into();
        task.estimate_minutes = 45;
        task.reminder_offsets_minutes = vec![15];
        a.save_task(&task).unwrap();
        sync(&mut a);
        let expected = find(&a, "Planejada");
        let path = dir.path().join("Drive").join("ponte-sync.ponte");
        let mut copy = crate::sharedfolder::read(&path, KEY).unwrap().unwrap();
        copy.payload.snapshot.schema_version = 17;
        for t in &mut copy.payload.snapshot.tasks {
            t.uid.clear();
            t.parent_task_id = None;
            t.scheduled_start.clear();
            t.scheduled_end.clear();
            t.estimate_minutes = 0;
            t.reminder_offsets_minutes.clear();
        }
        let h = &copy.header;
        let req = crate::sharedfolder::WriteRequest {
            lineage: &h.lineage,
            revision: h.revision + 1,
            writer: "old-writer",
            writer_name: "Antigo",
            schema_version: 17,
        };
        crate::sharedfolder::write(&path, KEY, &req, &copy.payload, &copy.blobs).unwrap();
        sync(&mut a);
        let actual = find(&a, "Planejada");
        assert_eq!(actual.uid, expected.uid);
        assert_eq!(actual.parent_task_id, expected.parent_task_id);
        assert_eq!(actual.scheduled_start, expected.scheduled_start);
        assert_eq!(actual.scheduled_end, expected.scheduled_end);
        assert_eq!(actual.estimate_minutes, expected.estimate_minutes);
        assert_eq!(
            actual.reminder_offsets_minutes,
            expected.reminder_offsets_minutes
        );
        let written = crate::sharedfolder::read(&path, KEY).unwrap().unwrap();
        let stored = written
            .payload
            .snapshot
            .tasks
            .iter()
            .find(|t| t.title == "Planejada")
            .unwrap();
        assert_eq!(stored, &actual);
    }

    #[test]
    fn folder_old_copy_does_not_attach_planning_to_colliding_new_task() {
        let dir = tempfile::tempdir().unwrap();
        let (mut a, _, _) = pair(dir.path());
        let mut local = standalone("Local");
        local.scheduled_start = "2026-11-17T10:00".into();
        local.scheduled_end = "2026-11-17T11:00".into();
        let id = a.save_task(&local).unwrap();
        let path = dir.path().join("Drive").join("ponte-sync.ponte");
        let mut copy = crate::sharedfolder::read(&path, KEY).unwrap().unwrap();
        let mut foreign = standalone("Outra pessoa");
        foreign.id = id;
        foreign.uid.clear();
        copy.payload.snapshot.tasks.push(foreign);
        copy.payload.snapshot.schema_version = 17;
        let h = &copy.header;
        let req = crate::sharedfolder::WriteRequest {
            lineage: &h.lineage,
            revision: h.revision + 1,
            writer: "old-writer",
            writer_name: "Antigo",
            schema_version: 17,
        };
        crate::sharedfolder::write(&path, KEY, &req, &copy.payload, &copy.blobs).unwrap();
        sync(&mut a);
        let tasks = a.list_tasks().unwrap();
        let foreign = tasks.iter().find(|t| t.title == "Outra pessoa").unwrap();
        assert!(foreign.scheduled_start.is_empty());
        let uids: std::collections::HashSet<_> = tasks.iter().map(|t| &t.uid).collect();
        assert_eq!(uids.len(), tasks.len());
        let local = tasks.iter().find(|t| t.title == "Local").unwrap();
        assert_eq!(local.scheduled_start, "2026-11-17T10:00");
    }

    #[test]
    fn folder_old_copy_keeps_task_categories() {
        let dir = tempfile::tempdir().unwrap();
        let (mut a, _, _) = pair(dir.path());
        let category = a
            .save_category(&crate::categories::Category::new("Contrato", 2))
            .unwrap();
        let mut task = standalone("Categorizada");
        task.categories = vec![category.uid.clone()];
        task.proposal_id = uuid::Uuid::new_v4().simple().to_string();
        a.save_task(&task).unwrap();
        sync(&mut a);
        let expected = find(&a, "Categorizada");
        let path = dir.path().join("Drive").join("ponte-sync.ponte");
        let mut copy = crate::sharedfolder::read(&path, KEY).unwrap().unwrap();
        copy.payload.snapshot.schema_version = PROPOSALS_SCHEMA - 1;
        copy.payload.snapshot.categories = Default::default();
        for t in &mut copy.payload.snapshot.tasks {
            t.categories.clear();
            t.proposal_id.clear();
        }
        let h = &copy.header;
        let req = crate::sharedfolder::WriteRequest {
            lineage: &h.lineage,
            revision: h.revision + 1,
            writer: "old-writer",
            writer_name: "Antigo",
            schema_version: PROPOSALS_SCHEMA - 1,
        };
        crate::sharedfolder::write(&path, KEY, &req, &copy.payload, &copy.blobs).unwrap();
        sync(&mut a);
        let actual = find(&a, "Categorizada");
        assert_eq!(actual.categories, expected.categories);
        assert_eq!(actual.proposal_id, expected.proposal_id);
        assert!(a
            .list_categories()
            .unwrap()
            .iter()
            .any(|c| c.uid == category.uid));
        let written = crate::sharedfolder::read(&path, KEY).unwrap().unwrap();
        let saved = written
            .payload
            .snapshot
            .tasks
            .iter()
            .find(|t| t.title == "Categorizada")
            .unwrap();
        assert_eq!(saved.categories, expected.categories);
        assert_eq!(saved.proposal_id, expected.proposal_id);
    }

    fn holidays_of(store: &Store) -> Option<String> {
        store
            .library_setting(crate::library_settings::HOLIDAYS)
            .unwrap()
    }

    #[test]
    fn holidays_travel_between_two_computers_in_both_directions() {
        let dir = tempfile::tempdir().unwrap();
        let (mut a, mut b, _) = pair(dir.path());
        assert_eq!(holidays_of(&a), None);
        a.set_library_setting(
            crate::library_settings::HOLIDAYS,
            "uf SP
",
        )
        .unwrap();
        sync(&mut a);
        sync(&mut b);
        assert_eq!(
            holidays_of(&b).as_deref(),
            Some(
                "uf SP
"
            )
        );
        // And back: B edits, A receives.
        b.set_library_setting(
            crate::library_settings::HOLIDAYS,
            "uf RJ
anual 05-02 Recesso
",
        )
        .unwrap();
        sync(&mut b);
        sync(&mut a);
        assert_eq!(
            holidays_of(&a).as_deref(),
            Some(
                "uf RJ
anual 05-02 Recesso
"
            )
        );
        // Cleared on purpose travels as a value too.
        a.set_library_setting(crate::library_settings::HOLIDAYS, "")
            .unwrap();
        sync(&mut a);
        sync(&mut b);
        assert_eq!(holidays_of(&b).as_deref(), Some(""));
    }

    #[test]
    fn concurrent_holiday_edits_converge_to_the_one_synced_last() {
        let dir = tempfile::tempdir().unwrap();
        let (mut a, mut b, _) = pair(dir.path());
        a.set_library_setting(
            crate::library_settings::HOLIDAYS,
            "uf SP
",
        )
        .unwrap();
        b.set_library_setting(
            crate::library_settings::HOLIDAYS,
            "uf MG
",
        )
        .unwrap();
        // Neither has seen the other's edit. A goes first, then B, then A
        // again: both end with B's, the change applied last.
        sync(&mut a);
        sync(&mut b);
        sync(&mut a);
        assert_eq!(
            holidays_of(&a).as_deref(),
            Some(
                "uf MG
"
            )
        );
        assert_eq!(
            holidays_of(&b).as_deref(),
            Some(
                "uf MG
"
            )
        );
        // It was no conflict for the person to resolve.
        assert!(a.list_sync_conflicts().unwrap().is_empty());
        assert!(b.list_sync_conflicts().unwrap().is_empty());
        // The other order gives the other winner, the same on both.
        a.set_library_setting(
            crate::library_settings::HOLIDAYS,
            "uf BA
",
        )
        .unwrap();
        b.set_library_setting(
            crate::library_settings::HOLIDAYS,
            "uf CE
",
        )
        .unwrap();
        sync(&mut b);
        sync(&mut a);
        sync(&mut b);
        assert_eq!(
            holidays_of(&a).as_deref(),
            Some(
                "uf BA
"
            )
        );
        assert_eq!(
            holidays_of(&b).as_deref(),
            Some(
                "uf BA
"
            )
        );
    }

    #[test]
    fn a_computer_joining_the_folder_takes_its_holidays_without_a_conflict() {
        let dir = tempfile::tempdir().unwrap();
        let (mut a, _, _) = pair(dir.path());
        a.set_library_setting(
            crate::library_settings::HOLIDAYS,
            "uf SP
",
        )
        .unwrap();
        sync(&mut a);
        let folder = dir.path().join("Drive").join("ponte-sync.ponte");
        let mut c = Store::open(&dir.path().join("c.sqlite3")).unwrap();
        c.save_intranet_config(&config("Novo", &[folder.display().to_string()]))
            .unwrap();
        // The migration of its own local file, before it ever synced (a seed).
        c.seed_library_setting(
            crate::library_settings::HOLIDAYS,
            "uf PR
",
        )
        .unwrap();
        sync(&mut c);
        assert_eq!(
            holidays_of(&c).as_deref(),
            Some(
                "uf SP
"
            )
        );
        assert!(c.list_sync_conflicts().unwrap().is_empty());
    }

    #[test]
    fn a_late_seed_never_overwrites_what_another_computer_shared() {
        for shared in [
            "uf RJ
", "",
        ] {
            let dir = tempfile::tempdir().unwrap();
            let (mut a, mut b, _) = pair(dir.path());
            sync(&mut a);
            sync(&mut b);
            // B upgrades while offline: its own file becomes a queued seed.
            b.seed_library_setting(
                crate::library_settings::HOLIDAYS,
                "uf SP
",
            )
            .unwrap();
            // Meanwhile A shared its choice, even an intentional clear.
            a.set_library_setting(crate::library_settings::HOLIDAYS, shared)
                .unwrap();
            sync(&mut a);
            sync(&mut b);
            sync(&mut a);
            assert_eq!(holidays_of(&a).as_deref(), Some(shared));
            assert_eq!(holidays_of(&b).as_deref(), Some(shared));
        }
    }

    #[test]
    fn a_seed_kept_by_a_computer_joining_a_folder_without_holidays_is_shared() {
        let dir = tempfile::tempdir().unwrap();
        let (mut a, _, _) = pair(dir.path());
        sync(&mut a);
        let folder = dir.path().join("Drive").join("ponte-sync.ponte");
        let mut c = Store::open(&dir.path().join("c.sqlite3")).unwrap();
        c.save_intranet_config(&config("Novo", &[folder.display().to_string()]))
            .unwrap();
        c.seed_library_setting(
            crate::library_settings::HOLIDAYS,
            "uf PR
",
        )
        .unwrap();
        sync(&mut c);
        sync(&mut a);
        assert_eq!(
            holidays_of(&c).as_deref(),
            Some(
                "uf PR
"
            )
        );
        assert_eq!(
            holidays_of(&a).as_deref(),
            Some(
                "uf PR
"
            )
        );
    }

    #[test]
    fn a_copy_from_a_ponte_before_the_settings_keeps_the_holidays() {
        let dir = tempfile::tempdir().unwrap();
        let (mut a, _, _) = pair(dir.path());
        a.set_library_setting(
            crate::library_settings::HOLIDAYS,
            "uf SP
",
        )
        .unwrap();
        sync(&mut a);
        let path = dir.path().join("Drive").join("ponte-sync.ponte");
        let mut copy = crate::sharedfolder::read(&path, KEY).unwrap().unwrap();
        // What an older Ponte writes: no settings, its own schema.
        copy.payload.snapshot.settings.clear();
        copy.payload.snapshot.schema_version = SETTINGS_SCHEMA - 1;
        let h = &copy.header;
        let req = crate::sharedfolder::WriteRequest {
            lineage: &h.lineage,
            revision: h.revision + 1,
            writer: "old-writer",
            writer_name: "Antigo",
            schema_version: SETTINGS_SCHEMA - 1,
        };
        crate::sharedfolder::write(&path, KEY, &req, &copy.payload, &copy.blobs).unwrap();
        // Any change of this computer makes the next exchange write the copy.
        a.save_task(&standalone("Depois da cópia antiga")).unwrap();
        sync(&mut a);
        assert_eq!(
            holidays_of(&a).as_deref(),
            Some(
                "uf SP
"
            )
        );
        let written = crate::sharedfolder::read(&path, KEY).unwrap().unwrap();
        assert_eq!(written.payload.snapshot.settings.len(), 1);
        assert_eq!(
            written.payload.snapshot.settings[0].value,
            "uf SP
"
        );
    }

    fn foreign_planning_entry(schema: i64) -> Task {
        let dir = tempfile::tempdir().unwrap();
        let (mut a, _, _) = pair(dir.path());
        let mut task = standalone("Antes");
        task.scheduled_start = "2026-11-17T10:00".into();
        task.scheduled_end = "2026-11-17T11:00".into();
        a.save_task(&task).unwrap();
        sync(&mut a);
        let task = find(&a, "Antes");
        let path = dir.path().join("Drive").join("ponte-sync.ponte");
        let foreign_path = dir.path().join("foreign.ponte");
        let mut copy = crate::sharedfolder::read(&path, KEY).unwrap().unwrap();
        let mut edit = task.clone();
        edit.title = "Depois".into();
        edit.scheduled_start.clear();
        edit.scheduled_end.clear();
        let uid = uuid::Uuid::new_v4().to_string();
        copy.payload.applied.push(uid.clone());
        copy.payload
            .journal
            .push(crate::sharedfolder::JournalEntry {
                uid,
                created_at: "2026-11-18T12:00:00Z".into(),
                actor: "Outra pessoa".into(),
                writer: "outro".into(),
                label: "Editar tarefa".into(),
                mutation: IntranetMutation::SaveTask {
                    task: edit,
                    expected_version: None,
                    no_project: false,
                },
                base: None,
                revision: copy.header.revision,
                created: vec![],
                idents: Vec::new(),
                refs: None,
                legacy: false,
                leaves: None,
            });
        let h = &copy.header;
        let req = crate::sharedfolder::WriteRequest {
            lineage: &h.lineage,
            revision: h.revision - 1,
            writer: "outro",
            writer_name: "Outro",
            schema_version: schema,
        };
        crate::sharedfolder::write(&foreign_path, KEY, &req, &copy.payload, &copy.blobs).unwrap();
        let mut cfg = a.load_intranet_config().unwrap();
        cfg.folder_files.push(foreign_path.display().to_string());
        a.save_intranet_config(&cfg).unwrap();
        sync(&mut a);
        find(&a, "Depois")
    }

    #[test]
    fn foreign_old_schema_entry_keeps_planning() {
        let task = foreign_planning_entry(17);
        assert_eq!(task.scheduled_start, "2026-11-17T10:00");
        assert_eq!(task.scheduled_end, "2026-11-17T11:00");
    }

    #[test]
    fn foreign_new_schema_entry_can_clear_planning() {
        let task = foreign_planning_entry(SCHEDULE_SCHEMA);
        assert!(task.scheduled_start.is_empty());
        assert!(task.scheduled_end.is_empty());
    }

    #[test]
    fn a_task_without_document_in_the_lixeira_does_not_stop_the_sync() {
        let dir = tempfile::tempdir().unwrap();
        let (mut a, mut b, _) = pair(dir.path());
        let id = a
            .save_task(&standalone("Devolver a chave da sala"))
            .unwrap();
        sync(&mut a);
        sync(&mut b);
        assert_eq!(find(&b, "Devolver a chave da sala").id, id);
        // In the Lixeira its row has no document: the snapshot still travels.
        a.trash_item(crate::trash::Target {
            kind: crate::trash::Kind::Task,
            id,
        })
        .unwrap();
        sync(&mut a);
        sync(&mut b);
        assert!(b.list_tasks().unwrap().iter().all(|t| t.id != id));
        // And it comes back on both when restored.
        a.restore_item(crate::trash::Target {
            kind: crate::trash::Kind::Task,
            id,
        })
        .unwrap();
        sync(&mut a);
        sync(&mut b);
        assert_eq!(find(&b, "Devolver a chave da sala").document_id, None);
    }

    #[test]
    fn a_task_without_document_travels_and_is_attached_as_the_same_task() {
        let dir = tempfile::tempdir().unwrap();
        let (mut a, mut b, document) = pair(dir.path());

        // A creates a task without document: B receives it as such.
        a.save_task(&standalone("Renovar o certificado digital"))
            .unwrap();
        sync(&mut a);
        sync(&mut b);
        let at_b = find(&b, "Renovar o certificado digital");
        assert_eq!(at_b.document_id, None);

        // A attaches it to the document both have: B sees the same task
        // attached, not a copy.
        let id = find(&a, "Renovar o certificado digital").id;
        assert_eq!(id, at_b.id);
        a.relink_task(id, Some(document), None).unwrap();
        sync(&mut a);
        sync(&mut b);
        let tasks = b.list_tasks().unwrap();
        assert_eq!(
            tasks
                .iter()
                .filter(|t| t.title == "Renovar o certificado digital")
                .count(),
            1
        );
        assert_eq!(find(&b, "Renovar o certificado digital").id, id);
        assert_eq!(
            find(&b, "Renovar o certificado digital").document_id,
            Some(document)
        );

        // And back: B detaches it, A receives it without document.
        b.relink_task(id, None, None).unwrap();
        sync(&mut b);
        sync(&mut a);
        assert_eq!(find(&a, "Renovar o certificado digital").document_id, None);
    }

    #[test]
    fn tasks_without_document_created_on_both_sides_before_syncing_all_arrive() {
        let dir = tempfile::tempdir().unwrap();
        let (mut a, mut b, _document) = pair(dir.path());
        a.save_task(&standalone("Pedir a sala da reunião")).unwrap();
        b.save_task(&standalone("Confirmar o café da manhã"))
            .unwrap();
        sync(&mut b);
        sync(&mut a);
        sync(&mut b);
        for store in [&a, &b] {
            let tasks = store.list_tasks().unwrap();
            for title in ["Pedir a sala da reunião", "Confirmar o café da manhã"] {
                let found: Vec<_> = tasks.iter().filter(|t| t.title == title).collect();
                assert_eq!(found.len(), 1, "{title}");
                assert_eq!(found[0].document_id, None);
            }
        }
        // Same task ids on both computers.
        assert_eq!(
            find(&a, "Pedir a sala da reunião").id,
            find(&b, "Pedir a sala da reunião").id
        );
    }

    #[test]
    fn relinking_while_another_computer_edits_the_task_follows_the_conflict_rules() {
        let dir = tempfile::tempdir().unwrap();
        let (mut a, mut b, document) = pair(dir.path());
        a.save_task(&standalone("Preparar a pauta")).unwrap();
        sync(&mut a);
        sync(&mut b);
        let id = find(&a, "Preparar a pauta").id;

        // B edits the notes (the form's save, link unchanged); A relinks.
        let mut edited = find(&b, "Preparar a pauta");
        edited.notes = "Incluir o item da licitação.".into();
        b.save_task(&edited).unwrap();
        a.relink_task(id, Some(document), None).unwrap();
        sync(&mut b);
        sync(&mut a);

        // The relink was made on an older version of the task: it is a
        // conflict to resolve, like any other edit.
        let conflicts = a.list_sync_conflicts().unwrap();
        assert_eq!(conflicts.len(), 1);
        a.resolve_sync_conflict(conflicts[0].id, ConflictResolution::KeepLocal)
            .unwrap();
        sync(&mut a);
        sync(&mut b);
        for store in [&a, &b] {
            let task = find(store, "Preparar a pauta");
            assert_eq!(task.document_id, Some(document));
            assert_eq!(task.notes, "Incluir o item da licitação.");
        }
    }

    #[test]
    fn an_edit_queued_after_a_relink_does_not_overtake_it() {
        let dir = tempfile::tempdir().unwrap();
        let (mut a, mut b, document) = pair(dir.path());
        a.save_task(&standalone("Revisar a minuta")).unwrap();
        sync(&mut a);
        sync(&mut b);
        // Offline on B: edit, relink, edit again.
        let mut task = find(&b, "Revisar a minuta");
        task.notes = "Primeira nota.".into();
        b.save_task(&task).unwrap();
        b.relink_task(task.id, Some(document), None).unwrap();
        let mut task = find(&b, "Revisar a minuta");
        task.notes = "Segunda nota.".into();
        b.save_task(&task).unwrap();
        sync(&mut b);
        sync(&mut a);
        let at_a = find(&a, "Revisar a minuta");
        assert_eq!(at_a.document_id, Some(document));
        assert_eq!(at_a.notes, "Segunda nota.");
    }
}

#[cfg(test)]
mod conflict_card_tests {
    use super::*;
    use crate::trash::{Kind, Target};

    fn open(dir: &std::path::Path) -> (Store, i64, Task) {
        let mut store = Store::open(&dir.join("c.sqlite3")).unwrap();
        let document = store
            .import_capture(&crate::model::sample_capture())
            .unwrap()
            .document_id;
        let task = store.list_tasks().unwrap().remove(0);
        (store, document, task)
    }

    fn conflict(label: &str, mutation: IntranetMutation) -> SyncConflict {
        SyncConflict {
            id: 0,
            created_at: now_iso(),
            actor: "Servidor A".into(),
            item_label: label.into(),
            local_summary: String::new(),
            host_summary: String::new(),
            reason: String::new(),
            mutation,
            base: None,
            unresolved: false,
            identity: Vec::new(),
            mutation_uid: String::new(),
            resolved_at: String::new(),
            refs: None,
        }
    }

    fn save(task: &Task) -> IntranetMutation {
        IntranetMutation::SaveTask {
            task: task.clone(),
            expected_version: None,
            no_project: false,
        }
    }

    #[test]
    fn a_conflict_says_what_it_is_and_which_document_it_belongs_to() {
        let dir = tempfile::tempdir().unwrap();
        let (mut store, document, mut task) = open(dir.path());
        let text = store.document_text(document).unwrap();
        task.title = "Triar documento".into();
        let info = store.conflict_info(&conflict("Tarefa #14: Triar documento", save(&task)));
        assert_eq!(info.title, "Tarefa: Triar documento");
        assert_eq!(info.document_line, format!("Documento: {text}"));
        assert_eq!(info.origin, ConflictOrigin::ThisComputer);
        assert!(info.block.is_none());
        assert!(!info.title.contains('#') && !info.document_line.contains('#'));

        // Folder origin is read from the recorded label; no path is shown.
        let info = store.conflict_info(&conflict(
            r"[da pasta C:\Exemplo\Pasta\ponte-sync.ponte] Tarefa #14: Triar documento",
            save(&task),
        ));
        assert_eq!(info.origin, ConflictOrigin::Folder);
        assert!(!info.title.contains("Exemplo") && !info.document_line.contains("Exemplo"));

        // A task without document.
        let mut loose = Task::standalone();
        loose.title = "Renovar o certificado".into();
        let id = store.save_task(&loose).unwrap();
        loose.id = id;
        let info = store.conflict_info(&conflict("x", save(&loose)));
        assert_eq!(info.title, "Tarefa: Renovar o certificado");
        assert_eq!(info.document_line, "Tarefa sem documento");

        // Other kinds.
        let kinds = [
            (
                IntranetMutation::SaveNote {
                    document_id: document,
                    note: String::new(),
                    expected_version: None,
                },
                "Nota do documento",
            ),
            (
                IntranetMutation::SaveWorkContext {
                    document_id: document,
                    value: WorkContext::default(),
                    expected_version: None,
                },
                "Contexto de trabalho do documento",
            ),
            (
                IntranetMutation::SaveDraft {
                    document_id: document,
                    capture_id: 1,
                    kind: "resposta".into(),
                    body: String::new(),
                    materials: vec![],
                    provenance: None,
                },
                "Minuta: Resposta",
            ),
            (
                IntranetMutation::RelinkTask {
                    task_id: id,
                    document_id: Some(document),
                    expected_version: None,
                },
                "Troca de documento da tarefa: Renovar o certificado",
            ),
            (
                IntranetMutation::AddAttachment {
                    owner_kind: "document".into(),
                    owner_id: document,
                    name: "ata.pdf".into(),
                    description: String::new(),
                    data_base64: String::new(),
                },
                "Anexo: ata.pdf",
            ),
            (
                IntranetMutation::DeleteDocument { id: document },
                "Exclusão do documento",
            ),
            (
                IntranetMutation::AddDocumentLink {
                    source: document,
                    target: document,
                    kind: String::new(),
                    reason: String::new(),
                },
                "Vínculo entre documentos",
            ),
            (
                IntranetMutation::DeleteExample { uid: "u".into() },
                "Exclusão de um exemplo",
            ),
        ];
        for (mutation, title) in kinds {
            let info = store.conflict_info(&conflict("x", mutation));
            assert_eq!(info.title, title);
            assert!(!info.title.contains('#'), "{}", info.title);
        }
        // Unresolved: nothing is looked up in a library whose numbers differ.
        let mut stray = conflict("x", save(&loose));
        stray.unresolved = true;
        let info = store.conflict_info(&stray);
        assert!(info.document_line.is_empty() && info.block.is_none() && info.group_key.is_none());
    }

    #[test]
    fn a_choice_that_cannot_work_is_detected_before_the_click() {
        let dir = tempfile::tempdir().unwrap();
        let (mut store, document, mut task) = open(dir.path());
        task.title = "Triar documento".into();
        let label = "Tarefa #1: Triar documento";
        assert!(store
            .conflict_info(&conflict(label, save(&task)))
            .block
            .is_none());

        // The task alone in the Lixeira.
        let extra = {
            let mut t = Task::new(document);
            t.title = "Outra tarefa".into();
            t.id = store.save_task(&t).unwrap();
            t
        };
        store
            .trash_item(Target {
                kind: Kind::Task,
                id: extra.id,
            })
            .unwrap();
        let block = store
            .conflict_info(&conflict(label, save(&extra)))
            .block
            .unwrap();
        assert_eq!(
            (block.kind, block.item),
            (BlockKind::Trashed, BlockedItem::Task)
        );
        assert_eq!(block.name, "Outra tarefa");
        assert!(
            block_note(&block, "desta tarefa").contains("restaure a tarefa em Ajustes ▸ Lixeira")
        );

        // The document in the Lixeira: the note, the task and the document itself.
        let text = store.document_text(document).unwrap();
        store
            .trash_item(Target {
                kind: Kind::Document,
                id: document,
            })
            .unwrap();
        for mutation in [
            save(&task),
            IntranetMutation::SaveNote {
                document_id: document,
                note: String::new(),
                expected_version: None,
            },
        ] {
            let info = store.conflict_info(&conflict(label, mutation));
            let block = info.block.clone().unwrap();
            assert_eq!(
                (block.kind, block.item),
                (BlockKind::Trashed, BlockedItem::Document)
            );
            assert_eq!(block.name, text);
            assert!(block.can_open_trash());
            let note = block_note(&block, info.noun);
            assert!(
                note.contains(&text) && note.contains("Dispensar o aviso"),
                "{note}"
            );
            assert!(note.contains("excluído em "));
            // The document is still named in the card.
            assert_eq!(info.document_line, format!("Documento: {text}"));
        }
        // Restoring the document is expected, not blocked.
        let info = store.conflict_info(&conflict(
            "x",
            IntranetMutation::RestoreItem {
                kind: "document".into(),
                id: document,
            },
        ));
        assert!(info.block.is_none());

        // An item that no longer exists at all.
        let gone = IntranetMutation::SaveNote {
            document_id: 9999,
            note: String::new(),
            expected_version: None,
        };
        let block = store.conflict_info(&conflict("x", gone)).block.unwrap();
        assert_eq!(block.kind, BlockKind::Missing);
        assert!(!block.can_open_trash());
        assert!(block_note(&block, "desta nota").contains("não existe mais"));
        let mut ghost = task.clone();
        ghost.id = 9999;
        ghost.document_id = None;
        let block = store
            .conflict_info(&conflict("x", save(&ghost)))
            .block
            .unwrap();
        assert_eq!(
            (block.kind, block.item),
            (BlockKind::Missing, BlockedItem::Task)
        );
    }

    #[test]
    fn resolution_errors_name_the_item_and_say_what_to_do() {
        let dir = tempfile::tempdir().unwrap();
        let (mut store, document, mut task) = open(dir.path());
        task.title = "Triar documento".into();
        let text = store.document_text(document).unwrap();
        store
            .trash_item(Target {
                kind: Kind::Document,
                id: document,
            })
            .unwrap();
        let c = conflict("Tarefa #14: Triar documento", save(&task));
        let info = store.conflict_info(&c);
        let raw = "Documento na lixeira. Restaure-o antes de usar ou importar novamente.";
        let said = explain_resolve_error(IntranetMode::SharedFolder, Some(&info), raw);
        assert!(
            said.contains("Tarefa: Triar documento") && said.contains(&text),
            "{said}"
        );
        assert!(said.contains("Ajustes ▸ Lixeira") && !said.contains("Restaure-o antes"));

        let plain = ConflictInfo {
            block: None,
            ..info.clone()
        };
        let said = explain_resolve_error(IntranetMode::Client, Some(&plain), raw);
        assert!(said.contains("Lixeira") && said.contains("Tarefa: Triar documento"));
        let said =
            explain_resolve_error(IntranetMode::Client, Some(&plain), "Tarefa não encontrada.");
        assert!(said.contains("não existe mais no acervo"));
        let said = explain_resolve_error(
            IntranetMode::SharedFolder,
            Some(&plain),
            "A sincronização com o computador principal ainda não terminou. Sincronize e tente de novo.",
        );
        assert!(said.contains("pasta compartilhada") && !said.contains("computador principal"));
        let said = explain_resolve_error(
            IntranetMode::Client,
            Some(&plain),
            "Conflito de edição simultânea: este registro já foi atualizado",
        );
        assert!(said.contains("O item mudou de novo"));
        let said = explain_resolve_error(IntranetMode::Client, Some(&plain), "falha estranha");
        assert!(said.contains("falha estranha") && said.contains("Tarefa: Triar documento"));
        assert!(!said.contains('\\'));
    }

    #[test]
    fn words_follow_the_way_of_working() {
        let own = ConflictWords::new(IntranetMode::SharedFolder, ConflictOrigin::ThisComputer);
        let foreign = ConflictWords::new(IntranetMode::SharedFolder, ConflictOrigin::Folder);
        let client = ConflictWords::new(IntranetMode::Client, ConflictOrigin::ThisComputer);
        assert_eq!(own.other_column(), "Na pasta compartilhada");
        assert_eq!(client.other_column(), "No computador principal");
        assert_eq!(own.keep_other_button(), "Usar só a versão da pasta…");
        assert_eq!(
            client.keep_other_button(),
            "Usar só a do computador principal…"
        );
        assert_eq!(foreign.mine_column(), "Versão do outro aparelho");
        assert_eq!(own.mine_column(), "Sua versão");
        for words in [own, foreign] {
            for resolution in [
                ConflictResolution::Merge,
                ConflictResolution::KeepLocal,
                ConflictResolution::KeepHost,
            ] {
                assert!(!words
                    .confirmation(resolution, 1, 1)
                    .contains("computador principal"));
                assert!(!words.done(resolution).contains("computador principal"));
            }
            assert!(!words.merge_hover().contains("computador principal"));
        }
        assert!(!ConflictWords::intro(IntranetMode::SharedFolder, 2).contains("principal"));
        assert!(ConflictWords::intro(IntranetMode::Client, 1).contains("computador principal"));
    }

    #[test]
    fn the_change_text_names_what_the_edit_changed() {
        let dir = tempfile::tempdir().unwrap();
        let (store, _document, task) = open(dir.path());
        let mut done = task.clone();
        done.status = "concluida".into();
        let mut c = conflict("x", save(&done));
        c.base = Some(save(&task));
        assert_eq!(store.conflict_change_text(&c), "Situação: Concluída");
    }

    fn recorded(label: &str, actor: &str, at: &str, mutation: IntranetMutation) -> SyncConflict {
        let mut c = conflict(label, mutation);
        c.actor = actor.into();
        c.created_at = at.into();
        c
    }

    const FOLDER: &str = r"[da pasta C:\Exemplo\Pasta\ponte-sync.ponte] Tarefa #1: x";

    #[test]
    fn only_a_series_from_the_same_device_is_grouped_and_ordered_by_time() {
        let dir = tempfile::tempdir().unwrap();
        let (mut store, _document, task) = open(dir.path());
        let relink = IntranetMutation::RelinkTask {
            task_id: task.id,
            document_id: None,
            expected_version: None,
        };
        store
            .keep_conflicts(&[
                // Recorded first, but the later change.
                recorded(FOLDER, "Celular", "2026-11-11T12:00:00+00:00", save(&task)),
                // Recorded second, but the earlier change.
                recorded(FOLDER, "Celular", "2026-11-11T09:00:00+00:00", save(&task)),
                // Another device.
                recorded(FOLDER, "Tablet", "2026-11-11T10:00:00+00:00", save(&task)),
                // Another origin.
                recorded("x", "Celular", "2026-11-11T10:00:00+00:00", save(&task)),
                // Another kind of change to the same task.
                recorded(FOLDER, "Celular", "2026-11-11T11:00:00+00:00", relink),
            ])
            .unwrap();
        let views = store.conflict_views().unwrap();
        let infos: Vec<ConflictInfo> = views.iter().map(|v| v.info.clone()).collect();
        let groups = group_conflicts(&infos);
        assert_eq!(groups.len(), 4, "{groups:?}");
        let series: Vec<&Vec<usize>> = groups.iter().filter(|g| g.len() > 1).collect();
        assert_eq!(series.len(), 1);
        // The earlier change (recorded later, higher id) comes first.
        assert_eq!(series[0], &vec![1, 0]);
        // Everything is about one task, so the cards sit next to each other.
        assert!(infos.iter().all(|i| i.item_key == infos[0].item_key));
        // Unrelated kinds and unnumbered items are never in a series.
        let alone = |key: Option<&str>| ConflictInfo {
            group_key: key.map(str::to_owned),
            ..infos[0].clone()
        };
        let mut two = vec![alone(None), alone(None)];
        two[1].id += 1;
        assert_eq!(group_conflicts(&two), vec![vec![0], vec![1]]);
    }

    #[test]
    fn two_sides_count_as_equal_only_when_everything_is_known_to_match() {
        let dir = tempfile::tempdir().unwrap();
        let (mut store, document, task) = open(dir.path());
        let host = store.list_tasks().unwrap().remove(0);
        assert!(store.conflict_info(&conflict("x", save(&host))).equal);

        // A field the table does not show.
        let mut other = host.clone();
        other.dependencies = vec![9999];
        assert!(!store.conflict_info(&conflict("x", save(&other))).equal);
        // A new task, and a task that is gone.
        let mut fresh = host.clone();
        fresh.id = 0;
        fresh.title = "Nova tarefa".into();
        assert!(!store.conflict_info(&conflict("x", save(&fresh))).equal);
        let mut ghost = host.clone();
        ghost.id = 9999;
        let info = store.conflict_info(&conflict("x", save(&ghost)));
        assert!(!info.equal && info.block.is_some());

        // Atendimentos: new, equal, and different only in what is not shown.
        let mut attendance = crate::saiop::SaiopAttendance::new_manual();
        attendance.reference_raw = "ORG-ATE-2026/0001".into();
        let new = IntranetMutation::SaveSaiopAttendance {
            attendance: attendance.clone(),
            expected_version: None,
        };
        assert!(!store.conflict_info(&conflict("x", new)).equal);
        let id = store.save_saiop_attendance(&attendance, None).unwrap();
        let mut saved = store
            .list_saiop_attendances()
            .unwrap()
            .into_iter()
            .find(|a| a.id == id)
            .unwrap();
        let same = IntranetMutation::SaveSaiopAttendance {
            attendance: saved.clone(),
            expected_version: None,
        };
        assert!(store.conflict_info(&conflict("x", same)).equal);
        saved.tags = vec!["urgente".into()];
        let tagged = IntranetMutation::SaveSaiopAttendance {
            attendance: saved,
            expected_version: None,
        };
        let c = conflict("x", tagged);
        assert!(store.conflict_differences(&c).is_empty());
        assert!(!store.conflict_info(&c).equal);

        // A note: equal only when the document could be read and matches.
        let note = |text: &str| IntranetMutation::SaveNote {
            document_id: document,
            note: text.into(),
            expected_version: None,
        };
        let current = store.load_document(document).unwrap().note;
        assert!(store.conflict_info(&conflict("x", note(&current))).equal);
        assert!(!store.conflict_info(&conflict("x", note("outra"))).equal);
        let _ = task;
    }

    #[test]
    fn nothing_is_looked_up_while_a_translation_of_numbers_is_pending() {
        let dir = tempfile::tempdir().unwrap();
        let (mut store, document, task) = open(dir.path());
        store.keep_conflicts(&[conflict("x", save(&task))]).unwrap();
        let normal = store.conflict_views().unwrap();
        assert!(!normal[0].info.waiting_sync);
        assert!(normal[0]
            .info
            .document_line
            .contains(&store.document_text(document).unwrap()));
        store
            .conn
            .execute(
                "INSERT INTO offline_id_map(kind,local_id,target_id) VALUES('x',5,NULL)",
                [],
            )
            .unwrap();
        let waiting = store.conflict_views().unwrap();
        let view = &waiting[0];
        assert!(view.info.waiting_sync);
        assert!(view.info.document_line.is_empty() && view.info.block.is_none());
        assert!(view.info.group_key.is_none() && !view.info.equal);
        assert!(view.differences.is_empty());
        assert!(!view.info.title.contains(&task.title));
        assert!(waiting_sync_note(IntranetMode::SharedFolder).contains("pasta compartilhada"));
        assert!(waiting_sync_note(IntranetMode::Client).contains("computador principal"));
    }

    #[test]
    fn dismissing_earlier_conflicts_is_all_or_nothing_and_only_within_the_series() {
        let dir = tempfile::tempdir().unwrap();
        let (mut store, _document, mut task) = open(dir.path());
        let before = store.list_tasks().unwrap();
        let times = [
            "2026-11-11T09:00:00+00:00",
            "2026-11-11T10:00:00+00:00",
            "2026-11-11T11:00:00+00:00",
        ];
        let add = |store: &mut Store, task: &mut Task, actor: &str| {
            let mut list = Vec::new();
            for (status, at) in ["concluida", "pendente", "em analise"].iter().zip(times) {
                task.status = (*status).into();
                list.push(recorded("Tarefa #1: x", actor, at, save(task)));
            }
            store.keep_conflicts(&list).unwrap();
        };
        add(&mut store, &mut task, "Celular");
        let stored = store.list_sync_conflicts().unwrap();
        let (a, b, c) = (stored[0].id, stored[1].id, stored[2].id);
        // An id that does not exist: nothing is dismissed.
        assert!(store.dismiss_earlier_conflicts(c, &[a, 99_999]).is_err());
        assert_eq!(store.list_sync_conflicts().unwrap().len(), 3);
        // The "last" is not the latest: refused.
        assert!(store.dismiss_earlier_conflicts(a, &[b, c]).is_err());
        // Repeated or including the last: refused.
        assert!(store.dismiss_earlier_conflicts(c, &[a, a]).is_err());
        assert!(store.dismiss_earlier_conflicts(c, &[a, c]).is_err());
        assert!(store.dismiss_earlier_conflicts(c, &[]).is_err());
        assert_eq!(store.list_sync_conflicts().unwrap().len(), 3);
        // A conflict of another device is not in the series.
        add(&mut store, &mut task, "Tablet");
        let other = store
            .list_sync_conflicts()
            .unwrap()
            .into_iter()
            .find(|x| x.actor == "Tablet")
            .unwrap()
            .id;
        assert!(store.dismiss_earlier_conflicts(c, &[a, other]).is_err());
        assert_eq!(store.list_sync_conflicts().unwrap().len(), 6);
        // The ordinary case.
        assert_eq!(store.dismiss_earlier_conflicts(c, &[a, b]).unwrap(), 2);
        let left: Vec<i64> = store
            .list_sync_conflicts()
            .unwrap()
            .iter()
            .map(|x| x.id)
            .collect();
        assert!(left.contains(&c) && !left.contains(&a) && !left.contains(&b));
        assert_eq!(left.len(), 4);
        // The library did not change.
        assert_eq!(before.len(), store.list_tasks().unwrap().len());
        assert_eq!(before[0].status, store.list_tasks().unwrap()[0].status);
    }

    #[test]
    fn a_failure_to_read_never_looks_like_an_absent_item() {
        let dir = tempfile::tempdir().unwrap();
        let (store, document, task) = open(dir.path());
        store.conn.execute("DROP TABLE trash", []).unwrap();
        assert!(store.document_state(document).is_err());
        assert!(store.task_state(task.id).is_err());
        let info = store.conflict_info(&conflict("x", save(&task)));
        assert!(info.unchecked);
        assert!(info.block.is_none() && !info.equal);
    }

    #[test]
    fn restoring_a_task_under_a_trashed_document_says_so_before_the_click() {
        let dir = tempfile::tempdir().unwrap();
        let (mut store, document, _task) = open(dir.path());
        let mut extra = Task::new(document);
        extra.title = "Outra tarefa".into();
        let id = store.save_task(&extra).unwrap();
        store
            .trash_item(Target {
                kind: Kind::Task,
                id,
            })
            .unwrap();
        let restore = IntranetMutation::RestoreItem {
            kind: "task".into(),
            id,
        };
        // The document is active: nothing in the way.
        assert!(store
            .conflict_info(&conflict("x", restore.clone()))
            .block
            .is_none());
        store
            .trash_item(Target {
                kind: Kind::Document,
                id: document,
            })
            .unwrap();
        let info = store.conflict_info(&conflict("x", restore));
        let block = info.block.unwrap();
        assert_eq!(block.kind, BlockKind::ParentTrashed);
        assert!(block.can_open_trash());
        assert!(block_note(&block, info.noun).contains("Restaure primeiro o documento"));
    }

    #[test]
    fn an_already_resolved_conflict_is_not_reported_as_a_missing_item() {
        let said = explain_resolve_error(
            IntranetMode::Client,
            None,
            "Conflito de edição não encontrado.",
        );
        assert!(said.contains("já foi resolvido") && !said.contains("não existe mais"));
        // A block does not hijack an error about something else.
        let dir = tempfile::tempdir().unwrap();
        let (store, _document, task) = open(dir.path());
        let mut info = store.conflict_info(&conflict("x", save(&task)));
        info.block = Some(ConflictBlock {
            kind: BlockKind::Trashed,
            item: BlockedItem::Document,
            name: "ORG-X — título".into(),
            deleted_at: None,
        });
        let said = explain_resolve_error(IntranetMode::Client, Some(&info), "falha estranha");
        assert!(said.contains("falha estranha") && !said.contains("Lixeira"));
        let said = explain_resolve_error(
            IntranetMode::Client,
            Some(&info),
            "Documento na lixeira. Restaure-o antes de usar ou importar novamente.",
        );
        assert!(said.contains("ORG-X — título"));
    }

    #[test]
    fn this_computers_own_changes_are_not_called_another_device() {
        assert_eq!(
            ConflictOrigin::of("[deste computador] Tarefa #1: x"),
            ConflictOrigin::ThisComputer
        );
        assert_eq!(ConflictOrigin::of(FOLDER), ConflictOrigin::Folder);
        assert_eq!(
            ConflictOrigin::of("Tarefa #1: x"),
            ConflictOrigin::ThisComputer
        );
        let own = ConflictWords::new(
            IntranetMode::SharedFolder,
            ConflictOrigin::of("[deste computador] x"),
        );
        assert_eq!(own.keep_mine_button(), "Usar só a minha versão…");
        assert_eq!(own.mine_column(), "Sua versão");
    }
}

#[cfg(test)]
mod resources_sync_tests {
    use super::*;
    use crate::resources::{Resource, ResourceUse, UseStatus};

    const KEY: &str = "senha-de-teste-123";
    const DAY: &str = "2099-01-05";

    fn config(member: &str, files: &[String]) -> IntranetConfig {
        IntranetConfig {
            mode: IntranetMode::SharedFolder,
            member_name: member.into(),
            folder_files: files.to_vec(),
            folder_key: KEY.into(),
            ..IntranetConfig::default()
        }
    }

    fn sync(store: &mut Store) -> FolderSyncReport {
        let cfg = store.load_intranet_config().unwrap();
        store
            .sync_with_folders(&cfg, KEY, false, &crate::ai::Reporter::silent())
            .unwrap()
    }

    /// Two computers sharing a library that has one document.
    fn pair(dir: &std::path::Path) -> (Store, Store, i64) {
        let folder = dir.join("Drive").join("ponte-sync.ponte");
        std::fs::create_dir_all(folder.parent().unwrap()).unwrap();
        let files = vec![folder.display().to_string()];
        let mut a = Store::open(&dir.join("a.sqlite3")).unwrap();
        a.save_intranet_config(&config("Servidor A", &files))
            .unwrap();
        let document = a
            .import_capture(&crate::model::sample_capture())
            .unwrap()
            .document_id;
        sync(&mut a);
        let mut b = Store::open(&dir.join("b.sqlite3")).unwrap();
        b.save_intranet_config(&config("Servidor B", &files))
            .unwrap();
        sync(&mut b);
        (a, b, document)
    }

    fn capture_numbered(number: &str) -> crate::model::Capture {
        let mut capture = crate::model::sample_capture();
        capture.request_id = uuid::Uuid::new_v4().to_string();
        capture.document_number = number.into();
        capture.source_url = format!(
            "https://www.sigadoc.mt.gov.br/sigaex/app/expediente/doc?sigla={}",
            number.replace('/', "%2F")
        );
        capture
    }

    fn resource(store: &mut Store, name: &str, quantity: u32) -> Resource {
        let uid = store
            .save_resource(
                &Resource {
                    name: name.into(),
                    kind: "sala".into(),
                    quantity,
                    ..Resource::default()
                },
                None,
            )
            .unwrap();
        store
            .list_resources()
            .unwrap()
            .into_iter()
            .find(|r| r.uid == uid)
            .unwrap()
    }

    fn booking(resource: &Resource, who: &str, start: &str, end: &str) -> ResourceUse {
        ResourceUse {
            resource_uid: resource.uid.clone(),
            who: who.into(),
            start: format!("{DAY}T{start}"),
            end: format!("{DAY}T{end}"),
            ..ResourceUse::default()
        }
    }

    fn uses_of(store: &Store) -> Vec<ResourceUse> {
        store.list_resource_uses().unwrap()
    }

    #[test]
    fn resources_and_uses_travel_through_the_folders_with_their_links_translated() {
        let dir = tempfile::tempdir().unwrap();
        let (mut a, mut b, shared_document) = pair(dir.path());
        let room = resource(&mut a, "Sala de reuniões do 2º andar", 1);
        let mut first = booking(&room, "Servidor A", "09:00", "10:00");
        first.document_id = Some(shared_document);
        first.sector = "Setor Jurídico".into();
        let first_uid = a.save_resource_use(&first, None).unwrap();
        sync(&mut a);
        let report = sync(&mut b);
        assert_eq!(report.conflicts, 0);
        // The same identities, versions and link on the other computer.
        assert_eq!(b.list_resources().unwrap(), a.list_resources().unwrap());
        assert_eq!(b.resource_version(&room.uid).unwrap(), 1);
        assert_eq!(b.resource_use_version(&first_uid).unwrap(), 1);
        let on_b = uses_of(&b);
        assert_eq!(on_b.len(), 1);
        assert_eq!(on_b[0].document_id, Some(shared_document));
        assert_eq!(on_b[0].sector, "Setor Jurídico");
        assert_eq!(on_b[0].created_by, "Servidor A");

        // Each makes a document offline (they get the same number on both
        // computers) and books the room for it: the links must follow the
        // numbers the documents get in the shared library.
        let doc_a = a
            .import_capture(&capture_numbered("ORG-OFI-2026/00431"))
            .unwrap();
        let doc_b = b
            .import_capture(&capture_numbered("ORG-OFI-2026/00432"))
            .unwrap();
        assert_eq!(doc_a.document_id, doc_b.document_id, "same number on both");
        let task_b = b
            .list_tasks()
            .unwrap()
            .into_iter()
            .find(|t| t.document_id == Some(doc_b.document_id))
            .unwrap();
        let attendance_b = b
            .list_saiop_attendances()
            .unwrap()
            .into_iter()
            .find(|x| x.document_id == Some(doc_b.document_id))
            .unwrap();
        let mut second = booking(&room, "Servidor B", "10:00", "11:00");
        second.document_id = Some(doc_b.document_id);
        second.task_id = Some(task_b.id);
        second.saiop_id = Some(attendance_b.id);
        let second_uid = b.save_resource_use(&second, None).unwrap();
        sync(&mut a);
        let report = sync(&mut b);
        assert_eq!(
            report.conflicts,
            0,
            "{:?}",
            b.list_sync_conflicts().unwrap()
        );
        sync(&mut a);
        for store in [&a, &b] {
            let item = uses_of(store)
                .into_iter()
                .find(|u| u.uid == second_uid)
                .expect("the booking arrived");
            let document = store.load_document(item.document_id.unwrap()).unwrap();
            assert_eq!(
                document.capture.document_number, "ORG-OFI-2026/00432",
                "the link follows the document, not its old number"
            );
            let task = store
                .list_tasks()
                .unwrap()
                .into_iter()
                .find(|t| Some(t.id) == item.task_id)
                .expect("the task link was translated");
            assert_eq!(task.document_id, item.document_id);
            let attendance = store
                .list_saiop_attendances()
                .unwrap()
                .into_iter()
                .find(|x| Some(x.id) == item.saiop_id)
                .expect("the atendimento link was translated");
            assert_eq!(attendance.document_id, item.document_id);
        }
        assert_eq!(uses_of(&a).len(), 2);
    }

    #[test]
    fn a_slot_booked_offline_on_two_computers_ends_as_one_booking_and_one_conflict() {
        let dir = tempfile::tempdir().unwrap();
        let (mut a, mut b, _) = pair(dir.path());
        let room = resource(&mut a, "Sala de reuniões do 2º andar", 1);
        sync(&mut a);
        sync(&mut b);
        // Neither knows about the other's booking.
        let a_uid = a
            .save_resource_use(&booking(&room, "Servidor A", "09:00", "10:00"), None)
            .unwrap();
        let mut theirs = booking(&room, "Servidor B", "09:30", "10:30");
        theirs.purpose = "Reunião do Setor Jurídico".into();
        let b_uid = b.save_resource_use(&theirs, None).unwrap();
        assert_eq!(uses_of(&b).len(), 1, "valid here until the exchange");

        assert_eq!(sync(&mut a).conflicts, 0);
        let report = sync(&mut b);
        assert_eq!(report.conflicts, 1, "{}", report.summary());
        // Exactly one booking is valid, on both sides.
        sync(&mut a);
        for store in [&a, &b] {
            let uses = uses_of(store);
            assert_eq!(uses.len(), 1);
            assert_eq!(uses[0].uid, a_uid);
        }
        // Nothing was lost: the refused booking waits as a conflict that says
        // why.
        let conflicts = b.list_sync_conflicts().unwrap();
        assert_eq!(conflicts.len(), 1);
        assert!(
            conflicts[0]
                .reason
                .starts_with(crate::resources::HORARIO_OCUPADO),
            "{}",
            conflicts[0].reason
        );
        assert!(conflicts[0]
            .reason
            .contains("já está reservado por Servidor A até 05/01/2099 10:00"));
        let IntranetMutation::SaveResourceUse { item, .. } = &conflicts[0].mutation else {
            panic!("the booking is kept whole");
        };
        assert_eq!(item.uid, b_uid);
        assert_eq!(item.purpose, "Reunião do Setor Jurídico");
        let views = b.conflict_views().unwrap();
        assert_eq!(
            views[0].info.title,
            "Uso: Sala de reuniões do 2º andar — Servidor B"
        );
        assert!(!views[0].info.equal);
        // "Usar só a minha versão" cannot work, and the card says what to do.
        let id = conflicts[0].id;
        let error = b
            .resolve_sync_conflict(id, ConflictResolution::KeepLocal)
            .unwrap_err()
            .to_string();
        assert!(
            error.starts_with(crate::resources::HORARIO_OCUPADO),
            "{error}"
        );
        let said = explain_resolve_error(IntranetMode::SharedFolder, Some(&views[0].info), &error);
        assert!(
            said.contains("já está reservado por Servidor A até 05/01/2099 10:00.")
                && !said.contains("horario-ocupado")
                && said.contains("mude o horário")
                && said.contains("Dispensar o aviso"),
            "{said}"
        );
        assert_eq!(b.list_sync_conflicts().unwrap().len(), 1, "still there");
        // Moving it to a free slot works, and the notice is dismissed.
        let mut moved = item.clone();
        moved.start = format!("{DAY}T10:00");
        moved.end = format!("{DAY}T11:00");
        b.save_resource_use(&moved, None).unwrap();
        b.resolve_sync_conflict(id, ConflictResolution::KeepHost)
            .unwrap();
        assert!(b.list_sync_conflicts().unwrap().is_empty());
        sync(&mut b);
        sync(&mut a);
        assert_eq!(uses_of(&a).len(), 2);
    }

    #[test]
    fn a_booking_replayed_later_never_becomes_a_lost_change() {
        // A loan registered "now" occupies until now when it is replayed,
        // which can be much later: if that clashes, it is a conflict.
        let dir = tempfile::tempdir().unwrap();
        let (mut a, mut b, _) = pair(dir.path());
        let projector = resource(&mut a, "Projetor", 1);
        sync(&mut a);
        sync(&mut b);
        let past = chrono::Local::now().naive_local() - chrono::Duration::hours(6);
        let moment =
            |hours: i64| crate::resources::format_moment(past + chrono::Duration::hours(hours));
        // B reserves a slot an hour after the loan was meant to end.
        let reservation = ResourceUse {
            resource_uid: projector.uid.clone(),
            who: "Servidor B".into(),
            start: moment(2),
            end: moment(3),
            ..ResourceUse::default()
        };
        // A's loan, made before it, is valid when made (not yet late).
        let loan = ResourceUse {
            resource_uid: projector.uid.clone(),
            who: "Servidor A".into(),
            start: moment(0),
            end: format!("{DAY}T10:00"),
            status: UseStatus::InUse,
            ..ResourceUse::default()
        };
        a.save_resource_use(&loan, None).unwrap();
        b.save_resource_use(&reservation, None).unwrap();
        assert_eq!(sync(&mut a).conflicts, 0);
        let report = sync(&mut b);
        // Nothing is lost either way: a booking that no longer fits is a
        // conflict that keeps it whole.
        assert_eq!(report.conflicts, b.list_sync_conflicts().unwrap().len());
        let kept = uses_of(&b).len() + b.list_sync_conflicts().unwrap().len();
        assert_eq!(kept, 2);
    }

    #[test]
    fn offline_edits_of_one_resource_or_use_become_conflicts_that_merge_field_by_field() {
        let dir = tempfile::tempdir().unwrap();
        let (mut a, mut b, _) = pair(dir.path());
        let room = resource(&mut a, "Auditório", 2);
        let uid = a
            .save_resource_use(&booking(&room, "Servidor A", "09:00", "10:00"), None)
            .unwrap();
        sync(&mut a);
        sync(&mut b);

        // A changes where the room is and the purpose; B changes the
        // quantity and the sector of the same two items, offline.
        let mut room_a = a.list_resources().unwrap().remove(0);
        room_a.location = "Térreo".into();
        a.save_resource(&room_a, None).unwrap();
        let mut use_a = uses_of(&a).remove(0);
        use_a.purpose = "Palestra".into();
        a.save_resource_use(&use_a, None).unwrap();
        let mut room_b = b.list_resources().unwrap().remove(0);
        room_b.quantity = 3;
        b.save_resource(&room_b, None).unwrap();
        let mut use_b = uses_of(&b).remove(0);
        use_b.sector = "Setor Administrativo".into();
        b.save_resource_use(&use_b, None).unwrap();

        sync(&mut a);
        let report = sync(&mut b);
        assert_eq!(report.conflicts, 2, "{}", report.summary());
        let views = b.conflict_views().unwrap();
        assert_eq!(views.len(), 2);
        let titles: Vec<String> = views.iter().map(|v| v.info.title.clone()).collect();
        assert!(
            titles.contains(&"Recurso: Auditório".to_owned()),
            "{titles:?}"
        );
        assert!(
            titles.contains(&"Uso: Auditório — Servidor A".to_owned()),
            "{titles:?}"
        );
        for view in views.iter() {
            assert!(!view.info.equal && view.info.block.is_none());
            assert!(!view.differences.is_empty(), "{}", view.info.title);
            assert!(!view.change_text.is_empty());
        }
        let resource_view = views
            .iter()
            .find(|v| v.info.title.starts_with("Recurso"))
            .unwrap();
        let labels: Vec<&str> = resource_view
            .differences
            .iter()
            .map(|d| d.label.as_str())
            .collect();
        assert_eq!(labels, ["Quantidade", "Onde fica"]);
        assert_eq!(resource_view.change_text, "Quantidade: 3");
        for view in views.iter() {
            b.resolve_sync_conflict(view.conflict.id, ConflictResolution::Merge)
                .unwrap();
        }
        assert!(b.list_sync_conflicts().unwrap().is_empty());
        sync(&mut b);
        sync(&mut a);
        for store in [&a, &b] {
            let room = store.list_resources().unwrap().remove(0);
            assert_eq!((room.location.as_str(), room.quantity), ("Térreo", 3));
            let item = uses_of(store).remove(0);
            assert_eq!(item.uid, uid);
            assert_eq!(
                (item.purpose.as_str(), item.sector.as_str()),
                ("Palestra", "Setor Administrativo")
            );
        }
    }

    #[test]
    fn the_card_of_a_resource_or_a_use_names_it_and_knows_when_both_sides_agree() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("c.sqlite3")).unwrap();
        let room = resource(&mut store, "Sala de reuniões do 2º andar", 1);
        let mut item = booking(&room, "Servidor A", "09:00", "10:00");
        let uid = store.save_resource_use(&item, None).unwrap();
        item = uses_of(&store).remove(0);
        assert_eq!(item.uid, uid);
        let conflict = |mutation: IntranetMutation| SyncConflict {
            id: 0,
            created_at: now_iso(),
            actor: "Servidor A".into(),
            item_label: "x".into(),
            local_summary: String::new(),
            host_summary: String::new(),
            reason: String::new(),
            mutation,
            base: None,
            unresolved: false,
            identity: Vec::new(),
            mutation_uid: String::new(),
            resolved_at: String::new(),
            refs: None,
        };
        let save_use = |item: &ResourceUse| {
            conflict(IntranetMutation::SaveResourceUse {
                item: item.clone(),
                expected_version: None,
            })
        };
        let save_resource = |resource: &Resource| {
            conflict(IntranetMutation::SaveResource {
                resource: resource.clone(),
                expected_version: None,
            })
        };
        let info = store.conflict_info(&save_use(&item));
        assert_eq!(info.title, "Uso: Sala de reuniões do 2º andar — Servidor A");
        assert_eq!(info.noun, "deste uso");
        assert_eq!(info.item_key, Some(format!("resource_use:{uid}")));
        assert!(info.group_key.is_some());
        assert!(info.equal, "the library holds exactly this");
        // The dates the store sets do not make it different...
        let mut stamped = item.clone();
        stamped.updated_at = "outra data".into();
        stamped.created_by = "outra pessoa".into();
        assert!(store.conflict_info(&save_use(&stamped)).equal);
        // ...anything the change carries does.
        for change in [
            (|u: &mut ResourceUse| u.who = "Servidor B".into()) as fn(&mut ResourceUse),
            |u| u.notes = "nota".into(),
            |u| u.purpose = "outra".into(),
            |u| u.quantity = 2,
            |u| u.end = format!("{DAY}T10:30"),
            |u| u.status = UseStatus::Cancelled,
            |u| u.document_id = Some(1),
        ] {
            let mut changed = item.clone();
            change(&mut changed);
            assert!(!store.conflict_info(&save_use(&changed)).equal);
        }
        // Not in the library at all: not equal.
        let mut missing = item.clone();
        missing.uid = "c".repeat(32);
        assert!(!store.conflict_info(&save_use(&missing)).equal);

        let info = store.conflict_info(&save_resource(&room));
        assert_eq!(info.title, "Recurso: Sala de reuniões do 2º andar");
        assert_eq!(info.noun, "deste recurso");
        assert!(info.equal);
        let mut changed = room.clone();
        changed.location = "2º andar".into();
        assert!(!store.conflict_info(&save_resource(&changed)).equal);
        changed = room.clone();
        changed.status = crate::resources::ResourceStatus::Inactive;
        assert!(!store.conflict_info(&save_resource(&changed)).equal);

        // Deletions are named too, and the labels of the queue say what they are.
        let info = store.conflict_info(&conflict(IntranetMutation::DeleteResource {
            uid: room.uid.clone(),
            expected_version: None,
        }));
        assert_eq!(info.title, "Exclusão de um recurso");
        let delete_use = IntranetMutation::DeleteResourceUse {
            uid: uid.clone(),
            expected_version: None,
        };
        assert_eq!(
            store.conflict_info(&conflict(delete_use.clone())).title,
            "Exclusão de um uso de recurso"
        );
        assert_eq!(mutation_label(&delete_use), "Exclusão de uso de recurso");
        assert_eq!(
            mutation_label(&save_use(&item).mutation),
            "Uso de recurso: Servidor A (05/01/2099 09:00 a 05/01/2099 10:00)"
        );
        assert_eq!(
            mutation_label(&save_resource(&room).mutation),
            "Recurso \"Sala de reuniões do 2º andar\""
        );
        assert_eq!(crate::labels::item_kind("resource"), "recurso");
        assert_eq!(crate::labels::item_kind("resource_use"), "uso de recurso");
        // A series of edits of one use is merged in the queue, keeping the
        // version the first one saw.
        let first = IntranetMutation::SaveResourceUse {
            item: item.clone(),
            expected_version: Some(4),
        };
        let second = IntranetMutation::SaveResourceUse {
            item: stamped,
            expected_version: Some(5),
        };
        assert_eq!(mutation_target_key(&first), mutation_target_key(&second));
        let IntranetMutation::SaveResourceUse {
            expected_version, ..
        } = preserve_original_base_version(&first, second)
        else {
            panic!("same kind");
        };
        assert_eq!(expected_version, Some(4));
        let first = IntranetMutation::SaveResource {
            resource: room.clone(),
            expected_version: Some(2),
        };
        let second = IntranetMutation::SaveResource {
            resource: room.clone(),
            expected_version: Some(3),
        };
        let IntranetMutation::SaveResource {
            expected_version, ..
        } = preserve_original_base_version(&first, second)
        else {
            panic!("same kind");
        };
        assert_eq!(expected_version, Some(2));
        // The version of a new item is "none", of a saved one the current.
        assert_eq!(store.uid_version("resource", &"d".repeat(32)), None);
        assert_eq!(store.uid_version("resource", &room.uid), Some(1));
        assert_eq!(store.uid_version("resource_use", &uid), Some(1));
        assert_eq!(store.uid_version("resource_use", &room.uid), None);
    }

    #[test]
    fn a_copy_written_before_resources_loads_without_them_and_a_newer_one_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("c.sqlite3")).unwrap();
        let room = resource(&mut store, "Auditório", 1);
        store
            .save_resource_use(&booking(&room, "Servidor A", "09:00", "10:00"), None)
            .unwrap();
        let snapshot = store.export_snapshot().unwrap();
        assert_eq!(snapshot.resources.resources.len(), 1);
        assert_eq!(snapshot.resources.uses.len(), 1);
        // An old copy has no `resources` key at all.
        let mut json: serde_json::Value = serde_json::to_value(&snapshot).unwrap();
        json.as_object_mut().unwrap().remove("resources");
        let old: CabinetSnapshot = serde_json::from_value(json).unwrap();
        assert!(old.resources.resources.is_empty() && old.resources.uses.is_empty());
        let mut other = Store::open(&dir.path().join("o.sqlite3")).unwrap();
        other
            .apply_snapshot(&snapshot, |_, _| unreachable!(), |_| unreachable!())
            .unwrap();
        assert_eq!(other.list_resources().unwrap().len(), 1);
        assert_eq!(other.list_resource_uses().unwrap().len(), 1);
        other
            .apply_snapshot(&old, |_, _| unreachable!(), |_| unreachable!())
            .unwrap();
        assert!(other.list_resources().unwrap().is_empty());
        assert!(other.list_resource_uses().unwrap().is_empty());
        // Schema 21 and format 8 are the ones this build writes.
        assert_eq!(crate::storage::FOLDER_CONTENT_SCHEMA, 21);
        assert_eq!(crate::sharedfolder::FORMAT, 8);
    }
    #[test]
    fn a_client_books_through_the_main_computer_which_refuses_a_clash() {
        let dir = tempfile::tempdir().unwrap();
        let host_path = dir.path().join("host.sqlite3");
        let token = generate_token();
        let mut host = Store::open(&host_path).unwrap();
        host.save_intranet_config(&IntranetConfig {
            mode: IntranetMode::Host,
            member_name: "Servidor A".into(),
            cabinet_token: token.clone(),
            ..IntranetConfig::default()
        })
        .unwrap();
        let mut server = HostServer::start(host_path, "127.0.0.1:0").unwrap();
        let mut client = Store::open(&dir.path().join("client.sqlite3")).unwrap();
        client
            .save_intranet_config(&IntranetConfig {
                mode: IntranetMode::Client,
                member_name: "Servidor B".into(),
                host_url: format!("http://{}", server.local_addr()),
                cabinet_token: token,
                ..IntranetConfig::default()
            })
            .unwrap();
        let room = resource(&mut client, "Auditório", 1);
        assert_eq!(host.list_resources().unwrap().len(), 1, "saved on the host");
        let first = client
            .save_resource_use(&booking(&room, "Servidor B", "09:00", "10:00"), None)
            .unwrap();
        // The host's own booking of the same slot is refused there...
        let error = host
            .save_resource_use(&booking(&room, "Servidor A", "09:30", "10:30"), None)
            .unwrap_err()
            .to_string();
        assert!(
            error.starts_with(crate::resources::HORARIO_OCUPADO),
            "{error}"
        );
        // ...and so is the client's, with the sentence intact.
        let error = client
            .save_resource_use(&booking(&room, "Servidor B", "09:30", "10:30"), None)
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("já está reservado por Servidor B até 05/01/2099 10:00"),
            "{error}"
        );
        assert_eq!(client.list_resource_uses().unwrap().len(), 1);
        assert_eq!(host.list_resource_uses().unwrap()[0].uid, first);
        assert_eq!(
            client.resource_use_version(&first).unwrap(),
            host.resource_use_version(&first).unwrap()
        );
        client.delete_resource_use(&first, None).unwrap();
        assert!(host.list_resource_uses().unwrap().is_empty());
        server.stop();
    }

    fn use_status(store: &Store, uid: &str) -> ResourceUse {
        uses_of(store)
            .into_iter()
            .find(|u| u.uid == uid)
            .expect("the use is there")
    }

    #[test]
    fn a_delete_made_on_an_older_copy_is_a_conflict_not_a_silent_loss() {
        let dir = tempfile::tempdir().unwrap();
        let (mut a, mut b, _) = pair(dir.path());
        let room = resource(&mut a, "Auditório", 1);
        let uid = a
            .save_resource_use(&booking(&room, "Servidor A", "09:00", "10:00"), None)
            .unwrap();
        sync(&mut a);
        sync(&mut b);
        // A hands it back; B, still on the older copy, deletes the use.
        let mut back = use_status(&a, &uid);
        back.status = UseStatus::Returned;
        back.returned_at = Some(format!("{DAY}T09:40"));
        a.save_resource_use(&back, None).unwrap();
        b.delete_resource_use(&uid, None).unwrap();
        assert!(uses_of(&b).is_empty());
        sync(&mut a);
        let report = sync(&mut b);
        assert_eq!(report.conflicts, 1, "{}", report.summary());
        // A's return survives on both, and B's delete waits for a decision.
        sync(&mut a);
        for store in [&a, &b] {
            assert_eq!(use_status(store, &uid).status, UseStatus::Returned);
        }
        let conflicts = b.list_sync_conflicts().unwrap();
        assert_eq!(conflicts.len(), 1);
        assert!(conflicts[0]
            .reason
            .contains("Conflito de edição simultânea"));
        assert_eq!(
            b.conflict_views().unwrap()[0].info.title,
            "Exclusão de um uso de recurso"
        );
        // "Usar só a minha versão" deletes anyway.
        b.resolve_sync_conflict(conflicts[0].id, ConflictResolution::KeepLocal)
            .unwrap();
        assert!(uses_of(&b).is_empty());
        sync(&mut b);
        sync(&mut a);
        assert!(uses_of(&a).is_empty());

        // The same for a resource that was changed meanwhile.
        let spare = resource(&mut a, "Projetor", 1);
        sync(&mut a);
        sync(&mut b);
        let mut renamed = a
            .list_resources()
            .unwrap()
            .into_iter()
            .find(|r| r.uid == spare.uid)
            .unwrap();
        renamed.location = "Almoxarifado".into();
        a.save_resource(&renamed, None).unwrap();
        b.delete_resource(&spare.uid, None).unwrap();
        sync(&mut a);
        assert_eq!(sync(&mut b).conflicts, 1);
        assert!(b
            .list_resources()
            .unwrap()
            .iter()
            .any(|r| r.uid == spare.uid));
    }

    #[test]
    fn deletes_keep_the_version_of_the_first_offline_edit_and_old_queues_still_load() {
        let first = IntranetMutation::SaveResourceUse {
            item: ResourceUse {
                uid: "a".repeat(32),
                ..ResourceUse::default()
            },
            expected_version: Some(4),
        };
        let delete = IntranetMutation::DeleteResourceUse {
            uid: "a".repeat(32),
            expected_version: Some(5),
        };
        assert_eq!(mutation_target_key(&first), mutation_target_key(&delete));
        let IntranetMutation::DeleteResourceUse {
            expected_version, ..
        } = preserve_original_base_version(&first, delete)
        else {
            panic!("a delete");
        };
        assert_eq!(expected_version, Some(4));
        let delete_resource = IntranetMutation::DeleteResource {
            uid: "b".repeat(32),
            expected_version: Some(9),
        };
        let save_resource = IntranetMutation::SaveResource {
            resource: Resource::default(),
            expected_version: Some(2),
        };
        let IntranetMutation::DeleteResource {
            expected_version, ..
        } = preserve_original_base_version(&save_resource, delete_resource)
        else {
            panic!("a delete");
        };
        assert_eq!(expected_version, Some(2));
        // A delete queued by 0.33.0 (no version) still reads.
        let old: IntranetMutation =
            serde_json::from_str(r#"{"DeleteResourceUse":{"uid":"abc"}}"#).unwrap();
        assert!(matches!(
            old,
            IntranetMutation::DeleteResourceUse {
                expected_version: None,
                ..
            }
        ));
    }

    #[test]
    fn merging_a_return_with_a_changed_time_never_ends_before_it_starts() {
        let dir = tempfile::tempdir().unwrap();
        let (mut a, mut b, _) = pair(dir.path());
        let room = resource(&mut a, "Auditório", 1);
        let uid = a
            .save_resource_use(&booking(&room, "Servidor A", "09:00", "10:00"), None)
            .unwrap();
        sync(&mut a);
        sync(&mut b);
        // A moves the booking to the afternoon; B gives it back at 09:30.
        let mut moved = use_status(&a, &uid);
        moved.start = format!("{DAY}T14:00");
        moved.end = format!("{DAY}T15:00");
        a.save_resource_use(&moved, None).unwrap();
        let mut back = use_status(&b, &uid);
        back.status = UseStatus::Returned;
        back.returned_at = Some(format!("{DAY}T09:30"));
        b.save_resource_use(&back, None).unwrap();
        sync(&mut a);
        assert_eq!(sync(&mut b).conflicts, 1);
        let id = b.list_sync_conflicts().unwrap()[0].id;
        b.resolve_sync_conflict(id, ConflictResolution::Merge)
            .expect("the merge is always a valid use");
        let merged = use_status(&b, &uid);
        assert_eq!(merged.status, UseStatus::Returned);
        assert_eq!(
            merged.returned_at.as_deref(),
            Some(&*format!("{DAY}T09:30"))
        );
        assert_eq!(
            merged.start,
            format!("{DAY}T09:00"),
            "the time of the side that gave it back"
        );
        assert!(
            merged.notes.contains("Horário e devolução"),
            "{}",
            merged.notes
        );
        // And the card of an error says what to do.
        let said = explain_resolve_error(
            IntranetMode::SharedFolder,
            None,
            "A devolução não pode ser antes do início.",
        );
        assert!(
            said.contains("não combinam") && said.contains("Dispensar o aviso"),
            "{said}"
        );
    }

    /// A main computer of the version before the recursos: it knows nothing
    /// of schema 15 and cannot read their changes.
    fn old_host(mut snapshot: CabinetSnapshot) -> String {
        use std::io::{Read, Write};
        // Since F2b every request goes in the protocol V2, which a Ponte
        // before it cannot read at all (see `HOST_WITHOUT_IDENTS`): this
        // stands for a main computer that speaks V2 with an older content
        // schema, so its snapshots carry an epoch (and no item, no triple).
        if snapshot.ident_epoch.is_empty() {
            snapshot.ident_epoch = "epoca-do-principal-antigo".into();
        }
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let snapshot_json =
            serde_json::to_string(&RpcResponse::Snapshot(Box::new(snapshot))).unwrap();
        let refusal = serde_json::to_string(&RpcResponse::Error {
            message: host_cannot_read(),
        })
        .unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let mut buf = Vec::new();
                let mut chunk = [0u8; 8192];
                loop {
                    let n = stream.read(&mut chunk).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    let text = String::from_utf8_lossy(&buf).to_string();
                    if let Some(head_end) = text.find("\r\n\r\n") {
                        let length = text[..head_end]
                            .lines()
                            .find_map(|l| {
                                l.to_ascii_lowercase()
                                    .strip_prefix("content-length:")
                                    .and_then(|v| v.trim().parse::<usize>().ok())
                            })
                            .unwrap_or(0);
                        if buf.len() >= head_end + 4 + length {
                            break;
                        }
                    }
                }
                let text = String::from_utf8_lossy(&buf).to_string();
                let (status, body) = if text.contains("\"Mutate\"") {
                    ("400 Bad Request", refusal.clone())
                } else if text.contains("\"Sync\"") {
                    ("200 OK", snapshot_json.clone())
                } else {
                    (
                        "200 OK",
                        r#"{"Pong":{"revision":1,"host_member":"Servidor A","documents":0,"tasks":0}}"#
                            .to_owned(),
                    )
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        url
    }

    fn client_of(dir: &std::path::Path, file: &str, url: &str) -> (Store, IntranetConfig) {
        let mut client = Store::open(&dir.join(file)).unwrap();
        let cfg = IntranetConfig {
            mode: IntranetMode::Client,
            member_name: "Servidor B".into(),
            host_url: url.into(),
            cabinet_token: generate_token(),
            ..IntranetConfig::default()
        };
        client.save_intranet_config(&cfg).unwrap();
        (client, cfg)
    }

    #[test]
    fn unreachable_host_with_task_mutation_stays_queued() {
        let dir = tempfile::tempdir().unwrap();
        let (mut client, cfg) = client_of(dir.path(), "away-task.sqlite3", "http://127.0.0.1:9");
        let mut task = Task::standalone();
        task.title = "Pendente".into();
        client.save_task(&task).unwrap();
        let before = client.list_offline_outbox().unwrap();
        assert_eq!(before.len(), 1);
        let request = RpcRequest::Mutate {
            actor: "Ana".into(),
            client_schema: crate::storage::FOLDER_CONTENT_SCHEMA,
            expected_generation: String::new(),
            mutation_uid: String::new(),
            mutation: before[0].mutation.clone(),
            idents: Vec::new(),
            refs: None,
            leaves: None,
        };
        assert!(matches!(
            send_rpc_classified(&cfg, &request),
            Err(RpcError::Unreachable(_))
        ));
        assert!(client.sync_from_host(false).is_err());
        let after = client.list_offline_outbox().unwrap();
        assert_eq!(after.len(), 1);
        assert_eq!(after[0].uid, before[0].uid);
    }

    #[test]
    fn trash_and_export_survive_unreadable_trashed_task() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("damaged.sqlite3")).unwrap();
        let mut task = Task::standalone();
        task.title = "Danificada".into();
        let broken = store.save_task(&task).unwrap();
        task = Task::standalone();
        task.title = "Outra".into();
        let other = store.save_task(&task).unwrap();
        let target = |id| crate::trash::Target {
            kind: crate::trash::Kind::Task,
            id,
        };
        store.trash_item(target(broken)).unwrap();
        store
            .conn
            .execute_batch("DROP TRIGGER ponte_item_active_tasks")
            .unwrap();
        store
            .conn
            .execute("UPDATE tasks SET payload=zeroblob(1) WHERE id=?1", [broken])
            .unwrap();
        crate::storage::restore_task_write_guards(&store.conn).unwrap();
        store.trash_item(target(other)).unwrap();
        store.restore_item(target(other)).unwrap();
        let snapshot = store.export_snapshot().unwrap();
        assert!(!snapshot.tasks.iter().any(|t| t.id == broken));
        store
            .save_intranet_config(&IntranetConfig {
                mode: IntranetMode::Client,
                host_url: "http://127.0.0.1:9".into(),
                cabinet_token: generate_token(),
                ..IntranetConfig::default()
            })
            .unwrap();
        let error = store
            .apply_snapshot(&snapshot, |_, _| unreachable!(), |_| unreachable!())
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("Não é possível")
                && error.contains("lixeira")
                && error.contains("ilegível"),
            "{error}"
        );
        let count: i64 = store
            .conn
            .query_row("SELECT count(*) FROM tasks WHERE id=?1", [broken], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(count, 1);
    }

    #[test]
    fn old_host_rejects_create_then_dependent_entries() {
        let dir = tempfile::tempdir().unwrap();
        let (mut client, mut cfg) =
            client_of(dir.path(), "dependent.sqlite3", "http://127.0.0.1:9");
        let mut task = Task::standalone();
        task.title = "Criada offline".into();
        client.save_task(&task).unwrap();
        let mut saved = client.list_tasks().unwrap().remove(0);
        saved.title = "Editada offline".into();
        client.save_task(&saved).unwrap();
        assert_eq!(client.list_offline_outbox().unwrap().len(), 2);
        let snapshot = CabinetSnapshot {
            schema_version: SCHEDULE_SCHEMA - 1,
            ..CabinetSnapshot::default()
        };
        cfg.host_url = old_host(snapshot);
        client.save_intranet_config(&cfg).unwrap();
        client.sync_from_host(false).unwrap();
        assert!(client.list_offline_outbox().unwrap().is_empty());
        assert_eq!(client.list_sync_conflicts().unwrap().len(), 2);
    }

    #[test]
    fn old_host_rejects_queued_task_instead_of_blocking_queue() {
        let dir = tempfile::tempdir().unwrap();
        let url = old_host(CabinetSnapshot::default());
        let (_, cfg) = client_of(dir.path(), "client.sqlite3", &url);
        let request = RpcRequest::Mutate {
            actor: "Ana".into(),
            client_schema: crate::storage::FOLDER_CONTENT_SCHEMA,
            expected_generation: String::new(),
            mutation_uid: String::new(),
            mutation: IntranetMutation::SaveTask {
                task: Task::standalone(),
                expected_version: None,
                no_project: false,
            },
            idents: Vec::new(),
            refs: None,
            leaves: None,
        };
        assert!(
            matches!(send_rpc_classified(&cfg, &request), Err(RpcError::Rejected(message)) if message.contains("Atualize o Ponte"))
        );
    }

    #[test]
    fn what_needs_schema_21_is_told_apart_from_what_does_not() {
        let project = crate::projects::Project::new("Mudança");
        let save = IntranetMutation::SaveProject {
            project,
            expected_version: None,
        };
        let delete = IntranetMutation::DeleteProject {
            uid: "a".repeat(32),
            expected_version: None,
        };
        assert!(is_project_mutation(&save) && is_project_mutation(&delete));
        assert!(mutation_carries_projects(&save) && mutation_carries_projects(&delete));
        let mut task = Task::standalone();
        let plain = IntranetMutation::SaveTask {
            task: task.clone(),
            expected_version: None,
            no_project: false,
        };
        assert!(!mutation_carries_projects(&plain) && !is_project_mutation(&plain));
        task.project_uid = "a".repeat(32);
        let with_project = IntranetMutation::SaveTask {
            task,
            expected_version: None,
            no_project: false,
        };
        assert!(mutation_carries_projects(&with_project) && !is_project_mutation(&with_project));
        assert_eq!(PROJECTS_SCHEMA, crate::storage::FOLDER_CONTENT_SCHEMA);
        assert!(HOST_WITHOUT_PROJECTS.contains("Atualize o Ponte no computador principal"));
        // The message of a library or a file written by a newer Ponte is the
        // existing one, and a copy from this one declares schema 21.
        let (_dir, store) = {
            let dir = tempfile::tempdir().unwrap();
            let store = Store::open(&dir.path().join("a.sqlite3")).unwrap();
            (dir, store)
        };
        assert_eq!(store.export_snapshot().unwrap().schema_version, 21);
    }

    #[test]
    fn a_main_computer_before_the_projects_is_told_plainly_and_nothing_is_queued_or_lost() {
        let dir = tempfile::tempdir().unwrap();
        let url = old_host(CabinetSnapshot::default());
        let (mut client, cfg) = client_of(dir.path(), "client.sqlite3", &url);
        // Early: the host answers and is too old, so nothing is written.
        let error = client
            .save_project(&crate::projects::Project::new("Mudança"))
            .unwrap_err()
            .to_string();
        assert_eq!(error, HOST_WITHOUT_PROJECTS);
        // A project this library does not have has nothing to delete.
        assert!(client
            .delete_project(&"a".repeat(32))
            .unwrap_err()
            .to_string()
            .contains("não encontrado"));
        let mut task = Task::standalone();
        task.title = "Em projeto".into();
        task.project_uid = "a".repeat(32);
        assert_eq!(
            client.save_task(&task).unwrap_err().to_string(),
            HOST_WITHOUT_PROJECTS
        );
        assert!(client.list_projects().unwrap().is_empty());
        assert!(client.list_tasks().unwrap().is_empty());
        assert!(client.list_offline_outbox().unwrap().is_empty());
        // The refusal of a change that was queued while the host could not be
        // reached waits in the queue: it is not a refusal of the change.
        for mutation in [
            IntranetMutation::SaveProject {
                project: crate::projects::Project {
                    uid: "a".repeat(32),
                    name: "Mudança".into(),
                    ..Default::default()
                },
                expected_version: None,
            },
            IntranetMutation::DeleteProject {
                uid: "a".repeat(32),
                expected_version: None,
            },
        ] {
            let sent = send_rpc_classified(
                &cfg,
                &RpcRequest::Mutate {
                    actor: "Servidor B".into(),
                    client_schema: crate::storage::FOLDER_CONTENT_SCHEMA,
                    expected_generation: String::new(),
                    mutation_uid: String::new(),
                    mutation,
                    idents: Vec::new(),
                    refs: None,
                    leaves: None,
                },
            );
            assert!(
                matches!(&sent, Err(RpcError::Unreachable(m)) if m == HOST_WITHOUT_PROJECTS),
                "queued, with the plain sentence"
            );
        }
        // A task, with a project or not, is refused by a host this old like
        // any other task (it is told in the early check above).
        let in_project = send_rpc_classified(
            &cfg,
            &RpcRequest::Mutate {
                actor: "Servidor B".into(),
                client_schema: crate::storage::FOLDER_CONTENT_SCHEMA,
                expected_generation: String::new(),
                mutation_uid: String::new(),
                mutation: IntranetMutation::SaveTask {
                    task: task.clone(),
                    expected_version: None,
                    no_project: false,
                },
                idents: Vec::new(),
                refs: None,
                leaves: None,
            },
        );
        assert!(matches!(in_project, Err(RpcError::Rejected(_))));
        let ordinary = send_rpc_classified(
            &cfg,
            &RpcRequest::Mutate {
                actor: "Servidor B".into(),
                client_schema: crate::storage::FOLDER_CONTENT_SCHEMA,
                expected_generation: String::new(),
                mutation_uid: String::new(),
                mutation: IntranetMutation::SaveTask {
                    task: Task::standalone(),
                    expected_version: None,
                    no_project: false,
                },
                idents: Vec::new(),
                refs: None,
                leaves: None,
            },
        );
        assert!(matches!(ordinary, Err(RpcError::Rejected(_))));
        // End to end: queued while the host was away, then the host answers
        // with that refusal: the change stays queued, no conflict, nothing
        // lost here.
        let (mut away, mut away_cfg) = client_of(dir.path(), "away.sqlite3", "http://127.0.0.1:9");
        let made = away
            .save_project(&crate::projects::Project::new("Mudança"))
            .unwrap();
        assert_eq!(away.list_offline_outbox().unwrap().len(), 1);
        away_cfg.host_url = url.clone();
        away.save_intranet_config(&away_cfg).unwrap();
        let error = away.sync_from_host(false).unwrap_err().to_string();
        assert_eq!(error, HOST_WITHOUT_PROJECTS);
        assert_eq!(away.list_offline_outbox().unwrap().len(), 1, "still queued");
        assert!(away.list_sync_conflicts().unwrap().is_empty());
        assert_eq!(away.list_projects().unwrap()[0].uid, made.uid, "kept here");
    }

    #[test]
    fn applying_a_copy_of_an_older_main_computer_keeps_the_projects_here() {
        let dir = tempfile::tempdir().unwrap();
        let mut here = Store::open(&dir.path().join("here.sqlite3")).unwrap();
        let project = here
            .save_project(&crate::projects::Project::new("Mudança"))
            .unwrap();
        let mut task = Task::standalone();
        task.title = "Caixas".into();
        task.project_uid = project.uid.clone();
        let id = here.save_task(&task).unwrap();
        // What an older main computer sends (schema 20): the same tasks, no
        // projects, no field on the tasks.
        let mut copy = here.export_snapshot().unwrap();
        copy.projects.clear();
        for task in &mut copy.tasks {
            task.project_uid.clear();
        }
        copy.schema_version = SETTINGS_SCHEMA;
        here.apply_snapshot(&copy, |_, _| unreachable!(), |_| unreachable!())
            .unwrap();
        assert_eq!(here.list_projects().unwrap().len(), 1);
        let kept = here
            .list_tasks()
            .unwrap()
            .into_iter()
            .find(|t| t.id == id)
            .unwrap();
        assert_eq!(kept.project_uid, project.uid);
        // A copy from a current computer is the truth, empty or not.
        copy.schema_version = PROJECTS_SCHEMA;
        here.apply_snapshot(&copy, |_, _| unreachable!(), |_| unreachable!())
            .unwrap();
        assert!(here.list_projects().unwrap().is_empty());
        assert!(here.list_tasks().unwrap()[0].project_uid.is_empty());
    }

    #[test]
    fn a_main_computer_without_recursos_is_told_plainly_and_nothing_is_queued_or_lost() {
        let dir = tempfile::tempdir().unwrap();
        let url = old_host(CabinetSnapshot::default());
        let (mut client, cfg) = client_of(dir.path(), "client.sqlite3", &url);
        // Early: the host answers and is too old, so nothing is written.
        let error = client
            .save_resource(
                &Resource {
                    name: "Auditório".into(),
                    ..Resource::default()
                },
                None,
            )
            .unwrap_err()
            .to_string();
        assert_eq!(error, HOST_WITHOUT_RESOURCES);
        assert!(client.list_resources().unwrap().is_empty());
        assert!(client.list_offline_outbox().unwrap().is_empty());
        assert_eq!(
            client
                .delete_resource_use(&"a".repeat(32), None)
                .unwrap_err()
                .to_string(),
            HOST_WITHOUT_RESOURCES
        );
        // The refusal of a change that was queued while the host could not
        // be reached waits in the queue: it is not a refusal of the change.
        let mutation = IntranetMutation::SaveResource {
            resource: Resource {
                uid: "a".repeat(32),
                name: "Auditório".into(),
                ..Resource::default()
            },
            expected_version: None,
        };
        let sent = send_rpc_classified(
            &cfg,
            &RpcRequest::Mutate {
                actor: "Servidor B".into(),
                client_schema: crate::storage::FOLDER_CONTENT_SCHEMA,
                expected_generation: String::new(),
                mutation_uid: String::new(),
                mutation,
                idents: Vec::new(),
                refs: None,
                leaves: None,
            },
        );
        assert!(
            matches!(&sent, Err(RpcError::Unreachable(m)) if m == HOST_WITHOUT_RESOURCES),
            "queued, with the plain sentence"
        );
        // Any other change keeps being a plain refusal.
        let other = send_rpc_classified(
            &cfg,
            &RpcRequest::Mutate {
                actor: "Servidor B".into(),
                client_schema: crate::storage::FOLDER_CONTENT_SCHEMA,
                expected_generation: String::new(),
                mutation_uid: String::new(),
                mutation: IntranetMutation::SaveNote {
                    document_id: 1,
                    note: "x".into(),
                    expected_version: None,
                },
                idents: Vec::new(),
                refs: None,
                leaves: None,
            },
        );
        // Since F2b, what an older main computer cannot read waits too
        // (it cannot read the protocol V2 at all): out of reach, never a
        // refusal of the change.
        assert!(
            matches!(&other, Err(RpcError::Unreachable(m)) if m == HOST_WITHOUT_IDENTS),
            "queued too"
        );
        // End to end: queued while the host was away, then the host answers
        // with that refusal: the change stays queued, no conflict.
        let (mut away, mut away_cfg) = client_of(dir.path(), "away.sqlite3", "http://127.0.0.1:9");
        away.save_resource(
            &Resource {
                name: "Auditório".into(),
                ..Resource::default()
            },
            None,
        )
        .unwrap();
        assert_eq!(away.list_offline_outbox().unwrap().len(), 1);
        away_cfg.host_url = url.clone();
        away.save_intranet_config(&away_cfg).unwrap();
        let error = away.sync_from_host(false).unwrap_err().to_string();
        assert_eq!(error, HOST_WITHOUT_RESOURCES);
        assert_eq!(away.list_offline_outbox().unwrap().len(), 1, "still queued");
        assert!(away.list_sync_conflicts().unwrap().is_empty());
        assert_eq!(away.list_resources().unwrap().len(), 1, "and kept here");
    }

    #[test]
    fn applying_a_copy_from_a_ponte_before_the_recursos_keeps_the_ones_here() {
        let dir = tempfile::tempdir().unwrap();
        let mut here = Store::open(&dir.path().join("here.sqlite3")).unwrap();
        let receipt = here
            .import_capture(&crate::model::sample_capture())
            .unwrap();
        let room = resource(&mut here, "Auditório", 1);
        let mut item = booking(&room, "Servidor A", "09:00", "10:00");
        item.document_id = Some(receipt.document_id);
        let uid = here.save_resource_use(&item, None).unwrap();
        // What an older main computer sends: the same library, no recursos,
        // no schema.
        let mut copy = here.export_snapshot().unwrap();
        copy.resources = Default::default();
        copy.schema_version = 0;
        here.apply_snapshot(&copy, |_, _| unreachable!(), |_| unreachable!())
            .unwrap();
        assert_eq!(here.list_resources().unwrap().len(), 1);
        let kept = use_status(&here, &uid);
        assert_eq!(kept.document_id, Some(receipt.document_id), "link survives");
        // A copy from a current computer is the truth, empty or not.
        copy.schema_version = RESOURCES_SCHEMA;
        here.apply_snapshot(&copy, |_, _| unreachable!(), |_| unreachable!())
            .unwrap();
        assert!(here.list_resources().unwrap().is_empty());
        assert!(here.list_resource_uses().unwrap().is_empty());
    }

    fn proposal_task(title: &str) -> Task {
        let mut task = Task::standalone();
        task.title = title.into();
        task.action = "responder".into();
        task.proposal_id = "a1b2c3d4e5f60718293a4b5c6d7e8f90".into();
        task
    }

    #[test]
    fn a_main_computer_before_the_proposals_is_told_plainly_and_nothing_is_queued_or_lost() {
        let dir = tempfile::tempdir().unwrap();
        let url = old_host(CabinetSnapshot::default());
        let (mut client, cfg) = client_of(dir.path(), "client.sqlite3", &url);
        // Early: the host answers and is too old, so nothing is written.
        let error = client
            .save_task(&proposal_task("Responder o ofício"))
            .unwrap_err()
            .to_string();
        assert_eq!(error, HOST_WITHOUT_PROPOSALS);
        let mut attendance = crate::saiop::SaiopAttendance::new_manual();
        attendance.subject = "Pedido de cadeiras".into();
        attendance.proposal_ids = vec!["b1b2c3d4e5f60718293a4b5c6d7e8f91".into()];
        assert_eq!(
            client
                .save_saiop_attendance(&attendance, None)
                .unwrap_err()
                .to_string(),
            HOST_WITHOUT_PROPOSALS
        );
        let analysis = crate::model::sample_proposed_analysis(1);
        assert_eq!(
            client.save_analysis(1, &analysis).unwrap_err().to_string(),
            HOST_WITHOUT_PROPOSALS
        );
        assert!(client.list_offline_outbox().unwrap().is_empty());
        assert!(client.list_tasks().unwrap().is_empty());
        // What carries no proposal is not stopped by this gate.
        let mut plain = analysis.clone();
        plain.facts.clear();
        plain.proposals = None;
        plain.run = None;
        let other = client.save_analysis(1, &plain).unwrap_err().to_string();
        assert_ne!(other, HOST_WITHOUT_PROPOSALS, "{other}");
        // A queued change is not sent to such a computer: it waits, with the
        // plain sentence, as for a main computer before the recursos.
        let sent = |mutation| {
            send_rpc_classified(
                &cfg,
                &RpcRequest::Mutate {
                    actor: "Servidor B".into(),
                    client_schema: crate::storage::FOLDER_CONTENT_SCHEMA,
                    expected_generation: String::new(),
                    mutation_uid: String::new(),
                    mutation,
                    idents: Vec::new(),
                    refs: None,
                    leaves: None,
                },
            )
        };
        let waiting = sent(IntranetMutation::SaveTask {
            task: proposal_task("Responder o ofício"),
            expected_version: None,
            no_project: false,
        });
        assert!(
            matches!(&waiting, Err(RpcError::Rejected(_))),
            "an old host rejects task mutations"
        );
        let waiting = sent(IntranetMutation::SaveAnalysis {
            document_id: 1,
            analysis: analysis.clone(),
        });
        assert!(matches!(&waiting, Err(RpcError::Unreachable(m)) if m == HOST_WITHOUT_PROPOSALS));
        let ordinary = sent(IntranetMutation::SaveTask {
            task: Task::standalone(),
            expected_version: None,
            no_project: false,
        });
        assert!(matches!(ordinary, Err(RpcError::Rejected(_))));
        // End to end: queued while the host was away, then the host answers.
        let (mut away, mut away_cfg) = client_of(dir.path(), "away.sqlite3", "http://127.0.0.1:9");
        away.save_task(&proposal_task("Responder o ofício"))
            .unwrap();
        assert_eq!(away.list_offline_outbox().unwrap().len(), 1);
        away_cfg.host_url = url.clone();
        away.save_intranet_config(&away_cfg).unwrap();
        let _ = away.sync_from_host(false);
        assert!(away.list_offline_outbox().unwrap().is_empty());
        assert_eq!(away.list_sync_conflicts().unwrap().len(), 1);
    }

    #[test]
    fn a_copy_from_a_ponte_before_the_proposals_keeps_the_facts_and_proposal_ids_here() {
        let dir = tempfile::tempdir().unwrap();
        let mut here = Store::open(&dir.path().join("here.sqlite3")).unwrap();
        let receipt = here
            .import_capture(&crate::model::sample_proposed_capture())
            .unwrap();
        let analysis = crate::model::sample_proposed_analysis(receipt.capture_id);
        here.save_analysis(receipt.document_id, &analysis).unwrap();
        let mut task = proposal_task("Responder o ofício");
        task.document_id = Some(receipt.document_id);
        let task_id = here.save_task(&task).unwrap();
        let mut attendance = crate::saiop::SaiopAttendance::new_manual();
        attendance.subject = "Pedido de cadeiras".into();
        attendance.proposal_ids = vec!["b1b2c3d4e5f60718293a4b5c6d7e8f91".into()];
        let attendance_id = here.save_saiop_attendance(&attendance, None).unwrap();
        let room = resource(&mut here, "Auditório", 1);
        let mut item = booking(&room, "Servidor A", "09:00", "10:00");
        item.proposal_id = "c1b2c3d4e5f60718293a4b5c6d7e8f92".into();
        let uid = here.save_resource_use(&item, None).unwrap();

        // What an older main computer sends: the same library, written by a
        // Ponte that does not know any of it (and says its schema).
        let mut copy = here.export_snapshot().unwrap();
        assert!(copy.analyses.iter().all(|a| !a.analysis.facts.is_empty()));
        for row in &mut copy.analyses {
            row.analysis.facts.clear();
            row.analysis.proposals = None;
            row.analysis.run = None;
        }
        for task in &mut copy.tasks {
            task.proposal_id.clear();
        }
        for row in &mut copy.saiop_attendances {
            row.attendance.proposal_ids.clear();
        }
        for row in &mut copy.resources.uses {
            row.value.proposal_id.clear();
        }
        copy.schema_version = RESOURCES_SCHEMA;
        here.apply_snapshot(&copy, |_, _| unreachable!(), |_| unreachable!())
            .unwrap();
        let kept = here
            .load_document(receipt.document_id)
            .unwrap()
            .analysis
            .unwrap();
        assert_eq!(kept.facts, analysis.facts);
        assert_eq!(kept.proposals, analysis.proposals);
        assert_eq!(kept.run, analysis.run);
        let task = here
            .list_tasks()
            .unwrap()
            .into_iter()
            .find(|t| t.id == task_id)
            .unwrap();
        assert_eq!(task.proposal_id, "a1b2c3d4e5f60718293a4b5c6d7e8f90");
        let attendances = here.list_saiop_attendances().unwrap();
        let attendance = attendances.iter().find(|a| a.id == attendance_id).unwrap();
        assert_eq!(
            attendance.proposal_ids,
            ["b1b2c3d4e5f60718293a4b5c6d7e8f91"]
        );
        assert_eq!(
            use_status(&here, &uid).proposal_id,
            "c1b2c3d4e5f60718293a4b5c6d7e8f92"
        );
        // A different analysis on the same row (another content) is not
        // given the facts of this one.
        let mut other = copy.clone();
        other.analyses[0].analysis.created_at = "2020-01-01T00:00:00.000Z".into();
        here.apply_snapshot(&other, |_, _| unreachable!(), |_| unreachable!())
            .unwrap();
        let loaded = here
            .load_document(receipt.document_id)
            .unwrap()
            .analysis
            .unwrap();
        assert!(loaded.facts.is_empty() && loaded.proposals.is_none());
        // A copy from a current computer is the truth, with or without them.
        copy.schema_version = PROPOSALS_SCHEMA;
        here.apply_snapshot(&copy, |_, _| unreachable!(), |_| unreachable!())
            .unwrap();
        let loaded = here
            .load_document(receipt.document_id)
            .unwrap()
            .analysis
            .unwrap();
        assert!(loaded.facts.is_empty() && loaded.proposals.is_none());
        assert!(here
            .list_tasks()
            .unwrap()
            .iter()
            .all(|t| t.proposal_id.is_empty()));
    }

    #[test]
    fn a_snapshot_carries_the_facts_and_proposal_ids_between_current_computers() {
        let dir = tempfile::tempdir().unwrap();
        let mut host = Store::open(&dir.path().join("host.sqlite3")).unwrap();
        let receipt = host
            .import_capture(&crate::model::sample_proposed_capture())
            .unwrap();
        let analysis = crate::model::sample_proposed_analysis(receipt.capture_id);
        host.save_analysis(receipt.document_id, &analysis).unwrap();
        let mut task = proposal_task("Responder o ofício");
        task.document_id = Some(receipt.document_id);
        host.save_task(&task).unwrap();
        let copy = host.export_snapshot().unwrap();
        assert_eq!(copy.schema_version, crate::storage::FOLDER_CONTENT_SCHEMA);
        // The consent never travels: not a field of the snapshot.
        host.record_ai_consent(receipt.document_id, "https://api.openai.com")
            .unwrap();
        let json = serde_json::to_string(&host.export_snapshot().unwrap()).unwrap();
        assert!(!json.contains("ai_consent") && !json.contains("api.openai.com"));
        let mut other = Store::open(&dir.path().join("other.sqlite3")).unwrap();
        other
            .apply_snapshot(&copy, |_, _| unreachable!(), |_| unreachable!())
            .unwrap();
        let loaded = other
            .load_document(receipt.document_id)
            .unwrap()
            .analysis
            .unwrap();
        assert_eq!(loaded.facts, analysis.facts);
        assert_eq!(loaded.proposals, analysis.proposals);
        assert!(other
            .list_tasks()
            .unwrap()
            .iter()
            .any(|t| t.proposal_id == "a1b2c3d4e5f60718293a4b5c6d7e8f90"));
        assert!(!other.ai_consent_given(receipt.document_id, "https://api.openai.com"));
        // A conflict compares everything the change carries, the proposal id too.
        let mut changed = proposal_task("Responder o ofício");
        changed.proposal_id.clear();
        assert_ne!(changed, proposal_task("Responder o ofício"));
    }

    #[test]
    fn a_difference_only_in_the_hidden_kind_is_no_conflict_and_a_0_33_0_change_is_accepted() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("k.sqlite3")).unwrap();
        let mut room = resource(&mut store, "Auditório", 1);
        room.kind = "sala".into();
        store.save_resource(&room, None).unwrap();
        let held = store.list_resources().unwrap().remove(0);
        assert_eq!(held.kind, "sala");
        let conflict = |resource: &Resource| SyncConflict {
            id: 0,
            created_at: now_iso(),
            actor: "Servidor A".into(),
            item_label: "x".into(),
            local_summary: String::new(),
            host_summary: String::new(),
            reason: String::new(),
            mutation: IntranetMutation::SaveResource {
                resource: resource.clone(),
                expected_version: None,
            },
            base: None,
            unresolved: false,
            identity: Vec::new(),
            mutation_uid: String::new(),
            resolved_at: String::new(),
            refs: None,
        };
        // Same thing but for the kind: equal, with nothing to compare.
        let mut other_kind = held.clone();
        other_kind.kind = "livro".into();
        assert!(store.conflict_info(&conflict(&other_kind)).equal);
        assert!(store
            .conflict_differences(&conflict(&other_kind))
            .is_empty());
        // A real difference does not show the kind either.
        other_kind.location = "Térreo".into();
        let labels: Vec<String> = store
            .conflict_differences(&conflict(&other_kind))
            .into_iter()
            .map(|d| d.label)
            .collect();
        assert_eq!(labels, ["Onde fica"]);
        assert!(!store.conflict_info(&conflict(&other_kind)).equal);
        // What a 0.33.0 computer sends (a kind of the old list, or any
        // other) is accepted and kept as sent.
        for kind in ["sala", "equipamento", "livro", "outro", "veículo"] {
            let sent = Resource {
                uid: "c".repeat(32),
                name: format!("Recurso {kind}"),
                kind: kind.into(),
                ..Resource::default()
            };
            store
                .execute_mutation(
                    "Servidor B",
                    IntranetMutation::SaveResource {
                        resource: sent.clone(),
                        expected_version: store.uid_version("resource", &sent.uid),
                    },
                )
                .unwrap();
            let kept = store
                .list_resources()
                .unwrap()
                .into_iter()
                .find(|r| r.uid == sent.uid)
                .unwrap();
            assert_eq!(kept.kind, kind);
        }
    }
}

#[cfg(test)]
mod host_history_tests {
    use super::lost_reply_tests::LossyLine;
    use super::*;
    use crate::model::sample_capture;
    use crate::tasks::Task;

    /// A main computer with a client that already exchanged with it, and a
    /// backup of the main computer taken at that moment.
    struct Rig {
        _dir: tempfile::TempDir,
        host_path: PathBuf,
        backup: PathBuf,
        server: HostServer,
        client: Store,
        document: i64,
        /// The revision the client has when the backup is already old.
        synced_after_backup: i64,
    }

    /// The copies made before a replacement.
    fn backup_files(dir: &std::path::Path) -> Vec<std::fs::DirEntry> {
        std::fs::read_dir(dir.join("copias-antes-da-substituicao"))
            .map(|entries| entries.filter_map(|e| e.ok()).collect())
            .unwrap_or_default()
    }

    fn task_of(store: &Store, title: &str) -> Task {
        store
            .list_tasks()
            .unwrap()
            .into_iter()
            .find(|t| t.title == title)
            .unwrap_or_else(|| panic!("task {title:?} missing"))
    }

    fn titles(store: &Store) -> Vec<String> {
        let mut all: Vec<String> = store
            .list_tasks()
            .unwrap()
            .into_iter()
            .map(|t| t.title)
            .filter(|title| title != "Triar documento")
            .collect();
        all.sort();
        all
    }

    fn rig() -> Rig {
        let dir = tempfile::tempdir().unwrap();
        let host_path = dir.path().join("host.sqlite3");
        let token = generate_token();
        let mut host = Store::open(&host_path).unwrap();
        host.save_intranet_config(&IntranetConfig {
            mode: IntranetMode::Host,
            member_name: "ANFITRIAO".into(),
            bind_addr: "127.0.0.1:0".into(),
            cabinet_token: token.clone(),
            ..IntranetConfig::default()
        })
        .unwrap();
        let document = host.import_capture(&sample_capture()).unwrap().document_id;
        let server = HostServer::start(host_path.clone(), "127.0.0.1:0").unwrap();
        let mut client = Store::open(&dir.path().join("client.sqlite3")).unwrap();
        client
            .save_intranet_config(&IntranetConfig {
                mode: IntranetMode::Client,
                member_name: "CLIENTE".into(),
                host_url: format!("http://{}", server.local_addr()),
                cabinet_token: token,
                ..IntranetConfig::default()
            })
            .unwrap();
        client.sync_from_host(false).unwrap();
        // The backup: the library as the client already knows it.
        let backup = dir.path().join("backup.sqlite3");
        host.backup(&backup).unwrap();
        // Then the history moves on: the task, and the client takes it.
        let mut original = Task::new(document);
        original.title = "Original".into();
        host.save_task(&original).unwrap();
        let mut extra = Task::new(document);
        extra.title = "Extra".into();
        host.save_task(&extra).unwrap();
        client.sync_from_host(false).unwrap();
        let synced_after_backup = client.load_intranet_config().unwrap().synced_revision;
        assert!(synced_after_backup > host_revision_of(&backup));
        drop(host);
        Rig {
            _dir: dir,
            host_path,
            backup,
            server,
            client,
            document,
            synced_after_backup,
        }
    }

    fn host_revision_of(backup: &std::path::Path) -> i64 {
        Store::open(backup).unwrap().cabinet_revision().unwrap()
    }

    impl Rig {
        /// The person puts the backup in place of the main computer's file
        /// and opens the main computer again.
        fn restore_backup(&mut self) -> Store {
            for suffix in ["-wal", "-shm"] {
                let _ = std::fs::remove_file(format!("{}{suffix}", self.host_path.display()));
            }
            std::fs::copy(&self.backup, &self.host_path).unwrap();
            Store::open(&self.host_path).unwrap()
        }

        fn host(&self) -> Store {
            Store::open(&self.host_path).unwrap()
        }

        /// Like [`Rig::reconnect`], through a line that can refuse the
        /// transfer of attachments.
        fn reconnect_through_line(&mut self) -> LossyLine {
            self.server.stop();
            self.server = HostServer::start(self.host_path.clone(), "127.0.0.1:0").unwrap();
            let line = LossyLine::to(self.server.local_addr());
            let mut cfg = self.client.load_intranet_config().unwrap();
            cfg.host_url = format!("http://{}", line.addr);
            self.client.save_intranet_config(&cfg).unwrap();
            line
        }

        /// The client reaches the main computer again, now at a new address.
        fn reconnect(&mut self) {
            self.server.stop();
            self.server = HostServer::start(self.host_path.clone(), "127.0.0.1:0").unwrap();
            let mut cfg = self.client.load_intranet_config().unwrap();
            cfg.host_url = format!("http://{}", self.server.local_addr());
            self.client.save_intranet_config(&cfg).unwrap();
        }
    }

    #[test]
    fn a_main_computer_restored_from_an_older_backup_gets_no_queue_and_replaces_nothing_unconfirmed(
    ) {
        let mut rig = rig();
        // Offline, the client edits the task it knows.
        rig.server.stop();
        let mut edited = task_of(&rig.client, "Original");
        edited.notes = "Edição offline".into();
        rig.client.save_task(&edited).unwrap();
        assert_eq!(rig.client.list_offline_outbox().unwrap().len(), 1);
        // The main computer goes back to the backup and gives the same task
        // number (and so the same item version) to a different task.
        let mut host = rig.restore_backup();
        let mut replacement = Task::new(rig.document);
        replacement.title = "Substituta".into();
        let reused = host.save_task(&replacement).unwrap();
        assert_eq!(reused, edited.id, "the scenario reuses the number");
        let host_revision = host.cabinet_revision().unwrap();
        assert!(host_revision < rig.synced_after_backup);
        drop(host);
        rig.reconnect();
        let before = rig.client.load_intranet_config().unwrap();

        // Without the person's word: nothing is sent, nothing is replaced.
        let error = rig.client.sync_from_host(false).unwrap_err().to_string();
        assert!(error.starts_with("[confirmar-substituicao]"), "{error}");
        assert!(
            error.contains("mais antiga") && error.contains("Nada foi enviado"),
            "{error}"
        );
        assert_eq!(
            rig.client.list_offline_outbox().unwrap().len(),
            1,
            "the queue is kept"
        );
        assert_eq!(task_of(&rig.client, "Original").notes, "Edição offline");
        assert_eq!(rig.client.load_intranet_config().unwrap(), before);
        assert!(rig.client.list_sync_conflicts().unwrap().is_empty());
        let host = rig.host();
        assert_eq!(titles(&host), ["Substituta"]);
        assert!(
            task_of(&host, "Substituta").notes.is_empty(),
            "the replacement is untouched"
        );
        assert_eq!(host.cabinet_revision().unwrap(), host_revision);

        // Confirmed: the copy becomes the main computer's, and what waited
        // for sending is kept as a conflict to redo, never applied.
        assert!(rig.client.sync_from_host_confirmed(false, true).unwrap());
        assert_eq!(titles(&rig.client), ["Substituta"]);
        assert!(rig.client.list_offline_outbox().unwrap().is_empty());
        let conflicts = rig.client.list_sync_conflicts().unwrap();
        assert_eq!(conflicts.len(), 1);
        assert!(conflicts[0].unresolved);
        assert!(
            conflicts[0].local_summary.contains("Edição offline"),
            "{:?}",
            conflicts[0]
        );
        assert!(task_of(&host, "Substituta").notes.is_empty());
        assert_eq!(host.cabinet_revision().unwrap(), host_revision);
        let after = rig.client.load_intranet_config().unwrap();
        assert_eq!(after.synced_revision, host_revision);
        // And the exchange is normal again.
        assert!(!rig.client.sync_from_host(false).unwrap());
    }

    #[test]
    fn confirming_a_replacement_keeps_the_queue_until_the_replacement_is_applied_and_keeps_a_backup(
    ) {
        let mut rig = rig();
        rig.server.stop();
        let mut edited = task_of(&rig.client, "Original");
        edited.notes = "Edição offline".into();
        rig.client.save_task(&edited).unwrap();
        let mut host = rig.restore_backup();
        let mut replacement = Task::new(rig.document);
        replacement.title = "Substituta".into();
        let reused = host.save_task(&replacement).unwrap();
        // The replacement carries an attachment the client must fetch.
        host.add_attachment(
            crate::attachments::Owner::Task(reused),
            "nota.txt",
            "",
            b"anexo",
        )
        .unwrap();
        drop(host);
        let line = rig.reconnect_through_line();
        // The notice says where the copy of this library will be kept.
        let notice = rig.client.sync_from_host(false).unwrap_err().to_string();
        assert!(notice.contains("copias-antes-da-substituicao"), "{notice}");

        // The attachment does not come: nothing changed, the queue is whole.
        line.refuse_attachment_fetches(true);
        assert!(rig.client.sync_from_host_confirmed(false, true).is_err());
        assert_eq!(
            rig.client.list_offline_outbox().unwrap().len(),
            1,
            "the queue is kept"
        );
        assert!(rig.client.list_sync_conflicts().unwrap().is_empty());
        assert_eq!(task_of(&rig.client, "Original").notes, "Edição offline");

        // It comes: the replacement, the conflict and the backup together.
        line.refuse_attachment_fetches(false);
        assert!(rig.client.sync_from_host_confirmed(false, true).unwrap());
        assert!(rig.client.list_offline_outbox().unwrap().is_empty());
        let conflicts = rig.client.list_sync_conflicts().unwrap();
        assert_eq!(conflicts.len(), 1);
        assert!(
            conflicts[0].reason.contains("copias-antes-da-substituicao"),
            "{}",
            conflicts[0].reason
        );
        let backups = backup_files(rig._dir.path());
        assert!(
            !backups.is_empty(),
            "a copy of the library before the replacement"
        );
        // That copy still has the work the replacement dropped.
        let kept = Store::open(&backups[0].path()).unwrap();
        assert_eq!(task_of(&kept, "Original").title, "Original");
        assert_eq!(titles(&rig.client), ["Substituta"]);
    }

    #[test]
    fn failed_confirmations_leave_no_copy_and_retries_share_one_verified_copy() {
        let mut rig = rig();
        rig.server.stop();
        let mut edited = task_of(&rig.client, "Original");
        edited.notes = "Edição offline".into();
        rig.client.save_task(&edited).unwrap();
        let mut host = rig.restore_backup();
        let mut replacement = Task::new(rig.document);
        replacement.title = "Substituta".into();
        let reused = host.save_task(&replacement).unwrap();
        host.add_attachment(
            crate::attachments::Owner::Task(reused),
            "nota.txt",
            "",
            b"anexo",
        )
        .unwrap();
        drop(host);
        let line = rig.reconnect_through_line();
        line.refuse_attachment_fetches(true);
        // The files do not come, again and again: the library is never
        // copied for nothing.
        for _ in 0..3 {
            assert!(rig.client.sync_from_host_confirmed(false, true).is_err());
        }
        assert!(
            backup_files(rig._dir.path()).is_empty(),
            "nothing copied before the files arrived"
        );
        // One attempt gets as far as the copy and fails after it (the check of
        // the queue in the commit): simulate with a second client change that
        // grows the queue meanwhile, then retry with the library as it was.
        line.refuse_attachment_fetches(false);
        let first = rig.client.backup_before_replacement().unwrap().unwrap();
        let again = rig.client.backup_before_replacement().unwrap().unwrap();
        assert_eq!(first, again, "the same library state, the same copy");
        assert_eq!(backup_files(rig._dir.path()).len(), 1);
        assert!(super::backup_checks_out(&first));
        // And the replacement itself reuses it.
        assert!(rig.client.sync_from_host_confirmed(false, true).unwrap());
        assert_eq!(
            backup_files(rig._dir.path()).len(),
            1,
            "no second full copy"
        );
        // A changed library is another state: another copy.
        let mut more = task_of(&rig.client, "Substituta");
        more.notes = "Depois".into();
        rig.client.save_task(&more).unwrap();
        let third = rig.client.backup_before_replacement().unwrap().unwrap();
        assert_ne!(third, first);
        assert!(!backup_files(rig._dir.path())
            .iter()
            .any(|e| e.file_name().to_string_lossy().contains(".parte")));
    }

    #[test]
    fn a_main_computer_restored_from_an_older_backup_does_not_replace_a_newer_client_copy_unconfirmed(
    ) {
        let mut rig = rig();
        let mut host = rig.restore_backup();
        let mut replacement = Task::new(rig.document);
        replacement.title = "Substituta".into();
        host.save_task(&replacement).unwrap();
        drop(host);
        rig.reconnect();
        assert!(rig.client.list_offline_outbox().unwrap().is_empty());

        let error = rig.client.sync_from_host(false).unwrap_err().to_string();
        assert!(error.starts_with("[confirmar-substituicao]"), "{error}");
        assert_eq!(
            titles(&rig.client),
            ["Extra", "Original"],
            "the newer copy stays"
        );
        assert_eq!(
            rig.client.load_intranet_config().unwrap().synced_revision,
            rig.synced_after_backup
        );
        // A forced full copy does not count as the person's word either.
        let error = rig.client.sync_from_host(true).unwrap_err().to_string();
        assert!(error.starts_with("[confirmar-substituicao]"), "{error}");
        assert_eq!(titles(&rig.client), ["Extra", "Original"]);

        assert!(rig.client.sync_from_host_confirmed(false, true).unwrap());
        assert_eq!(titles(&rig.client), ["Substituta"]);
        assert!(rig.client.list_sync_conflicts().unwrap().is_empty());
    }

    #[test]
    fn a_restored_main_computer_that_reaches_the_old_revision_again_is_told_by_its_generation() {
        let mut rig = rig();
        let mut host = rig.restore_backup();
        // The same task number and item version, and the history grows until
        // the revision is the one the client already holds: only the
        // generation tells the two histories apart.
        let mut replacement = Task::new(rig.document);
        replacement.title = "Substituta".into();
        host.save_task(&replacement).unwrap();
        let mut notes = 0;
        while host.cabinet_revision().unwrap() < rig.synced_after_backup {
            notes += 1;
            let mut again = task_of(&host, "Substituta");
            again.notes = format!("rodada {notes}");
            host.save_task(&again).unwrap();
        }
        assert_eq!(host.cabinet_revision().unwrap(), rig.synced_after_backup);
        drop(host);
        rig.reconnect();
        let known = rig.client.load_intranet_config().unwrap();
        assert!(
            !known.host_generation.is_empty(),
            "the client recorded the history"
        );

        // Same revision: the old answer would have been "up to date".
        let error = rig.client.sync_from_host(false).unwrap_err().to_string();
        assert!(error.starts_with("[confirmar-substituicao]"), "{error}");
        assert!(error.contains("trocado por outro"), "{error}");
        assert_eq!(titles(&rig.client), ["Extra", "Original"]);

        // The same with a queue: nothing is sent to the other history.
        let mut edited = task_of(&rig.client, "Original");
        edited.notes = "Edição offline".into();
        rig.client.save_task(&edited).unwrap();
        let queued = rig.client.list_offline_outbox().unwrap().len();
        assert!(queued >= 1);
        let error = rig.client.sync_from_host(false).unwrap_err().to_string();
        assert!(error.starts_with("[confirmar-substituicao]"), "{error}");
        assert_eq!(rig.client.list_offline_outbox().unwrap().len(), queued);
        let host = rig.host();
        assert!(!task_of(&host, "Substituta")
            .notes
            .contains("Edição offline"));

        assert!(rig.client.sync_from_host_confirmed(false, true).unwrap());
        assert_eq!(titles(&rig.client), ["Substituta"]);
        assert_eq!(rig.client.list_sync_conflicts().unwrap().len(), queued);
        assert!(!task_of(&host, "Substituta")
            .notes
            .contains("Edição offline"));
        assert!(
            !rig.client.sync_from_host(false).unwrap(),
            "up to date again"
        );
    }

    #[test]
    fn the_note_follows_the_revision_a_change_was_answered_with() {
        let mut rig = rig();
        let cfg = rig.host().load_intranet_config().unwrap();
        let mut host = rig.host();
        let mut task = Task::new(rig.document);
        task.title = "Nova".into();
        let response = process_rpc(
            &mut host,
            &cfg,
            RpcRequest::Mutate {
                actor: "Ana".into(),
                mutation: IntranetMutation::SaveTask {
                    task,
                    expected_version: None,
                    no_project: false,
                },
                client_schema: crate::storage::FOLDER_CONTENT_SCHEMA,
                expected_generation: String::new(),
                mutation_uid: String::new(),
                idents: Vec::new(),
                refs: None,
                leaves: None,
            },
        )
        .unwrap();
        let RpcResponse::Mutated { revision, .. } = response else {
            panic!("unexpected {response:?}");
        };
        let note: GenerationNote = serde_json::from_slice(
            &std::fs::read(format!("{}-geracao.json", rig.host_path.display())).unwrap(),
        )
        .unwrap();
        assert_eq!(note.revision, revision, "the note is not one change behind");
        rig.server.stop();
    }

    #[test]
    fn a_change_answered_by_a_main_computer_that_went_back_replaces_nothing_here() {
        let mut rig = rig();
        // The client is well ahead of the backup.
        let mut host = rig.host();
        for title in ["Mais um", "Mais dois"] {
            let mut task = Task::new(rig.document);
            task.title = title.into();
            host.save_task(&task).unwrap();
        }
        drop(host);
        rig.client.sync_from_host(false).unwrap();
        let ahead = rig.client.load_intranet_config().unwrap().synced_revision;
        rig.server.stop();
        // An older main computer: it does not rotate its generation, as one
        // whose note was lost (or that never kept one) would not.
        let note = format!("{}-geracao.json", rig.host_path.display());
        let _ = std::fs::remove_file(&note);
        let mut host = rig.restore_backup();
        let mut replacement = Task::new(rig.document);
        replacement.title = "Substituta".into();
        let reused = host.save_task(&replacement).unwrap();
        drop(host);
        let _ = std::fs::remove_file(&note);
        rig.reconnect();
        let mut edited = task_of(&rig.client, "Original");
        assert_eq!(edited.id, reused);
        edited.notes = "Edição ao vivo".into();
        let error = rig.client.save_task(&edited).unwrap_err().to_string();
        // F3.0a2: the task's identity is not on the restored main computer,
        // so the change is refused there before anything is written (and
        // kept here as a card, review F3.0a2 finding 7).
        assert!(
            error.contains("mais antiga") || error.starts_with(crate::idrefs::UNPROVEN),
            "{error}"
        );
        // Nothing of the main computer's answer was taken in.
        assert_eq!(
            titles(&rig.client),
            ["Extra", "Mais dois", "Mais um", "Original"]
        );
        assert_eq!(
            rig.client.load_intranet_config().unwrap().synced_revision,
            ahead
        );
    }

    #[test]
    fn a_revision_read_too_early_is_not_taken_for_a_rollback_and_a_stale_note_is_not_either() {
        let note = |generation: &str, revision: i64, previous: &[&str]| GenerationNote {
            generation: generation.into(),
            revision,
            previous: previous.iter().map(|p| p.to_string()).collect(),
        };
        let judge = |stored: Option<&str>, note: Option<&GenerationNote>, now: i64, again: i64| {
            match judge_generation(stored, note, now, || again) {
                GenerationVerdict::Keep => "keep",
                GenerationVerdict::Adopt => "adopt",
                GenerationVerdict::Rotate => "rotate",
            }
        };
        let n = note("g2", 12, &["g1"]);
        // Another opening noted 12 while this one still read 10: read again.
        assert_eq!(judge(Some("g2"), Some(&n), 10, 12), "keep");
        // Still 10 when read again: a real rollback.
        assert_eq!(judge(Some("g2"), Some(&n), 10, 10), "rotate");
        assert_eq!(judge(Some("g2"), Some(&n), 12, 0), "keep");
        // A file that still carries an id the note replaced is an older file.
        assert_eq!(judge(Some("g1"), Some(&n), 20, 20), "rotate");
        // An id the note never heard of (a stale copy of the note): adopted.
        assert_eq!(judge(Some("g9"), Some(&n), 5, 5), "adopt");
        assert_eq!(judge(None, Some(&n), 20, 20), "rotate");
        assert_eq!(judge(Some("g2"), None, 3, 3), "keep");
    }

    #[test]
    // Windows files: read-only is only ever set back to writable here.
    #[allow(clippy::permissions_set_readonly_false)]
    fn a_note_that_cannot_be_written_never_rotates_at_every_opening_nor_loses_the_rollback() {
        let mut rig = rig();
        let first = rig.host().host_generation().unwrap();
        rig.server.stop();
        let note = format!("{}-geracao.json", rig.host_path.display());
        let mut permissions = std::fs::metadata(&note).unwrap().permissions();
        permissions.set_readonly(true);
        std::fs::set_permissions(&note, permissions.clone()).unwrap();
        // The library goes back to the backup (a lower revision than noted)
        // while the note cannot be replaced.
        for suffix in ["-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", rig.host_path.display()));
        }
        std::fs::copy(&rig.backup, &rig.host_path).unwrap();
        let seen: Vec<String> = (0..3)
            .map(|_| {
                Store::open(&rig.host_path)
                    .unwrap()
                    .host_generation()
                    .unwrap()
            })
            .collect();
        assert_ne!(
            seen[0], first,
            "the rollback is detected and kept in the library"
        );
        assert!(
            seen.iter().all(|g| *g == seen[0]),
            "once, not at every opening: {seen:?}"
        );
        // The history grows past the old revision: the rollback is not forgotten.
        let mut host = Store::open(&rig.host_path).unwrap();
        while host.cabinet_revision().unwrap() <= rig.synced_after_backup + 1 {
            let mut task = Task::new(rig.document);
            task.title = "Crescendo".into();
            host.save_task(&task).unwrap();
        }
        assert_eq!(host.host_generation().unwrap(), seen[0]);
        drop(host);
        permissions.set_readonly(false);
        std::fs::set_permissions(&note, permissions).unwrap();
        // Once the note can be written the library's id is adopted, as it is.
        let adopted = Store::open(&rig.host_path)
            .unwrap()
            .host_generation()
            .unwrap();
        assert_eq!(adopted, seen[0]);
        assert_eq!(
            Store::open(&rig.host_path)
                .unwrap()
                .host_generation()
                .unwrap(),
            adopted
        );
        let leftovers = std::fs::read_dir(rig._dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp-"))
            .count();
        assert_eq!(leftovers, 0, "the note is written whole and renamed");
    }

    #[test]
    fn openings_of_the_same_library_at_the_same_time_never_rotate_the_generation() {
        let rig = rig();
        let mut host = rig.host();
        let first = host.host_generation().unwrap();
        let path = rig.host_path.clone();
        let readers: Vec<_> = (0..4)
            .map(|_| {
                let path = path.clone();
                std::thread::spawn(move || {
                    let mut seen = Vec::new();
                    for _ in 0..15 {
                        let mut second = Store::open(&path).unwrap();
                        seen.push(second.host_generation().unwrap());
                    }
                    seen
                })
            })
            .collect();
        for round in 0..15 {
            let mut task = Task::new(rig.document);
            task.title = format!("Rodada {round}");
            host.save_task(&task).unwrap();
            host.host_generation().unwrap();
        }
        for reader in readers {
            assert!(reader.join().unwrap().iter().all(|g| *g == first));
        }
    }

    #[test]
    fn the_history_notes_cost_nothing_when_nothing_was_restored_and_older_builds_ignore_them() {
        let mut rig = rig();
        let before = rig.client.load_intranet_config().unwrap();
        assert!(!before.host_generation.is_empty());
        // Normal growth, a reopening and a forced full copy: no question.
        let mut host = rig.host();
        let mut task = Task::new(rig.document);
        task.title = "Nova".into();
        host.save_task(&task).unwrap();
        drop(host);
        let host = rig.host();
        drop(host);
        rig.client.sync_from_host(false).unwrap();
        rig.client.sync_from_host(true).unwrap();
        assert_eq!(
            rig.client.load_intranet_config().unwrap().host_generation,
            before.host_generation
        );
        assert_eq!(titles(&rig.client), ["Extra", "Nova", "Original"]);
        // The answer of a main computer that never heard of generations.
        let old: RpcResponse = serde_json::from_str(r#"{"UpToDate":{"revision":3}}"#).unwrap();
        assert!(matches!(old, RpcResponse::UpToDate { generation, .. } if generation.is_empty()));
        // And what this one writes is read by one that does not know the field.
        let text = serde_json::to_string(&RpcResponse::UpToDate {
            revision: 3,
            generation: String::new(),
            epoch: String::new(),
            level: 0,
        })
        .unwrap();
        assert_eq!(text, r#"{"UpToDate":{"revision":3}}"#);
        let snapshot = serde_json::to_string(&CabinetSnapshot::default()).unwrap();
        assert!(
            !snapshot.contains("\"generation\":"),
            "never in a transport file"
        );
        // A client without a recorded history takes the first one it sees.
        let mut fresh = before.clone();
        fresh.host_generation.clear();
        write_intranet_config(&rig.client.conn, &fresh).unwrap();
        rig.client.sync_from_host(false).unwrap();
        assert_eq!(
            rig.client.load_intranet_config().unwrap().host_generation,
            before.host_generation
        );
    }
}

#[cfg(test)]
mod lost_reply_tests {
    use super::*;
    use crate::model::sample_capture;
    use crate::resources::Resource;
    use crate::tasks::Task;
    use std::io::Read;
    use std::sync::Mutex;

    /// Stands between a client and the main computer: it forwards each
    /// request, waits for the main computer to finish it (so the change is
    /// committed) and, while `drop_replies` is above zero, closes the
    /// connection without handing the answer back.
    pub(super) struct LossyLine {
        pub(super) addr: SocketAddr,
        drop_replies: Arc<Mutex<usize>>,
        refuse_attachments: Arc<std::sync::atomic::AtomicBool>,
    }

    impl LossyLine {
        pub(super) fn to(host: SocketAddr) -> Self {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            let drop_replies = Arc::new(Mutex::new(0_usize));
            let counter = drop_replies.clone();
            let refuse_attachments = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let refuse = refuse_attachments.clone();
            std::thread::spawn(move || {
                for stream in listener.incoming() {
                    let Ok(mut client) = stream else { continue };
                    let counter = counter.clone();
                    let refuse = refuse.clone();
                    std::thread::spawn(move || {
                        let mut request = Vec::new();
                        let mut chunk = [0_u8; 4096];
                        loop {
                            let Ok(read) = client.read(&mut chunk) else {
                                return;
                            };
                            if read == 0 {
                                return;
                            }
                            request.extend_from_slice(&chunk[..read]);
                            let Some(end) = request.windows(4).position(|w| w == b"\r\n\r\n")
                            else {
                                continue;
                            };
                            let head = String::from_utf8_lossy(&request[..end]).to_lowercase();
                            let length = head
                                .lines()
                                .find_map(|l| l.strip_prefix("content-length:"))
                                .and_then(|v| v.trim().parse::<usize>().ok())
                                .unwrap_or(0);
                            if request.len() >= end + 4 + length {
                                break;
                            }
                        }
                        if refuse.load(std::sync::atomic::Ordering::SeqCst)
                            && String::from_utf8_lossy(&request).contains("FetchAttachmentBytes")
                        {
                            let body = r#"{"Error":{"message":"Anexo indisponível agora."}}"#;
                            let _ = client.write_all(
                                format!(
                                    "HTTP/1.1 400 Bad Request
Content-Type: application/json
Content-Length: {}
Connection: close

{body}",
                                    body.len()
                                )
                                .as_bytes(),
                            );
                            return;
                        }
                        let Ok(mut host) = std::net::TcpStream::connect(host) else {
                            return;
                        };
                        host.write_all(&request).unwrap();
                        let mut answer = Vec::new();
                        let _ = host.read_to_end(&mut answer);
                        // Only the answers to changes are lost (a ping before
                        // the change must get through).
                        let is_change = String::from_utf8_lossy(&request).contains("\"Mutate\"");
                        let lose = is_change && {
                            let mut left = counter.lock().unwrap();
                            let lose = *left > 0;
                            *left = left.saturating_sub(1);
                            lose
                        };
                        if !lose {
                            let _ = client.write_all(&answer);
                        }
                    });
                }
            });
            Self {
                addr,
                drop_replies,
                refuse_attachments,
            }
        }

        pub(super) fn refuse_attachment_fetches(&self, on: bool) {
            self.refuse_attachments
                .store(on, std::sync::atomic::Ordering::SeqCst);
        }

        fn lose_next_replies(&self, count: usize) {
            *self.drop_replies.lock().unwrap() = count;
        }
    }

    struct Pair {
        _dir: tempfile::TempDir,
        host: Store,
        client: Store,
        line: LossyLine,
        _server: HostServer,
        document: i64,
        capture: i64,
    }

    fn pair() -> Pair {
        let dir = tempfile::tempdir().unwrap();
        let host_path = dir.path().join("host.sqlite3");
        let token = generate_token();
        let mut host = Store::open(&host_path).unwrap();
        host.save_intranet_config(&IntranetConfig {
            mode: IntranetMode::Host,
            member_name: "ANFITRIAO".into(),
            bind_addr: "127.0.0.1:0".into(),
            cabinet_token: token.clone(),
            ..IntranetConfig::default()
        })
        .unwrap();
        let receipt = host.import_capture(&sample_capture()).unwrap();
        let server = HostServer::start(host_path, "127.0.0.1:0").unwrap();
        let line = LossyLine::to(server.local_addr());
        let mut client = Store::open(&dir.path().join("client.sqlite3")).unwrap();
        client
            .save_intranet_config(&IntranetConfig {
                mode: IntranetMode::Client,
                member_name: "CLIENTE".into(),
                host_url: format!("http://{}", line.addr),
                cabinet_token: token,
                ..IntranetConfig::default()
            })
            .unwrap();
        client.sync_from_host(false).unwrap();
        Pair {
            _dir: dir,
            host,
            client,
            line,
            _server: server,
            document: receipt.document_id,
            capture: receipt.capture_id,
        }
    }

    #[test]
    fn a_created_resource_whose_reply_was_lost_is_applied_once_and_a_later_host_edit_survives() {
        let mut pair = pair();
        pair.line.lose_next_replies(1);
        let uid = pair
            .client
            .save_resource(
                &Resource {
                    name: "Sala 1".into(),
                    kind: "sala".into(),
                    ..Resource::default()
                },
                None,
            )
            .unwrap();
        // The main computer committed it; this computer only knows the line
        // dropped, so it kept the change in its queue.
        assert_eq!(pair.host.list_resources().unwrap().len(), 1);
        let queued = pair.client.list_offline_outbox().unwrap();
        assert_eq!(queued.len(), 1);
        assert!(queued[0].attempted && !queued[0].uid.is_empty());

        // Meanwhile somebody edits it on the main computer.
        let mut edited = pair.host.list_resources().unwrap().remove(0);
        edited.name = "Sala 1 (reformada)".into();
        let version = pair.host.uid_version("resource", &uid);
        pair.host.save_resource(&edited, version).unwrap();

        // The queue goes again: the same change, recognized, not applied.
        pair.client.sync_from_host(false).unwrap();
        assert!(pair.client.list_offline_outbox().unwrap().is_empty());
        assert!(
            pair.client.list_sync_conflicts().unwrap().is_empty(),
            "{:?}",
            pair.client.list_sync_conflicts().unwrap()
        );
        for store in [&pair.host, &pair.client] {
            let all = store.list_resources().unwrap();
            assert_eq!(all.len(), 1);
            assert_eq!(all[0].name, "Sala 1 (reformada)", "the later edit is kept");
        }
    }

    #[test]
    fn a_draft_whose_reply_was_lost_is_not_inserted_twice() {
        let mut pair = pair();
        pair.line.lose_next_replies(1);
        pair.client
            .save_draft(pair.document, pair.capture, "resposta", "Corpo da minuta")
            .unwrap();
        let drafts = |store: &Store| store.load_document(pair.document).unwrap().drafts.len();
        assert_eq!(drafts(&pair.host), 1, "the main computer committed it");
        assert_eq!(pair.client.list_offline_outbox().unwrap().len(), 1);
        pair.client.sync_from_host(false).unwrap();
        assert!(pair.client.list_offline_outbox().unwrap().is_empty());
        assert_eq!(drafts(&pair.host), 1, "applied once");
        assert_eq!(drafts(&pair.client), 1);
    }

    #[test]
    fn a_task_created_while_the_reply_was_lost_is_not_created_twice_and_the_replay_may_be_cut_too()
    {
        let mut pair = pair();
        pair.line.lose_next_replies(1);
        let mut task = Task::new(pair.document);
        task.title = "Tarefa única".into();
        pair.client.save_task(&task).unwrap();
        let titled = |store: &Store| {
            store
                .list_tasks()
                .unwrap()
                .into_iter()
                .filter(|t| t.title == "Tarefa única")
                .count()
        };
        assert_eq!(titled(&pair.host), 1);
        // A later edit does not rewrite the change that may be on the main
        // computer: it queues after it.
        let mut again = pair
            .client
            .list_tasks()
            .unwrap()
            .into_iter()
            .find(|t| t.title == "Tarefa única")
            .unwrap();
        again.notes = "Revista".into();
        pair.client.save_task(&again).unwrap();
        let queue = pair.client.list_offline_outbox().unwrap();
        assert_eq!(queue.len(), 2, "{queue:?}");
        let second_uid = queue[1].uid.clone();
        // The replay is cut as well: still the same identity afterwards.
        // Since F3.0a2 the creation, maybe applied, is asked about first
        // (`ReceiptOf`) and settled by its receipt: the cut send is the edit.
        pair.line.lose_next_replies(1);
        assert!(pair.client.sync_from_host(false).is_err());
        let queue = pair.client.list_offline_outbox().unwrap();
        assert_eq!(queue.len(), 1, "{queue:?}");
        assert_eq!(queue[0].uid, second_uid);
        assert!(queue[0].attempted);
        pair.client.sync_from_host(false).unwrap();
        assert!(pair.client.list_offline_outbox().unwrap().is_empty());
        assert_eq!(titled(&pair.host), 1, "created once");
        assert_eq!(titled(&pair.client), 1);
        let on_host = pair
            .host
            .list_tasks()
            .unwrap()
            .into_iter()
            .find(|t| t.title == "Tarefa única")
            .unwrap();
        assert_eq!(on_host.notes, "Revista");
        assert!(pair.client.list_sync_conflicts().unwrap().is_empty());
    }

    #[test]
    fn a_repeated_identity_returns_the_numbers_the_change_created_then_not_what_the_library_suggests_now(
    ) {
        let dir = tempfile::tempdir().unwrap();
        let mut host = Store::open(&dir.path().join("host.sqlite3")).unwrap();
        let cfg = IntranetConfig {
            mode: IntranetMode::Host,
            member_name: "ANFITRIAO".into(),
            ..IntranetConfig::default()
        };
        host.save_intranet_config(&cfg).unwrap();
        let capture = sample_capture();
        let import = || RpcRequest::Mutate {
            actor: "Ana".into(),
            mutation: IntranetMutation::ImportCapture {
                capture: capture.clone(),
            },
            client_schema: crate::storage::FOLDER_CONTENT_SCHEMA,
            expected_generation: String::new(),
            mutation_uid: "cccccccc-1".into(),
            idents: Vec::new(),
            refs: None,
            leaves: None,
        };
        let created_of = |response: RpcResponse| match response {
            RpcResponse::Mutated {
                created: Some(created),
                reply: MutationReply::Receipt(receipt),
                ..
            } => (created, receipt),
            other => panic!("unexpected {other:?}"),
        };
        let (first, receipt) = created_of(process_rpc(&mut host, &cfg, import()).unwrap());
        // The library moves on: the atendimento of the import is deleted, so
        // the latest state no longer shows it.
        let attendance = first
            .iter()
            .find(|c| c.kind == crate::idmap::IdKind::Saiop && c.slot == "import")
            .expect("the import created its atendimento")
            .id;
        host.delete_saiop_attendance(attendance).unwrap();
        let (again, _) = created_of(process_rpc(&mut host, &cfg, import()).unwrap());
        assert_eq!(again, first, "the numbers of the first answer");
        // What the library suggests now is something else (the old derivation).
        let now = crate::idmap::created_ids(
            &host,
            &IntranetMutation::ImportCapture {
                capture: capture.clone(),
            },
            &MutationReply::Receipt(receipt),
        )
        .unwrap();
        assert_ne!(now, first, "the scenario needs the latest state to differ");
    }

    #[test]
    fn a_change_whose_answer_was_pruned_is_reported_as_already_applied_and_dropped_from_the_queue()
    {
        let mut pair = pair();
        pair.line.lose_next_replies(1);
        let mut task = Task::new(pair.document);
        task.title = "Tarefa muito atrasada".into();
        pair.client.save_task(&task).unwrap();
        let queued = pair.client.list_offline_outbox().unwrap();
        assert_eq!(queued.len(), 1);
        let count = |store: &Store| {
            store
                .list_tasks()
                .unwrap()
                .into_iter()
                .filter(|t| t.title == "Tarefa muito atrasada")
                .count()
        };
        assert_eq!(count(&pair.host), 1);
        // Weeks pass: the full answers are pruned; the compact record stays.
        pair.host
            .conn
            .execute("DELETE FROM mutation_receipts", [])
            .unwrap();
        let recorded: i64 = pair
            .host
            .conn
            .query_row("SELECT count(*) FROM applied_mutations", [], |r| r.get(0))
            .unwrap();
        assert_eq!(recorded, 1);
        pair.client.sync_from_host(false).unwrap();
        assert!(
            pair.client.list_offline_outbox().unwrap().is_empty(),
            "the entry is dropped"
        );
        assert!(pair.client.list_sync_conflicts().unwrap().is_empty());
        assert_eq!(count(&pair.host), 1, "never applied twice");
        assert_eq!(count(&pair.client), 1);
    }

    #[test]
    fn pruning_uses_indexes_and_ranges_is_not_done_at_every_mutation_and_old_receipts_gain_a_record(
    ) {
        let dir = tempfile::tempdir().unwrap();
        let mut host = Store::open(&dir.path().join("host.sqlite3")).unwrap();
        // The moment of both tables is indexed, and the age prune uses it.
        for table in ["mutation_receipts", "applied_mutations"] {
            let plan: String = host
                .conn
                .prepare(&format!(
                    "EXPLAIN QUERY PLAN DELETE FROM {table} WHERE created_at<'x'"
                ))
                .unwrap()
                .query_map([], |r| r.get::<_, String>(3))
                .unwrap()
                .map(|row| row.unwrap())
                .collect::<Vec<_>>()
                .join(" ");
            assert!(
                plan.contains("USING INDEX") || plan.contains("USING COVERING INDEX"),
                "{table}: {plan}"
            );
        }
        // Pruning is due once, then not for an hour, whatever the number of changes.
        let last = std::sync::atomic::AtomicI64::new(0);
        let t0 = 1_900_000_000;
        assert!(prune_is_due(&last, t0));
        assert!((1..500).all(|n| !prune_is_due(&last, t0 + n)));
        assert!(!prune_is_due(&last, t0 + PRUNE_EVERY_SECS - 1));
        assert!(prune_is_due(&last, t0 + PRUNE_EVERY_SECS));
        // By age and by count, by ranges.
        for n in 0..10 {
            host.conn
                .execute(
                    "INSERT INTO mutation_receipts(uid,created_at,reply) VALUES(?1,?2,x'00')",
                    params![
                        format!("uid-{n}"),
                        if n < 2 {
                            "2000-01-01T00:00:00.000Z"
                        } else {
                            "2999-01-01T00:00:00.000Z"
                        }
                    ],
                )
                .unwrap();
        }
        host.prune_table("mutation_receipts", "2020-01-01T00:00:00.000Z", 5)
            .unwrap();
        let kept: Vec<String> = host
            .conn
            .prepare("SELECT uid FROM mutation_receipts ORDER BY rowid")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert_eq!(
            kept,
            ["uid-5", "uid-6", "uid-7", "uid-8", "uid-9"],
            "the two old ones by age, three by count"
        );
        // A library from before the compact record: the table is new, its
        // record is made from the receipts it already has.
        host.conn
            .execute("DROP TABLE applied_mutations", [])
            .unwrap();
        host.ensure_intranet().unwrap();
        let recorded: i64 = host
            .conn
            .query_row("SELECT count(*) FROM applied_mutations", [], |r| r.get(0))
            .unwrap();
        assert_eq!(recorded, 5);
        // Already there: not made again (a pruned record stays pruned).
        host.conn
            .execute("DELETE FROM applied_mutations", [])
            .unwrap();
        host.ensure_intranet().unwrap();
        let again: i64 = host
            .conn
            .query_row("SELECT count(*) FROM applied_mutations", [], |r| r.get(0))
            .unwrap();
        assert_eq!(again, 0);
    }

    #[test]
    fn the_main_computer_answers_a_repeated_identity_with_the_first_answer_and_old_changes_keep_working(
    ) {
        let dir = tempfile::tempdir().unwrap();
        let mut host = Store::open(&dir.path().join("host.sqlite3")).unwrap();
        let cfg = IntranetConfig {
            mode: IntranetMode::Host,
            member_name: "ANFITRIAO".into(),
            ..IntranetConfig::default()
        };
        host.save_intranet_config(&cfg).unwrap();
        let document = host.import_capture(&sample_capture()).unwrap().document_id;
        let create = |uid: &str, title: &str| {
            let mut task = Task::new(document);
            task.title = title.into();
            RpcRequest::Mutate {
                actor: "Ana".into(),
                mutation: IntranetMutation::SaveTask {
                    task,
                    expected_version: None,
                    no_project: false,
                },
                client_schema: crate::storage::FOLDER_CONTENT_SCHEMA,
                expected_generation: String::new(),
                mutation_uid: uid.into(),
                idents: Vec::new(),
                refs: None,
                leaves: None,
            }
        };
        let id_of = |response: RpcResponse| match response {
            RpcResponse::Mutated {
                reply: MutationReply::Id(id),
                ..
            } => id,
            other => panic!("unexpected {other:?}"),
        };
        let first = id_of(process_rpc(&mut host, &cfg, create("aaaaaaaa-1", "Uma")).unwrap());
        let again = id_of(process_rpc(&mut host, &cfg, create("aaaaaaaa-1", "Uma")).unwrap());
        assert_eq!(first, again, "the first answer, again");
        assert_eq!(
            host.list_tasks()
                .unwrap()
                .iter()
                .filter(|t| t.title == "Uma")
                .count(),
            1
        );
        // Another identity is another change; no identity is today's behaviour.
        let other = id_of(process_rpc(&mut host, &cfg, create("aaaaaaaa-2", "Duas")).unwrap());
        assert_ne!(other, first);
        let plain_a = id_of(process_rpc(&mut host, &cfg, create("", "Sem uid")).unwrap());
        let plain_b = id_of(process_rpc(&mut host, &cfg, create("", "Sem uid")).unwrap());
        assert_ne!(
            plain_a, plain_b,
            "without identity a resend is applied again"
        );
        // An entry written before identities existed reads with none, and an
        // older main computer ignores the field it does not know.
        let old: OutboxEntry = serde_json::from_str(
            r#"{"id":1,"created_at":"x","actor":"a","label":"l","mutation":{"SaveNote":{"document_id":1,"note":"n","expected_version":null}}}"#,
        )
        .unwrap();
        assert!(old.uid.is_empty() && !old.attempted);
        let wire = serde_json::to_string(&create("", "x")).unwrap();
        assert!(!wire.contains("mutation_uid") && !wire.contains("expected_generation"));
        let with: RpcRequest = serde_json::from_str(&wire).unwrap();
        assert!(matches!(with, RpcRequest::Mutate { mutation_uid, .. } if mutation_uid.is_empty()));
    }
}

#[cfg(test)]
mod tied_mirror_tests {
    use super::*;
    use crate::model::sample_capture;
    use crate::sharedfolder::{self, Payload, WriteRequest};
    use crate::tasks::Task;
    use std::path::Path;

    const KEY: &str = "senha-de-teste-123";
    const TIED_AT: &str = "2026-01-01T00:00:00Z";

    fn config(member: &str, files: &[&Path]) -> IntranetConfig {
        IntranetConfig {
            mode: IntranetMode::SharedFolder,
            member_name: member.into(),
            folder_files: files.iter().map(|p| p.display().to_string()).collect(),
            folder_key: KEY.into(),
            ..IntranetConfig::default()
        }
    }

    fn open(dir: &Path, name: &str, member: &str, files: &[&Path]) -> Store {
        let mut store = Store::open(&dir.join(name)).unwrap();
        let mut cfg = store
            .load_intranet_config()
            .unwrap_or_else(|_| config(member, files));
        if cfg.mode != IntranetMode::SharedFolder {
            cfg = config(member, files);
        }
        cfg.folder_files = files.iter().map(|p| p.display().to_string()).collect();
        store.save_intranet_config(&cfg).unwrap();
        store
    }

    fn sync(store: &mut Store, files: &[&Path]) -> FolderSyncReport {
        let mut cfg = store.load_intranet_config().unwrap();
        cfg.folder_files = files.iter().map(|p| p.display().to_string()).collect();
        store.save_intranet_config(&cfg).unwrap();
        store
            .sync_with_folders(&cfg, KEY, false, &crate::ai::Reporter::silent())
            .unwrap()
    }

    fn identity(path: &Path) -> String {
        sharedfolder::read(path, KEY)
            .unwrap()
            .unwrap()
            .content_identity()
    }

    fn titles(store: &Store) -> Vec<String> {
        let mut all: Vec<String> = store
            .list_tasks()
            .unwrap()
            .into_iter()
            .map(|t| t.title)
            .collect();
        all.sort();
        all
    }

    fn copy_all(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for entry in std::fs::read_dir(from).unwrap() {
            let entry = entry.unwrap();
            let target = to.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                copy_all(&entry.path(), &target);
            } else {
                std::fs::copy(entry.path(), target).unwrap();
            }
        }
    }

    fn asides(dir: &Path) -> Vec<PathBuf> {
        let mut found = Vec::new();
        for folder in ["pen", "drive"] {
            for entry in std::fs::read_dir(dir.join(folder)).unwrap() {
                let path = entry.unwrap().path();
                if path.to_string_lossy().contains("divergente") {
                    found.push(path);
                }
            }
        }
        found
    }

    /// Two computers that each reached only one of the two mirrors, so the
    /// mirrors hold different content at the same revision; their headers are
    /// then given the very same moment (a tie). Returns the folder with
    /// everything in it, the computers closed.
    fn diverged(
        edit_a: impl FnOnce(&mut Store, i64),
        edit_b: impl FnOnce(&mut Store, i64),
        compact_pen: bool,
    ) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let pen = dir.path().join("pen").join("ponte-sync.ponte");
        let drive = dir.path().join("drive").join("ponte-sync.ponte");
        std::fs::create_dir_all(pen.parent().unwrap()).unwrap();
        std::fs::create_dir_all(drive.parent().unwrap()).unwrap();
        let both = [pen.as_path(), drive.as_path()];
        let mut a = open(dir.path(), "a.sqlite3", "Casa", &both);
        let document = a.import_capture(&sample_capture()).unwrap().document_id;
        sync(&mut a, &both);
        let mut b = open(dir.path(), "b.sqlite3", "Celular", &both);
        sync(&mut b, &both);
        edit_a(&mut a, document);
        sync(&mut a, &[pen.as_path()]);
        edit_b(&mut b, document);
        sync(&mut b, &[drive.as_path()]);
        for path in [&pen, &drive] {
            let mut copy = sharedfolder::read(path, KEY).unwrap().unwrap();
            if compact_pen && path == &pen {
                // The history of this copy was summarized: what it carries
                // beyond the other can no longer be replayed.
                copy.payload.journal.clear();
            }
            let Payload {
                snapshot,
                applied,
                journal,
                refs_since,
            } = copy.payload;
            let payload = Payload {
                snapshot,
                applied,
                journal,
                refs_since,
            };
            sharedfolder::write_stamped(
                path,
                KEY,
                &WriteRequest {
                    lineage: &copy.header.lineage,
                    revision: copy.header.revision,
                    writer: &copy.header.writer,
                    writer_name: &copy.header.writer_name,
                    schema_version: copy.header.schema_version,
                },
                &payload,
                &copy.blobs,
                TIED_AT,
            )
            .unwrap();
        }
        let (h_pen, h_drive) = (
            sharedfolder::read_header(&pen).unwrap().unwrap(),
            sharedfolder::read_header(&drive).unwrap().unwrap(),
        );
        assert_eq!(
            (h_pen.revision, &h_pen.written_at),
            (h_drive.revision, &h_drive.written_at),
            "the scenario needs tied headers"
        );
        assert_ne!(identity(&pen), identity(&drive), "and different content");
        dir
    }

    #[test]
    fn copies_tied_on_revision_and_moment_give_the_same_base_in_either_folder_order() {
        let dir = diverged(
            |a, _| {
                let mut task = a.list_tasks().unwrap().remove(0);
                task.title = "Título de A".into();
                a.save_task(&task).unwrap();
            },
            |b, _| {
                let mut task = b.list_tasks().unwrap().remove(0);
                task.title = "Título de B".into();
                b.save_task(&task).unwrap();
            },
            false,
        );
        // The same world twice; the computer only differs in the order of
        // its folders.
        let other = tempfile::tempdir().unwrap();
        copy_all(dir.path(), other.path());
        let mut results = Vec::new();
        for (root, order) in [(dir.path(), [0, 1]), (other.path(), [1, 0])] {
            let pen = root.join("pen").join("ponte-sync.ponte");
            let drive = root.join("drive").join("ponte-sync.ponte");
            let folders = [&pen, &drive];
            let ordered = [folders[order[0]].as_path(), folders[order[1]].as_path()];
            let mut a = open(root, "a.sqlite3", "Casa", &ordered);
            let mut b = open(root, "b.sqlite3", "Celular", &ordered);
            // B reads the folders the other way round.
            let reversed = [ordered[1], ordered[0]];
            sync(&mut a, &ordered);
            sync(&mut b, &reversed);
            sync(&mut a, &ordered);
            // Converged: same mirrors, same library, and nothing of either
            // edit is silently gone (the losing one is a conflict to decide).
            assert_eq!(identity(&pen), identity(&drive), "the mirrors agree");
            assert_eq!(titles(&a), titles(&b), "the computers agree");
            let conflicts =
                a.list_sync_conflicts().unwrap().len() + b.list_sync_conflicts().unwrap().len();
            assert!(conflicts >= 1, "the other edit is kept as a conflict");
            results.push((titles(&a), conflicts, identity(&pen)));
        }
        assert_eq!(
            (&results[0].0, results[0].1),
            (&results[1].0, results[1].1),
            "the same base whatever the order of the folders"
        );
    }

    #[test]
    // Windows files: read-only is only ever set back to writable here.
    #[allow(clippy::permissions_set_readonly_false)]
    fn a_copy_kept_aside_is_reused_on_a_retry_and_a_mirror_that_cannot_be_written_is_reported() {
        let dir = diverged(
            |a, _| {
                let mut task = a.list_tasks().unwrap().remove(0);
                task.title = "Título de A".into();
                a.save_task(&task).unwrap();
            },
            |b, _| {
                let mut task = b.list_tasks().unwrap().remove(0);
                task.title = "Título de B".into();
                b.save_task(&task).unwrap();
            },
            false,
        );
        // Kept aside twice: one archive, the same name; something else under
        // that name is refused, not mistaken for it.
        let pen = dir.path().join("pen").join("ponte-sync.ponte");
        let drive = dir.path().join("drive").join("ponte-sync.ponte");
        let first = sharedfolder::keep_aside(&pen).unwrap();
        assert_eq!(sharedfolder::keep_aside(&pen).unwrap(), first);
        let archives = |folder: &str| {
            std::fs::read_dir(dir.path().join(folder))
                .unwrap()
                .filter(|e| {
                    e.as_ref()
                        .unwrap()
                        .file_name()
                        .to_string_lossy()
                        .contains("divergente")
                })
                .count()
        };
        assert_eq!(archives("pen"), 1);
        let taken = sharedfolder::aside_path(&drive).unwrap();
        std::fs::write(&taken, b"outra coisa").unwrap();
        assert!(sharedfolder::keep_aside(&drive).is_err());
        std::fs::remove_file(&taken).unwrap();

        // A mirror the cloud client holds: the exchange reports it, in the
        // summary too, and the other mirror is written.
        let mut permissions = std::fs::metadata(&pen).unwrap().permissions();
        permissions.set_readonly(true);
        std::fs::set_permissions(&pen, permissions.clone()).unwrap();
        let both = [pen.as_path(), drive.as_path()];
        let mut b = open(dir.path(), "b.sqlite3", "Celular", &both);
        let report = sync(&mut b, &both);
        permissions.set_readonly(false);
        std::fs::set_permissions(&pen, permissions).unwrap();
        assert_eq!(
            report.unwritten,
            vec![pen.display().to_string()],
            "{report:?}"
        );
        assert!(
            report.summary().contains("⚠ 1 pasta não regravada"),
            "{}",
            report.summary()
        );
        assert_eq!(archives("pen"), 1, "the retry made no second archive");
    }

    #[test]
    fn unwritten_summary_agrees_in_number() {
        let mut report = FolderSyncReport {
            unwritten: vec!["A".into()],
            ..Default::default()
        };
        assert!(report.summary().contains("⚠ 1 pasta não regravada"));
        report.unwritten.push("B".into());
        assert!(report.summary().contains("⚠ 2 pastas não regravadas"));
    }

    #[test]
    fn a_copy_whose_unique_creation_left_the_journal_is_kept_aside_not_overwritten() {
        let dir = diverged(
            |a, document| {
                let mut task = Task::new(document);
                task.title = "Só em A".into();
                a.save_task(&task).unwrap();
            },
            |b, _| {
                let mut task = b.list_tasks().unwrap().remove(0);
                task.title = "Editada em B".into();
                b.save_task(&task).unwrap();
            },
            true,
        );
        // A computer that never saw the branch of A reads both mirrors, in
        // either order, in two identical worlds.
        let other = tempfile::tempdir().unwrap();
        copy_all(dir.path(), other.path());
        for (root, order) in [(dir.path(), [0, 1]), (other.path(), [1, 0])] {
            let pen = root.join("pen").join("ponte-sync.ponte");
            let drive = root.join("drive").join("ponte-sync.ponte");
            let folders = [&pen, &drive];
            let ordered = [folders[order[0]].as_path(), folders[order[1]].as_path()];
            let mut b = open(root, "b.sqlite3", "Celular", &ordered);
            // Nor the guard copy of A, nor A, brings it back.
            let a = open(root, "a.sqlite3", "Casa", &ordered);
            let _ = std::fs::remove_file(a.guard_copy_path().unwrap());
            drop(a);
            sync(&mut b, &ordered);
            assert_eq!(identity(&pen), identity(&drive), "the mirrors agree");
            let kept_in_library = titles(&b).contains(&"Só em A".to_owned());
            let aside = asides(root);
            let kept_aside = aside.iter().any(|path| {
                sharedfolder::read(path, KEY)
                    .unwrap()
                    .unwrap()
                    .payload
                    .snapshot
                    .tasks
                    .iter()
                    .any(|t| t.title == "Só em A")
            });
            assert!(
                kept_in_library || kept_aside,
                "the creation is neither in the library nor kept aside (order {order:?})"
            );
        }
    }

    /// The sentence that tells which record the main computer renumbered
    /// reaches the window: the status of the bar and the answer of a manual
    /// synchronization (it used to be dropped on the way).
    #[cfg(feature = "desktop")]
    #[test]
    fn the_renumber_sentence_of_a_team_synchronization_reaches_the_window() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("client.sqlite3")).unwrap();
        let cfg = IntranetConfig {
            mode: IntranetMode::Client,
            member_name: "SERVIDOR-A".into(),
            host_url: "http://127.0.0.1:7878".into(),
            ..IntranetConfig::default()
        };
        let sentence =
            "O registro “Ligação” passou de MANUAL-2026/0005 para MANUAL-2026/0006 ao sincronizar.";
        let mut panel = IntranetPanel::default();
        panel.apply_sync_outcome(
            &mut store,
            &cfg,
            SyncOutcome {
                result: Ok(SyncDone {
                    changed: true,
                    summary: sentence.into(),
                    notes: Vec::new(),
                }),
                manual: true,
            },
        );
        assert!(
            panel
                .status_summary
                .contains("passou de MANUAL-2026/0005 para MANUAL-2026/0006"),
            "{}",
            panel.status_summary
        );
        assert!(panel.message.contains(sentence), "{}", panel.message);
        // Without a renumbering the words are what they always were.
        let mut quiet = IntranetPanel::default();
        quiet.apply_sync_outcome(
            &mut store,
            &cfg,
            SyncOutcome {
                result: Ok(SyncDone {
                    changed: true,
                    summary: String::new(),
                    notes: Vec::new(),
                }),
                manual: true,
            },
        );
        assert_eq!(
            quiet.message,
            "Acervo sincronizado com o computador principal."
        );
        assert!(!quiet.status_summary.contains("passou de"));
    }
}

#[cfg(test)]
mod size_limit_tests {
    use super::*;
    use crate::sharedfolder;

    const KEY: &str = "senha-de-teste-123";

    fn config(files: &[String]) -> IntranetConfig {
        IntranetConfig {
            mode: IntranetMode::SharedFolder,
            member_name: "Servidor A".into(),
            folder_files: files.to_vec(),
            folder_key: KEY.into(),
            ..IntranetConfig::default()
        }
    }

    #[test]
    fn a_library_over_the_limit_is_refused_early_and_nothing_is_lost() {
        let dir = tempfile::tempdir().unwrap();
        let drive = dir.path().join("Drive").join("ponte-sync.ponte");
        std::fs::create_dir_all(drive.parent().unwrap()).unwrap();
        let files = vec![drive.display().to_string()];
        let mut store = Store::open(&dir.path().join("a.sqlite3")).unwrap();
        store.save_intranet_config(&config(&files)).unwrap();
        let document = store
            .import_capture(&crate::model::sample_capture())
            .unwrap()
            .document_id;
        let sync = |store: &mut Store| {
            let cfg = store.load_intranet_config().unwrap();
            store.sync_with_folders(&cfg, KEY, false, &crate::ai::Reporter::silent())
        };
        sync(&mut store).unwrap();
        let before = std::fs::read(&drive).unwrap();

        // A change that no longer fits in the file.
        let owner = crate::attachments::Owner::Document(document);
        store
            .add_attachment(owner, "grande.txt", "", &vec![b'x'; 6000])
            .unwrap();
        sharedfolder::set_write_limit_for_test(2000);
        let error = sync(&mut store).unwrap_err().to_string();
        assert!(
            error.starts_with("Nenhuma pasta pôde ser gravada: O acervo passa de 512 MB"),
            "{error}"
        );
        assert!(error.contains("Nada foi gravado") && error.contains("esvazie a Lixeira"));
        assert!(
            error.contains("anexos grandes") && !error.contains(".."),
            "{error}"
        );
        assert!(error.contains("As alterações continuam guardadas neste computador."));
        // The file in the folder is exactly what it was, with no copy kept
        // aside and no leftover; the change is still here and still queued.
        assert_eq!(std::fs::read(&drive).unwrap(), before);
        assert_eq!(drive.parent().unwrap().read_dir().unwrap().count(), 1);
        assert_eq!(store.list_attachments(owner).unwrap().len(), 1);
        assert!(!store.list_offline_outbox().unwrap().is_empty());

        // The blobs alone fit, the whole file (the library's data, framing
        // and seal) does not: refused by the exact size, before any folder is
        // touched (so no copy is kept aside for a rewrite that cannot happen).
        let bound = crate::folder_health::blob_bound(&store.export_snapshot().unwrap());
        sharedfolder::set_write_limit_for_test(bound + 1);
        let error = sync(&mut store).unwrap_err().to_string();
        assert!(
            error.contains("O acervo passa de 512 MB") && error.contains("daria"),
            "{error}"
        );
        assert!(error.contains("Nada foi gravado"), "{error}");
        assert_eq!(std::fs::read(&drive).unwrap(), before);
        assert_eq!(drive.parent().unwrap().read_dir().unwrap().count(), 1);
        assert!(!store.list_offline_outbox().unwrap().is_empty());

        // With room again the same change goes through.
        sharedfolder::set_write_limit_for_test(sharedfolder::MAX_FILE_BYTES);
        let report = sync(&mut store).unwrap();
        assert!(!report.written_to.is_empty());
        let written = sharedfolder::read(&drive, KEY).unwrap().unwrap();
        assert_eq!(written.blobs.attachments.len(), 1);
        assert!(store.list_offline_outbox().unwrap().is_empty());
    }
}
