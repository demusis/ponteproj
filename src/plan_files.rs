//! The files a plan (`--import-plan`) or a revision (`--revise-plan`)
//! attaches (`attachments: [{path, description?}]`).
//!
//! What the module keeps, and why:
//!
//! - A path is relative to the folder of the plan file, or absolute. Each
//!   file is read ONCE, when the plan file is read (`load`): the bytes kept
//!   in memory are the ones the SHA-256 is computed from and the ones that
//!   are stored. A file changed between a dry run and the real run is read
//!   again by the real run, which uses what it reads then.
//! - Everything the screens check is checked here, before the library is
//!   opened, in a dry run too: a path that leads to no regular file, the
//!   name, the type by content, the size (8 MiB), the description, at most
//!   20 files per item, and at most 16 MiB of files in one run (the limit of
//!   a record created with its files). Two files with the same name, or the
//!   same content, in one list are refused.
//! - The digest of the plan holds, for each file, the name it is stored
//!   under, its SHA-256 and its description, never the path: the same
//!   request id with a changed file is another plan (refused), and a plan
//!   moved with its files to another folder is the same one. A plan without
//!   attachments serialises as before, so its digest does not change.
//! - On an item, the same name and the same SHA-256 is the file already
//!   attached (`existing`): never a second copy. The same content under
//!   another name is the same file too (the library never keeps one content
//!   twice on an item). The same name with ANOTHER content is refused: the
//!   plan never puts two files under one name on an item, and never renames
//!   one on its own (a rerun with an edited file would pile up copies).
use crate::attachments::{self, Owner, MAX_ATTACHMENT_BYTES, MAX_PER_OWNER};
use crate::record_import::MAX_TOTAL_ATTACHMENT_BYTES;
use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::Path;
use std::sync::Arc;

/// The fields of an attachment of the file.
pub(crate) const FIELDS: [&str; 2] = ["path", "description"];

/// A file to attach, as the plan names it. Once read (`load`), it carries
/// the bytes, the name they are stored under and their SHA-256.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanAttachment {
    /// Where the file is: relative to the folder of the plan file, or
    /// absolute. Not part of the digest.
    #[serde(skip_serializing)]
    pub path: String,
    #[serde(default)]
    pub description: String,
    /// The name the file is stored under (the digest holds it).
    #[serde(skip_deserializing)]
    name: String,
    /// The SHA-256 of the bytes read (the digest holds it).
    #[serde(skip_deserializing)]
    sha256: String,
    #[serde(skip)]
    file: Option<Arc<Loaded>>,
}

/// The bytes of a file as they were read, once.
pub(crate) struct Loaded {
    /// The name it is stored under: the file name, made safe as the
    /// importer makes it (`sanitize_file_name`).
    pub name: String,
    pub data: Vec<u8>,
    pub sha256: String,
    /// The human type ("PDF", "Imagem"…).
    pub kind: &'static str,
}

impl std::fmt::Debug for Loaded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Loaded")
            .field("name", &self.name)
            .field("size", &self.data.len())
            .field("sha256", &self.sha256)
            .finish()
    }
}

/// A file attached, as the answers name it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttachedFile {
    pub name: String,
    pub size: usize,
    pub sha256: String,
}

impl PlanAttachment {
    /// The bytes read, or the refusal of a plan whose files were not read
    /// (a plan is read from its file, which gives the folder of its files).
    pub(crate) fn loaded(&self, field: &str) -> Result<&Loaded> {
        self.file.as_deref().ok_or_else(|| {
            anyhow!("{field}: o arquivo do anexo não foi lido; o plano é lido do seu arquivo, cuja pasta é a dos caminhos relativos.")
        })
    }
    pub(crate) fn is_loaded(&self) -> bool {
        self.file.is_some()
    }
    /// The description as it is stored.
    pub(crate) fn description(&self) -> &str {
        self.description.trim()
    }
    /// The file, for an answer (only once read).
    pub(crate) fn attached(&self) -> Option<AttachedFile> {
        self.file.as_deref().map(|file| AttachedFile {
            name: file.name.clone(),
            size: file.data.len(),
            sha256: file.sha256.clone(),
        })
    }
}

/// Two names of files are the same name (Windows does not tell them apart
/// by case).
pub(crate) fn same_name(a: &str, b: &str) -> bool {
    a.trim().to_lowercase() == b.trim().to_lowercase()
}

