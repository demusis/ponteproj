//! The check of the copies by the type of the content (RF13, contract C7).
//!
//! Every BLOB column of the schema is registered here with what it holds. A
//! copy is a good copy only when every value, besides opening with this
//! Windows account, is what its column is made to hold:
//!
//! - [`ContentType::Json`]: sealed JSON that decodes into the Rust type the
//!   program writes there (a type with variants is its own enum);
//! - [`ContentType::Lenient`] and [`ContentType::JsonUnlessTrashedWithDocument`]: the
//!   columns the program itself reads with tolerance. The check accepts
//!   exactly what the reader accepts, no more and no less: a copy is never
//!   refused for content the program would open and use;
//! - [`ContentType::SkippedWhenUnreadable`]: the renumbering notices, whose
//!   reader skips a sealed value that does not open with this Windows
//!   account: the check skips it too, and still refuses one without the
//!   seal (0.54.1);
//! - [`ContentType::Text`]: sealed text (the library settings);
//! - [`ContentType::Bytes`]: sealed free bytes, the file of an attachment or
//!   of a PDF. They are NOT JSON. When the metadata of the row says the
//!   SHA-256 of the file, the bytes that open must have it;
//! - [`ContentType::Digest`]: a digest in the clear, of fixed size (the
//!   `…_hash` columns and `dedup`).
//!
//! Whoever creates a BLOB column registers it here (a test refuses a schema
//! with a column that is not registered). A column that is not registered is
//! still checked for the seal, as before this registry.

use rusqlite::types::ValueRef;
use serde::de::DeserializeOwned;
use sha2::{Digest, Sha256};

/// Decides whether the plain content is what the column holds; the `Err` is
/// the reason, for the log (what the person reads names the table and row).
pub type JsonCheck = fn(&[u8]) -> Result<(), String>;

/// Decides whether the plain bytes are what the plain metadata of the same
/// row says they are.
pub type BytesCheck = fn(metadata: &[u8], bytes: &[u8]) -> Result<(), String>;

/// What proves free bytes: the sealed metadata of the same row.
#[derive(Clone, Copy)]
pub struct BytesProof {
    /// The column of the row that holds the sealed metadata.
    pub metadata_column: &'static str,
    pub check: BytesCheck,
}

/// What one BLOB column holds.
#[derive(Clone, Copy)]
pub enum ContentType {
    /// Sealed JSON of a Rust type.
    Json(JsonCheck),
    /// Sealed JSON of a Rust type, in a table whose own readers SKIP a row
    /// that does not decode into it (they keep working on the rest): the
    /// copy is only held to the seal, as the program is.
    Lenient,
    /// Sealed JSON of a Rust type that the program skips only while the row
    /// is in the Recycle Bin WITH ITS DOCUMENT (a warning, and restoring the
    /// document says why it cannot while the task is unreadable). A row
    /// trashed by itself is listed by the Lixeira, which fails on it, and
    /// outside the Recycle Bin it is an error there: here too.
    JsonUnlessTrashedWithDocument(JsonCheck),
    /// Sealed JSON whose only reader (`all_renumber_notices`, the
    /// renumbering notices) already SKIPS a value that does not open with
    /// this Windows account or does not decode. What it feeds (the notices,
    /// "Número anterior" and the search by an old number) only loses that
    /// one notice. The check skips the same values: a SEALED value that
    /// does not open, or opens into another shape. A value without the mark
    /// of a seal is still refused. Never for documents, tasks, attachments
    /// or the records of the synchronization.
    SkippedWhenUnreadable,
    /// Sealed UTF-8 text.
    Text,
    /// Sealed free bytes, proved by the metadata of the row when there is one.
    Bytes(Option<BytesProof>),
    /// A digest in the clear, of this many bytes.
    Digest(usize),
}

/// One BLOB column of the schema.
pub struct ContentEntry {
    pub table: &'static str,
    pub column: &'static str,
    pub kind: ContentType,
}

/// The size of a SHA-256 digest.
const SHA256: usize = 32;

