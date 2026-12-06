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
        Some(given) if given == now => Ok(()),
        // A token of another kind (a folder's, for a main computer) is no
        // answer to this copy: only the question.
        Some(given) if std::mem::discriminant(given) != std::mem::discriminant(now) => {
            bail!("{}", ask(&text(), now))
        }
        Some(given) => bail!(
            "{}",
            ask(&format!("{} {}", changed(given, now), text()), now)
        ),
        None => bail!("{}", ask(&text(), now)),
    }
}

/// "A cópia da pasta mudou desde a pergunta (era a revisão 41, agora é a
/// 44). Confirme de novo para continuar."
fn changed(was: &ReplaceToken, now: &ReplaceToken) -> String {
    let what = match now {
        ReplaceToken::Folder { .. } => "A cópia da pasta",
        ReplaceToken::Team { .. } => "O acervo do computador principal",
    };
    let how = if was.revision() == now.revision() {
        format!("a revisão {} agora tem outro conteúdo", now.revision())
    } else {
        format!(
            "era a revisão {}, agora é a {}",
            was.revision(),
            now.revision()
        )
    };
    format!("{what} mudou desde a pergunta ({how}). Confirme de novo para continuar.")
}

/// "1.203 documentos".
pub(crate) fn count(n: usize, one: &str, many: &str) -> String {
    let digits = n.to_string();
    let mut grouped = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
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

/// The token of the first question of a library entering a team with work
/// of its own: asked before the main computer is contacted, it names no copy;
/// its "sim" only lets the main computer be read, for the second question.
pub(crate) fn first_entry() -> ReplaceToken {
    ReplaceToken::Team {
        generation: String::new(),
        epoch: String::new(),
        revision: 0,
    }
}

/// What will come in, in the second question of a team: "revisão 41, 1.203
/// documentos".
pub(crate) fn team_shown(snapshot: &crate::intranet::CabinetSnapshot) -> String {
    format!(
        "revisão {}, {}",
        snapshot.revision,
        count(snapshot.documents.len(), "documento", "documentos")
    )
}

/// What became of one queued change of a library joining a folder (E1).
pub(crate) type Joined = std::result::Result<
    (
        crate::intranet::IntranetMutation,
        crate::intranet::MutationReply,
        Vec<crate::idmap::CreatedId>,
    ),
    String,
>;

/// The table of §7.3: what of the queue of a library that never synchronized
/// enters the folder's copy. A creation that carries the identities it gave
/// its rows (a manual record to be numbered, a new task), and a change of
/// what the same queue created (the kinds Q6 takes from an old copy); the
/// numbers it names are proved by the insert log of this replay
/// (`IdMap::strict`). Anything else is a card.
pub(crate) fn joins(
    mutation: &crate::intranet::IntranetMutation,
    carried: bool,
) -> Result<(), String> {
    use crate::intranet::IntranetMutation as M;
    match mutation {
        M::ImportCapture { capture, .. } | M::ImportBundle { capture, .. }
            if capture.is_pending_manual() && carried =>
        {
            Ok(())
        }
        M::SaveTask { task, .. } if task.id <= 0 && (!carried || task.uid.is_empty()) => {
            Err(NOT_HERE.into())
        }
        // The changes addressed by row numbers of Q6 (`take_from_old_copy`).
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
        _ => Err(NOT_HERE.into()),
    }
}

const NOT_HERE: &str =
    "só os registros, tarefas e anexos criados aqui, e o que se fez neles, entram na pasta";

impl crate::storage::Store {
    /// Replays `entry`, of the queue of this library joining a folder, on
    /// `store`, the folder's copy adopted (E1, §7.3), with the identities it
    /// carries; `joined` learns what it inserted. `Ok(Err(reason))` is a
    /// card; `Err`, a failure of the insert log or of the identities, stops
    /// the exchange before anything is written.
    pub(crate) fn replay_joining(
        &self,
        store: &mut crate::storage::Store,
        entry: &crate::intranet::OutboxEntry,
        joined: &mut crate::idmap::IdMap,
    ) -> Result<Joined> {
        let ready = joins(&entry.mutation, !entry.idents.is_empty())
            .and_then(|()| joined.remap(&entry.mutation, self, Some(&*store)));
        let ready = match (ready, &entry.mutation) {
            (Ok(_), crate::intranet::IntranetMutation::SaveTask { task, .. })
                if task.id <= 0
                    && store.conn.query_row(
                        "SELECT EXISTS(SELECT 1 FROM tasks WHERE uid=?1)",
                        [&task.uid],
                        |r| r.get::<_, bool>(0),
                    )? =>
            {
                Err("a tarefa já existe na pasta".to_owned())
            }
            (ready, _) => ready,
        };
        let mut mutation = match ready {
            Ok(mutation) => mutation,
            Err(reason) => {
                joined.relearn(&entry.created, &[]);
                return Ok(Err(reason));
            }
        };
        // A project or category the same queue made is a card: what it
        // names goes in without it, in the copy and in its journal.
        match &mut mutation {
            crate::intranet::IntranetMutation::SaveTask { task, .. } => {
                task.project_uid = crate::projects::retain_known(&store.conn, &task.project_uid)?;
                task.categories = crate::categories::retain_known(&store.conn, &task.categories)?;
            }
            crate::intranet::IntranetMutation::SaveWorkContext { value, .. } => {
                value.categories = crate::categories::retain_known(&store.conn, &value.categories)?;
            }
            _ => {}
        }
        // The rows it inserted are the only proof of what it created: the
        // ones that took the identities it carried, or, carrying none, the
        // insert log.
        let execute = |s: &mut crate::storage::Store| {
            s.execute_carrying(&entry.actor, mutation.clone(), &entry.idents, None)
        };
        let (carried, inserted): (_, std::collections::BTreeSet<(String, i64)>) =
            if entry.idents.is_empty() {
                let logged = crate::intranet::replaying_to(&mutation, entry.leaves, || {
                    store.run_logged(execute)
                })?;
                let carried = logged.result?;
                let inserted = logged.closed.and(logged.inserted)?;
                (carried, inserted.into_keys().collect())
            } else {
                match crate::intranet::replaying_to(&mutation, entry.leaves, || execute(store))? {
                    crate::idents::Carried::Applied(reply, rekeyed) => {
                        let rows = rekeyed
                            .applied
                            .into_iter()
                            .map(|(slot, row)| (slot.kind, row));
                        (
                            crate::idents::Carried::Applied(reply, Default::default()),
                            rows.collect(),
                        )
                    }
                    refused => (refused, Default::default()),
                }
            };
        let reply = match carried {
            crate::idents::Carried::Applied(reply, _) => reply,
            crate::idents::Carried::Refused(error) => {
                joined.relearn(&entry.created, &[]);
                return Ok(Err(format!("{error:#}")));
            }
        };
        let created: Vec<crate::idmap::CreatedId> =
            crate::idmap::created_ids(&*store, &mutation, &reply)?
                .into_iter()
                .filter(|c| inserted.contains(&(crate::idents::kind_of(c.kind).to_owned(), c.id)))
                .collect();
        joined.relearn(&entry.created, &created);
        Ok(Ok((mutation, reply, created)))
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
    let asked = token_of(&store.sync_from_host(false).unwrap_err().to_string());
    if asked != first_entry() {
        return asked;
    }
    // A first entry: the second question, after the main computer is read.
    token_of(
        &store
            .sync_from_host_confirmed(false, Some(&asked))
            .unwrap_err()
            .to_string(),
    )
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
