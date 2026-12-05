//! E1 (`desenho-fechamento-v4.md` §7.3, contrato C9): a confirmação de
//! substituir o acervo fica ligada à cópia mostrada na pergunta. A pergunta
//! (`[confirmar-substituicao]`) leva uma ficha ([`ReplaceToken`]) com o que
//! ela mostrou; o "sim" devolve a ficha, e a troca só substitui se a cópia
//! lida agora tem a mesma. Senão, pergunta de novo, com a ficha nova.

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};

/// Starts the question (`intranet::CONFIRM_REPLACE`).
pub(crate) const TAG: &str = "[confirmar-substituicao]";
/// Where the token starts, at the end of the question.
const MARK: &str = " [ficha:";

/// What the question showed: the copy that will replace this library.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "de", rename_all = "snake_case")]
pub enum ReplaceToken {
    /// The folder's copy: lineage, destination, revision and the identity of
    /// its content.
    Folder {
        lineage: String,
        destination: u32,
        revision: i64,
        content: String,
    },
    /// The main computer's library: generation, epoch of its identities and
    /// revision.
    Team {
        generation: String,
        epoch: String,
        revision: i64,
    },
}

impl ReplaceToken {
    pub fn revision(&self) -> i64 {
        match self {
            Self::Folder { revision, .. } | Self::Team { revision, .. } => *revision,
        }
    }

    /// The token as the window and the phone keep it between the question
    /// and the answer.
    pub fn to_text(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    pub fn from_text(text: &str) -> Option<Self> {
        serde_json::from_str(text.trim()).ok()
    }
}

/// The question worded `text`, bound to `token`.
pub(crate) fn ask(text: &str, token: &ReplaceToken) -> String {
    format!("{TAG} {text}{MARK}{}]", token.to_text())
}

/// The question in `error`: its words (without the tag or the token) and the
/// token. `None` for any other error.
pub fn question(error: &str) -> Option<(String, ReplaceToken)> {
    let rest = error.trim_start().strip_prefix(TAG)?;
    let at = rest.rfind(MARK)?;
    let token = rest[at + MARK.len()..].trim_end().strip_suffix(']')?;
    Some((
        rest[..at].trim().to_owned(),
        ReplaceToken::from_text(token)?,
    ))
}

/// `error` as the person reads it: without the token.
pub fn shown(error: &str) -> &str {
    match error.rfind(MARK) {
        Some(at) if error.trim_start().starts_with(TAG) => error[..at].trim_end(),
        _ => error,
    }
}

/// The person's answer, `given`, to the copy read now, `now`: the same token
/// goes on; without one, or with another, the question (`text`) is asked,
/// bound to `now`.
pub(crate) fn confirm(
    given: Option<&ReplaceToken>,
    now: &ReplaceToken,
    text: impl FnOnce() -> String,
) -> Result<()> {
    match given {
        Some(_) => Ok(()),
        None => bail!("{}", ask(&text(), now)),
    }
}

/// "1.203 documentos".
pub(crate) fn count(n: usize, one: &str, many: &str) -> String {
    let digits = n.to_string();
    let mut grouped = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            grouped.push('.');
        }
        grouped.push(c);
    }
    format!("{grouped} {}", if n == 1 { one } else { many })
}

/// What will come in, in the question of a folder: "Pasta “Drive”, revisão
/// 41, 1.203 documentos, gravada em 27/11/2026 18:02".
pub(crate) fn folder_shown(copy: &crate::sharedfolder::Copy) -> String {
    let folder = copy
        .path
        .parent()
        .and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    format!(
        "Pasta “{folder}”, revisão {}, {}, gravada em {}",
        copy.header.revision,
        count(
            copy.payload.snapshot.documents.len(),
            "documento",
            "documentos"
        ),
        crate::labels::datetime(&copy.header.written_at)
    )
}

/// The token of the folder's copy `copy`.
pub(crate) fn folder_token(copy: &crate::sharedfolder::Copy) -> ReplaceToken {
    ReplaceToken::Folder {
        lineage: copy.header.lineage.clone(),
        destination: copy.header.destino,
        revision: copy.header.revision,
        content: copy.content_identity(),
    }
}

/// The token of the question `error` (tests only).
#[cfg(test)]
pub(crate) fn token_of(error: &str) -> ReplaceToken {
    question(error)
        .unwrap_or_else(|| panic!("a pergunta não traz a ficha: {error}"))
        .1
}

/// The question a main computer asks now, answered (tests only).
#[cfg(test)]
pub(crate) fn asked_team(store: &mut crate::storage::Store) -> ReplaceToken {
    token_of(&store.sync_from_host(false).unwrap_err().to_string())
}

/// The question of joining the folders of `cfg` now, answered (tests only).
#[cfg(test)]
pub(crate) fn asked_folder(
    store: &mut crate::storage::Store,
    cfg: &crate::intranet::IntranetConfig,
    key: &str,
) -> ReplaceToken {
    let silent = crate::ai::Reporter::silent();
    token_of(
        &store
            .sync_with_folders(cfg, key, None, &silent)
            .unwrap_err()
            .to_string(),
    )
}