/// What is said of a JSON that is not what its column holds: the kind of
/// problem and where, NEVER the text of the error, which may quote the value
/// (a name, a number of a document) that was opened with the person's account.
pub(crate) fn json_problem(error: &serde_json::Error) -> String {
    use serde_json::error::Category;
    let kind = match error.classify() {
        Category::Io => "não pôde ser lido",
        Category::Syntax => "não é um JSON válido",
        Category::Data => "tem um campo ou um tipo diferente do esperado",
        Category::Eof => "termina antes da hora",
    };
    format!(
        "o conteúdo {kind} (linha {}, coluna {})",
        error.line(),
        error.column()
    )
}

fn json<T: DeserializeOwned>(plain: &[u8]) -> Result<(), String> {
    serde_json::from_slice::<T>(plain)
        .map(drop)
        .map_err(|error| json_problem(&error))
}

/// What the main computer keeps of an answered change: the receipt of the
/// current format, or, from an older Ponte, the bare answer.
fn receipt(plain: &[u8]) -> Result<(), String> {
    json::<crate::intranet::StoredReceipt>(plain).or_else(|_| json::<serde_json::Value>(plain))
}

/// The file of an attachment or of a PDF: the SHA-256 and the size its
/// metadata names.
fn sha256_of_metadata<T: DeserializeOwned>(
    plain_metadata: &[u8],
    bytes: &[u8],
    fields: fn(&T) -> (&str, usize),
) -> Result<(), String> {
    let metadata: T = serde_json::from_slice(plain_metadata)
        .map_err(|error| format!("metadados ilegíveis: {}", json_problem(&error)))?;
    let (expected, size) = fields(&metadata);
    let actual = format!("{:x}", Sha256::digest(bytes));
    if !expected.eq_ignore_ascii_case(&actual) {
        return Err("o SHA-256 dos bytes não é o dos metadados".to_owned());
    }
    if size != bytes.len() {
        return Err("o tamanho dos bytes não é o dos metadados".to_owned());
    }
    Ok(())
}

fn attachment_bytes(metadata: &[u8], bytes: &[u8]) -> Result<(), String> {
    sha256_of_metadata::<crate::attachments::AttachmentMeta>(metadata, bytes, |meta| {
        (&meta.sha256, meta.size)
    })
}

fn file_bytes(metadata: &[u8], bytes: &[u8]) -> Result<(), String> {
    sha256_of_metadata::<crate::files::FileSummary>(metadata, bytes, |summary| {
        (&summary.sha256, summary.size)
    })
}

const fn entry(table: &'static str, column: &'static str, kind: ContentType) -> ContentEntry {
    ContentEntry {
        table,
        column,
        kind,
    }
}