/// Reads the files of one list (`field` is its place in the file, like
/// `document.attachments`), with paths relative to `base`; `total` adds the
/// bytes of every list of the same file. The refusal is a sentence that
/// names the field and the position (from 1).
pub(crate) fn load(
    list: &mut [PlanAttachment],
    base: &Path,
    field: &str,
    total: &mut usize,
) -> std::result::Result<(), String> {
    if list.len() > MAX_PER_OWNER {
        return Err(format!(
            "{field}: {} anexos; o máximo é {MAX_PER_OWNER} por item, como nas telas. Junte vários arquivos num único PDF ou anexe o resto em outra revisão.",
            list.len()
        ));
    }
    let mut seen: Vec<(String, String)> = Vec::with_capacity(list.len());
    for (index, entry) in list.iter_mut().enumerate() {
        let label = format!("{field}[{}]", index + 1);
        let raw = entry.path.trim();
        if raw.is_empty() || raw.chars().any(char::is_control) {
            return Err(format!(
                "{label}.path: informe o caminho do arquivo, relativo à pasta do arquivo do plano ou absoluto (como anexos/manifestacao.pdf)."
            ));
        }
        attachments::validate_description(&entry.description)
            .map_err(|e| format!("{label}.description: {e}"))?;
        let given = Path::new(raw);
        let path = if given.is_absolute() {
            given.to_path_buf()
        } else {
            base.join(given)
        };
        let shown = path.display();
        let meta = match std::fs::metadata(&path) {
            Ok(meta) => meta,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(format!(
                    "{label}.path: o arquivo \"{shown}\" não existe (um caminho relativo é contado a partir da pasta do arquivo do plano, {}). Confira o nome e a pasta.",
                    base.display()
                ))
            }
            Err(error) => {
                return Err(format!(
                    "{label}.path: não foi possível ler \"{shown}\": {error}."
                ))
            }
        };
        if !meta.is_file() {
            return Err(format!(
                "{label}.path: \"{shown}\" não é um arquivo comum (é uma pasta ou outro tipo de item); informe o caminho de um arquivo."
            ));
        }
        let name = attachments::sanitize_file_name(
            &path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
        );
        if meta.len() > MAX_ATTACHMENT_BYTES as u64 {
            return Err(format!(
                "{label}.path: {}",
                attachments::size_message(&name, meta.len())
            ));
        }
        let mut data = Vec::new();
        std::fs::File::open(&path)
            .and_then(|file| {
                file.take(MAX_ATTACHMENT_BYTES as u64 + 1)
                    .read_to_end(&mut data)
            })
            .map_err(|error| format!("{label}.path: não foi possível ler \"{shown}\": {error}."))?;
        let kind =
            attachments::validate_file(&name, &data).map_err(|e| format!("{label}.path: {e}"))?;
        let sha256 = format!("{:x}", Sha256::digest(&data));
        if let Some(at) = seen.iter().position(|(other, _)| same_name(other, &name)) {
            return Err(format!(
                "{label}.path: o nome \"{name}\" já aparece em {field}[{}]; um item não recebe dois anexos com o mesmo nome. Renomeie um dos arquivos.",
                at + 1
            ));
        }
        if let Some(at) = seen.iter().position(|(_, other)| *other == sha256) {
            return Err(format!(
                "{label}.path: o mesmo conteúdo já aparece em {field}[{}] (\"{}\"); um item recebe cada arquivo uma vez só.",
                at + 1,
                seen[at].0
            ));
        }
        *total += data.len();
        if *total > MAX_TOTAL_ATTACHMENT_BYTES {
            return Err(format!(
                "{label}.path: os anexos do arquivo passam juntos de {} MB, o máximo de uma execução (o mesmo de um registro criado com os seus anexos). Divida-os em planos ou revisões menores.",
                MAX_TOTAL_ATTACHMENT_BYTES / (1024 * 1024)
            ));
        }
        seen.push((name.clone(), sha256.clone()));
        entry.name = name.clone();
        entry.sha256 = sha256.clone();
        entry.file = Some(Arc::new(Loaded {
            name,
            data,
            sha256,
            kind,
        }));
    }
    Ok(())
}

/// Where a file stands on an item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Standing {
    /// The same content is attached and in use, under `name`.
    Present { name: String },
    /// Not in use: the same content is in the Lixeira of the item.
    Trashed,
    /// Another content is attached, in use, under the same name.
    NameTaken { name: String },
    /// Not on the item.
    Absent,
}

/// Where `file` stands on the item `owner`.
pub(crate) fn standing(
    conn: &rusqlite::Connection,
    owner: Owner,
    file: &Loaded,
) -> Result<Standing> {
    let all = attachments::metas_including_trash(conn, owner)?;
    if let Some((meta, _)) = all
        .iter()
        .find(|(meta, trashed)| !trashed && meta.sha256 == file.sha256)
    {
        return Ok(Standing::Present {
            name: meta.name.clone(),
        });
    }
    if let Some((meta, _)) = all
        .iter()
        .find(|(meta, trashed)| !trashed && same_name(&meta.name, &file.name))
    {
        return Ok(Standing::NameTaken {
            name: meta.name.clone(),
        });
    }
    if all
        .iter()
        .any(|(meta, trashed)| *trashed && meta.sha256 == file.sha256)
    {
        return Ok(Standing::Trashed);
    }
    Ok(Standing::Absent)
}

/// How many files are attached to `owner` and in use.
pub(crate) fn in_use(conn: &rusqlite::Connection, owner: Owner) -> Result<usize> {
    Ok(attachments::metas_including_trash(conn, owner)?
        .iter()
        .filter(|(_, trashed)| !trashed)
        .count())
}

/// The folder the relative paths of the plan file at `file` are read from.
pub(crate) fn folder_of(file: &Path) -> &Path {
    file.parent()
        .filter(|folder| !folder.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}