/// Every BLOB column of the schema, by table (a test keeps it complete).
pub const CONTENT_TYPES: &[ContentEntry] = &[
    // The documents and what hangs from them.
    entry("documents", "identity_hash", ContentType::Digest(SHA256)),
    entry("captures", "content_hash", ContentType::Digest(SHA256)),
    entry(
        "captures",
        "payload",
        ContentType::Json(json::<crate::model::Capture>),
    ),
    entry("notes", "payload", ContentType::Json(json::<String>)),
    entry(
        "drafts",
        "payload",
        ContentType::Json(json::<crate::intranet::StoredDraftPayload>),
    ),
    entry(
        "analyses",
        "payload",
        ContentType::Json(json::<crate::model::Analysis>),
    ),
    entry(
        "tasks",
        "payload",
        ContentType::JsonUnlessTrashedWithDocument(json::<crate::tasks::Task>),
    ),
    entry(
        "files",
        "metadata",
        ContentType::Json(json::<crate::files::FileSummary>),
    ),
    entry(
        "files",
        "payload",
        ContentType::Bytes(Some(BytesProof {
            metadata_column: "metadata",
            check: file_bytes,
        })),
    ),
    entry(
        "page_text",
        "payload",
        ContentType::Json(json::<crate::pdf_reader::PageText>),
    ),
    entry(
        "work_context",
        "payload",
        ContentType::Json(json::<crate::work_context::WorkContext>),
    ),
    entry(
        "document_links",
        "payload",
        ContentType::Json(json::<crate::dossier::LinkPayload>),
    ),
    entry("document_links", "kind_hash", ContentType::Digest(SHA256)),
    entry(
        "attachments",
        "metadata",
        ContentType::Json(json::<crate::attachments::AttachmentMeta>),
    ),
    entry(
        "attachments",
        "payload",
        ContentType::Bytes(Some(BytesProof {
            metadata_column: "metadata",
            check: attachment_bytes,
        })),
    ),
    entry(
        "attachment_texts",
        "payload",
        ContentType::Json(json::<crate::extraction::AttachmentText>),
    ),
    // The attendances.
    entry(
        "saiop_batches",
        "payload",
        ContentType::Json(json::<crate::saiop::SaiopImportBatch>),
    ),
    entry(
        "saiop_attendances",
        "payload",
        ContentType::Json(json::<crate::saiop::SaiopAttendance>),
    ),
    entry(
        "saiop_attendances",
        "raw_import",
        ContentType::Json(json::<crate::saiop::RawSpreadsheetRow>),
    ),
    entry(
        "saiop_auto_failures",
        "payload",
        ContentType::Json(json::<crate::saiop::AutoAttendanceFailure>),
    ),
    // Projects, categories, resources, settings and templates.
    entry(
        "projects",
        "payload",
        ContentType::Json(json::<crate::projects::Project>),
    ),
    entry(
        "categories",
        "payload",
        ContentType::Json(json::<crate::categories::Category>),
    ),
    entry(
        "resources",
        "payload",
        ContentType::Json(json::<crate::resources::Resource>),
    ),
    entry(
        "resource_uses",
        "payload",
        ContentType::Json(json::<crate::resources::ResourceUse>),
    ),
    entry("library_settings", "payload", ContentType::Text),
    entry(
        "personal_templates",
        "payload",
        ContentType::Json(json::<crate::draft_tools::PersonalTemplate>),
    ),
    entry("work_templates", "owner_hash", ContentType::Digest(SHA256)),
    entry(
        "work_templates",
        "payload",
        ContentType::Json(json::<crate::work_templates::TemplateHead>),
    ),
    entry(
        "work_template_versions",
        "payload",
        ContentType::Json(json::<crate::work_templates::TemplateVersion>),
    ),
    entry(
        "instruction_blocks",
        "owner_hash",
        ContentType::Digest(SHA256),
    ),
    entry(
        "instruction_blocks",
        "payload",
        ContentType::Json(json::<crate::work_templates::BlockHead>),
    ),
    entry(
        "instruction_block_versions",
        "payload",
        ContentType::Json(json::<crate::work_templates::BlockVersion>),
    ),
    entry(
        "template_examples",
        "payload",
        ContentType::Json(json::<crate::work_templates::Example>),
    ),
    entry(
        "draft_generations",
        "payload",
        ContentType::Json(json::<crate::work_templates::GenerationRecord>),
    ),
    // This computer's own: configuration, accounts, queues and receipts.
    entry(
        "ai_config",
        "payload",
        ContentType::Json(json::<crate::ai::AiConfig>),
    ),
    entry("draft_conferences", "payload", ContentType::Lenient),
    entry(
        "recent_arrivals",
        "payload",
        ContentType::Json(json::<crate::recent::Payload>),
    ),
    entry(
        "mail_accounts",
        "payload",
        ContentType::Json(json::<crate::imap::MailAccount>),
    ),
    entry(
        "intranet_config",
        "payload",
        ContentType::Json(json::<crate::intranet::IntranetConfig>),
    ),
    entry(
        "rotation_plan",
        "payload",
        ContentType::Json(json::<crate::rotation::Plan>),
    ),
    // P4s: the password that opens a copy kept aside (sealed text).
    entry("aside_copies", "password", ContentType::Text),
    entry("aside_copies", "tried", ContentType::Text),
    entry(
        "item_versions",
        "payload",
        ContentType::Json(json::<crate::intranet::VersionMeta>),
    ),
    entry(
        "team_events",
        "payload",
        ContentType::Json(json::<crate::intranet::TeamEvent>),
    ),
    entry(
        "offline_outbox",
        "payload",
        ContentType::Json(json::<crate::intranet::OutboxEntry>),
    ),
    entry(
        "offline_conflicts",
        "payload",
        ContentType::Json(json::<crate::intranet::SyncConflict>),
    ),
    entry("mutation_receipts", "reply", ContentType::Json(receipt)),
    entry(
        "offline_frame_journal",
        "created",
        ContentType::Json(json::<Vec<crate::idmap::CreatedId>>),
    ),
    entry("renumber_notices", "dedup", ContentType::Digest(SHA256)),
    entry(
        "renumber_notices",
        "payload",
        ContentType::SkippedWhenUnreadable,
    ),
    // The receipts of the command line. The command line is the desktop's:
    // the phone's library has the tables (schema 23 makes them) but never a
    // row, and the types of their contents are not in its build.
    #[cfg(feature = "desktop")]
    entry(
        "plan_import_log",
        "files",
        ContentType::Json(json::<crate::plan_files::Manifest>),
    ),
    #[cfg(feature = "desktop")]
    entry(
        "plan_revision_log",
        "progress",
        ContentType::Json(json::<crate::plan_revision::Progress>),
    ),
    #[cfg(feature = "desktop")]
    entry(
        "plan_revision_log",
        "result",
        ContentType::Json(json::<crate::plan_revision::RevisionResult>),
    ),
];

/// What the registry says of the column, if it is registered.
pub fn content_type(table: &str, column: &str) -> Option<&'static ContentEntry> {
    CONTENT_TYPES
        .iter()
        .find(|entry| entry.table == table && entry.column == column)
}

/// What a stored value turned out to be.
#[derive(Debug, PartialEq, Eq)]
pub enum Verdict {
    /// What its column holds.
    Good,
    /// Not sealed, or sealed in a way that does not open with this account.
    NotSealed,
    /// Opens with this account and is not what its column holds: the reason.
    WrongContent(String),
}

/// The check of one stored value of `column`. `metadata` is the value of
/// the column that proves it, in the same row, when the registry names one.
pub fn judge(
    entry: Option<&ContentEntry>,
    value: ValueRef<'_>,
    metadata: Option<ValueRef<'_>>,
) -> Verdict {
    let ValueRef::Blob(stored) = value else {
        return match entry.map(|entry| entry.kind) {
            Some(ContentType::Digest(_)) => {
                Verdict::WrongContent("o resumo não é um valor binário".to_owned())
            }
            _ => Verdict::NotSealed,
        };
    };
    if let Some(ContentType::SkippedWhenUnreadable) = entry.map(|entry| entry.kind) {
        // What the reader skips (another account's seal, damage, another
        // shape) is skipped here too; a value without the seal is not.
        return if crate::protection::looks_sealed(stored) {
            Verdict::Good
        } else {
            Verdict::NotSealed
        };
    }
    if let Some(ContentType::Digest(size)) = entry.map(|entry| entry.kind) {
        return if stored.len() == size {
            Verdict::Good
        } else {
            Verdict::WrongContent(format!(
                "o resumo tem {} bytes, e deveria ter {size}",
                stored.len()
            ))
        };
    }
    if !crate::protection::looks_sealed(stored) {
        return Verdict::NotSealed;
    }
    let Ok(plain) = crate::protection::unseal(stored) else {
        return Verdict::NotSealed;
    };
    let wrong = |reason: String| Verdict::WrongContent(reason);
    match entry.map(|entry| entry.kind) {
        // Not registered: the seal is all that can be said.
        None => Verdict::Good,
        Some(ContentType::Lenient | ContentType::SkippedWhenUnreadable) => Verdict::Good,
        Some(ContentType::Json(check) | ContentType::JsonUnlessTrashedWithDocument(check)) => {
            match check(&plain) {
                Ok(()) => Verdict::Good,
                Err(reason) => wrong(reason),
            }
        }
        Some(ContentType::Text) => match std::str::from_utf8(&plain) {
            Ok(_) => Verdict::Good,
            Err(error) => wrong(format!("o texto não é UTF-8: {error}")),
        },
        Some(ContentType::Bytes(None)) => Verdict::Good,
        Some(ContentType::Bytes(Some(proof))) => {
            let Some(ValueRef::Blob(sealed_metadata)) = metadata else {
                return wrong("faltam os metadados do arquivo".to_owned());
            };
            let Ok(plain_metadata) = crate::protection::unseal(sealed_metadata) else {
                return Verdict::NotSealed;
            };
            match (proof.check)(&plain_metadata, &plain) {
                Ok(()) => Verdict::Good,
                Err(reason) => wrong(reason),
            }
        }
        Some(ContentType::Digest(_)) => Verdict::Good,
    }
}
