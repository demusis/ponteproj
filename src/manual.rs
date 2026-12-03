//! Manual records: documents the person creates in the Ponte because they
//! never existed in the SIGADOC (a phone call, an internal memo, a paper
//! letter, an e-mail). They are ordinary documents in every other respect
//! (tasks, notes, drafts, attachments, AI, trash, team sync): a creation or
//! an edit is just a capture with the `ponte://manual/` origin, so the main
//! computer numbers it and replicates it like any import.
use crate::model::{
    Capture, Coverage, ImportOutcome, ImportReceipt, MANUAL_ADAPTER, MANUAL_ORIGIN, MANUAL_PENDING,
};
use crate::storage::Store;
use anyhow::{ensure, Context, Result};
use std::collections::BTreeMap;

/// Kinds offered in the form: key stored in `metadata["manual_kind"]`,
/// label stored in `metadata["document_type"]` (what the ficha shows).
pub const KINDS: &[(&str, &str)] = &[
    ("memorando", "Memorando ou comunicação interna"),
    ("ligacao", "Ligação telefônica"),
    ("email", "E-mail recebido"),
    ("papel", "Ofício ou documento em papel"),
    ("reuniao", "Reunião ou despacho verbal"),
    ("whatsapp", "Conversa do WhatsApp"),
    ("outro", "Outro"),
];

/// Metadata key of every later version of a manual record: the request id
/// of the record's creation, carried forward by each edit. It travels with
/// the versions, so the creation stays known when the first version is
/// purged, whatever the clocks of the devices said (see
/// [`Store::record_creation`]).
pub const CREATION_KEY: &str = "creation_request";

/// Metadata key of the record an `--import-plan` creates: the digest of the
/// whole plan (`plan_import::Checked::digest`). It travels with the version,
/// so a synchronisation tells the same plan run on two computers (one
/// record) from another plan under the same `request_id` (see
/// [`crate::storage::creation_here`]).
pub const PLAN_KEY: &str = "plan_digest";

/// Metadata the Ponte keeps for itself: never shown, exported or searched
/// as a field of the document.
pub fn internal_metadata(key: &str) -> bool {
    key == CREATION_KEY || key == PLAN_KEY
}

/// A request id as the library keeps it: lowercase and hyphenated.
fn request_key(request: &str) -> String {
    uuid::Uuid::parse_str(request.trim())
        .map(|u| u.hyphenated().to_string())
        .unwrap_or_else(|_| request.trim().to_owned())
}

pub fn kind_label(key: &str) -> &str {
    KINDS
        .iter()
        .find(|(k, _)| *k == key)
        .map(|(_, label)| *label)
        .unwrap_or("Outro")
}

/// What the person fills in.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ManualFields {
    pub kind: String,
    pub title: String,
    /// Who sent it or where it came from (free text, administrative).
    pub origin: String,
    /// `AAAA-MM-DD` or empty.
    pub document_date: String,
    pub text: String,
}

impl ManualFields {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            KINDS.iter().any(|(k, _)| *k == self.kind),
            "Escolha o tipo do registro."
        );
        let title = self.title.trim();
        ensure!(
            title.chars().count() >= 3
                && title.len() <= 1000
                && !title.chars().any(char::is_control),
            "Informe um título com pelo menos 3 caracteres."
        );
        ensure!(
            self.origin.len() <= 1000 && !self.origin.chars().any(char::is_control),
            "A origem é grande demais ou tem caracteres inválidos."
        );
        if !self.document_date.trim().is_empty() {
            chrono::NaiveDate::parse_from_str(self.document_date.trim(), "%Y-%m-%d")
                .context("Data do documento inválida; use dd/mm/aaaa.")?;
        }
        ensure!(
            self.text.len() <= crate::model::MAX_CAPTURE_TEXT_BYTES,
            "O texto é maior que 500 KB; resuma-o aqui e anexe o arquivo original."
        );
        Ok(())
    }

    /// Fields as stored in an existing manual record, for the edit form.
    pub fn from_capture(capture: &Capture) -> Self {
        let meta = |key: &str| capture.metadata.get(key).cloned().unwrap_or_default();
        Self {
            kind: {
                let kind = meta("manual_kind");
                if kind.is_empty() {
                    "outro".into()
                } else {
                    kind
                }
            },
            title: capture.title.clone(),
            origin: meta("origin"),
            document_date: meta("document_date"),
            text: capture.text.clone(),
        }
    }

    pub(crate) fn capture(&self, number: &str, registered_by: &str) -> Capture {
        self.capture_with(
            number,
            registered_by,
            uuid::Uuid::new_v4().to_string(),
            BTreeMap::new(),
        )
    }

    /// The capture with a given request id (an import that must recognize
    /// itself, like an e-mail by its Message-ID) and extra metadata.
    pub(crate) fn capture_with(
        &self,
        number: &str,
        registered_by: &str,
        request_id: String,
        extra: BTreeMap<String, String>,
    ) -> Capture {
        let mut metadata = extra;
        metadata.insert("manual_kind".to_string(), self.kind.clone());
        metadata.insert(
            "document_type".to_string(),
            kind_label(&self.kind).to_string(),
        );
        if !self.origin.trim().is_empty() {
            metadata.insert("origin".to_string(), self.origin.trim().to_string());
        }
        if !self.document_date.trim().is_empty() {
            metadata.insert(
                "document_date".to_string(),
                self.document_date.trim().to_string(),
            );
        }
        if !registered_by.trim().is_empty() {
            metadata.insert(
                "registered_by".to_string(),
                registered_by.trim().to_string(),
            );
        }
        Capture {
            schema_version: 1,
            request_id,
            source_url: format!("{MANUAL_ORIGIN}{number}"),
            document_number: number.to_owned(),
            title: self.title.trim().to_owned(),
            captured_at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            text: self.text.trim_end().to_owned(),
            metadata,
            references: vec![],
            coverage: Coverage {
                adapter: MANUAL_ADAPTER.into(),
                recognized: vec![if self.kind == "email" {
                    "e-mail importado".into()
                } else {
                    "registro manual".into()
                }],
                pending: vec![],
            },
        }
    }
}

impl Store {
    /// Creates the record; the number is assigned where the import runs
    /// (the main computer, in a team).
    pub fn create_manual_document(&mut self, fields: &ManualFields) -> Result<ImportReceipt> {
        fields.validate()?;
        let actor = self.active_actor();
        let capture = fields.capture(MANUAL_PENDING, &actor);
        self.import_capture(&capture)
    }

    /// Saves a new version of an existing manual record (same number).
    /// Identical content is reported as `Unchanged`, like any import.
    pub fn update_manual_document(
        &mut self,
        id: i64,
        fields: &ManualFields,
    ) -> Result<ImportReceipt> {
        fields.validate()?;
        let detail = self.load_document(id)?;
        ensure!(
            detail.capture.is_manual(),
            "Este documento veio do SIGADOC; ele não é editado no Ponte."
        );
        ensure!(
            detail.capture.document_number != MANUAL_PENDING,
            "Este registro ainda não recebeu número do computador principal. Aguarde a sincronização para editá-lo."
        );
        let registered_by = detail
            .capture
            .metadata
            .get("registered_by")
            .cloned()
            .unwrap_or_else(|| self.active_actor());
        let mut capture = fields.capture(&detail.capture.document_number, &registered_by);
        // Never before the version it edits (a clock behind the one that
        // wrote it, here or on another device): the current version follows
        // the moment of capture, and an edit stamped before the version it
        // replaces would be kept in the history while the old one stays
        // current, on every device. At an equal moment the version stored
        // after the current one is current everywhere.
        capture.captured_at = not_before(&capture.captured_at, &detail.capture.captured_at);
        // Where the record came from stays with every version: an e-mail's
        // identity and digest let a later import of it be recognized.
        for (key, value) in &detail.capture.metadata {
            if key.starts_with("mail_") || key == "imported_from" || key == PLAN_KEY {
                capture
                    .metadata
                    .entry(key.clone())
                    .or_insert_with(|| value.clone());
            }
        }
        if fields.kind == "whatsapp" {
            // The conversation's details follow what was edited, never the
            // values of an earlier version.
            let old = &detail.capture.metadata;
            let text_changed = fields.text.trim_end() != detail.capture.text.trim_end();
            let chat = crate::whatsapp::clean_chat(&fields.origin);
            if !chat.is_empty() {
                capture.metadata.insert("wa_chat".to_owned(), chat);
            }
            if text_changed || !old.contains_key("wa_messages") {
                let read = crate::whatsapp::stored_summary(&fields.text);
                if read.messages > 0 {
                    let iso = |d: Option<chrono::NaiveDateTime>| {
                        d.map(|d| d.format("%Y-%m-%dT%H:%M").to_string())
                    };
                    for (key, value) in [
                        ("wa_first", iso(read.first)),
                        ("wa_last", iso(read.last)),
                        ("wa_messages", Some(read.messages.to_string())),
                    ] {
                        if let Some(value) = value {
                            capture.metadata.insert(key.to_owned(), value);
                        }
                    }
                }
            } else {
                for key in ["wa_first", "wa_last", "wa_messages"] {
                    if let Some(value) = old.get(key) {
                        capture.metadata.insert(key.to_owned(), value.clone());
                    }
                }
            }
        }
        // The creation travels with every later version, from the first one
        // that changes something (a save that changes nothing stays a save
        // that changes nothing).
        if let Some(carried) = detail.capture.metadata.get(CREATION_KEY) {
            capture
                .metadata
                .insert(CREATION_KEY.to_owned(), carried.clone());
        } else if Self::fields_as_saved(&detail.capture) != Self::fields_as_saved(&capture) {
            if let Some(creation) = self.record_creation(id)? {
                capture.metadata.insert(CREATION_KEY.to_owned(), creation);
            }
        }
        // Written only to the record opened, found by its identity inside
        // the import's transaction, under the number it has then (adendo
        // §9): never to whatever holds the number by then.
        let target = crate::idrefs::ManualTarget::here(&self.conn, id)?;
        // A library whose identities were never shared sends its changes
        // without proofs (the legacy route): a main computer then imports
        // the edit by the number only in the very frame this computer
        // matched (RF21), and the receipt, in the numbers it still shares
        // with it, tells whether it reached the record opened.
        let proofless = crate::idrefs::proofless(&self.conn)?;
        let receipt = self.import_capture_to(&capture, Some(&target))?;
        ensure!(
            !proofless || receipt.document_id == id,
            "O registro editado não corresponde ao documento aberto."
        );
        Ok(receipt)
    }
}

/// `now`, or `edited` when that is a later moment: the moment of capture of
/// an edit, never before the version it edits. Both are RFC 3339; an
/// unreadable `edited` leaves `now`.
fn not_before(now: &str, edited: &str) -> String {
    let parse = |at: &str| chrono::DateTime::parse_from_rfc3339(at.trim()).ok();
    match (parse(now), parse(edited)) {
        (Some(now_at), Some(edited_at)) if edited_at > now_at => edited_at
            .with_timezone(&chrono::Utc)
            .to_rfc3339_opts(chrono::SecondsFormat::AutoSi, true),
        _ => now.to_owned(),
    }
}

impl Store {
    /// The request id of a record's creation: the one its later versions
    /// carry ([`CREATION_KEY`], the first version that carries it in the
    /// order the versions were stored), or else the request id inside the
    /// payload of its first stored version (`captures.created_at`, then that
    /// request id, which
    /// each library sets after the current version whatever the clock says,
    /// and which travels with the version). Never a request that a later
    /// save only attached to an older version, nor the moment of capture,
    /// which is the clock of the device. `None` for a document without
    /// versions.
    pub(crate) fn record_creation(&self, id: i64) -> Result<Option<String>> {
        let rows: Vec<(i64, String, Vec<u8>)> = self
            .conn
            .prepare("SELECT id,created_at,payload FROM captures WHERE document_id=?1")?
            .query_map([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let mut versions: Vec<(
            Option<chrono::DateTime<chrono::FixedOffset>>,
            String,
            String,
            Capture,
        )> = Vec::new();
        for (_row, stored, blob) in rows {
            let Ok(capture) = crate::protection::unseal(&blob)
                .and_then(|plain| Ok(serde_json::from_slice::<Capture>(&plain)?))
            else {
                continue;
            };
            versions.push((
                chrono::DateTime::parse_from_rfc3339(&stored).ok(),
                stored,
                request_key(&capture.request_id),
                capture,
            ));
        }
        // Unreadable moments last; at the same stored moment the request id
        // inside the version decides, which is the same on every device
        // (never the row number, which is not).
        versions.sort_by(|a, b| {
            (a.0.is_none(), a.0, &a.1, &a.2).cmp(&(b.0.is_none(), b.0, &b.1, &b.2))
        });
        if let Some(carried) = versions.iter().find_map(|v| {
            v.3.metadata
                .get(CREATION_KEY)
                .filter(|value| !value.trim().is_empty())
        }) {
            return Ok(Some(request_key(carried)));
        }
        Ok(versions
            .first()
            .map(|v| request_key(&v.3.request_id))
            .filter(|request| !request.is_empty()))
    }

    /// What the record form edits, as a version stores it.
    fn fields_as_saved(capture: &Capture) -> (String, String, String, String, String) {
        let fields = ManualFields::from_capture(capture);
        (
            fields.kind,
            fields.title.trim().to_owned(),
            fields.origin.trim().to_owned(),
            fields.document_date.trim().to_owned(),
            fields.text.trim_end().to_owned(),
        )
    }
}

/// True when the receipt means "nothing changed" (edit identical to the
/// current version).
pub fn unchanged(receipt: &ImportReceipt) -> bool {
    receipt.effective_outcome() == ImportOutcome::Unchanged
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::sample_capture;

    fn fields() -> ManualFields {
        ManualFields {
            kind: "ligacao".into(),
            title: "Ligação do gabinete sobre a reforma".into(),
            origin: "Gabinete do Secretário".into(),
            document_date: "2026-11-04".into(),
            text: "Pedem posição até sexta. Juntado ao processo SEFAZ-PRO-2026/00001 (anotação)."
                .into(),
        }
    }

    #[test]
    fn manual_records_are_numbered_in_sequence_edited_as_versions_and_kept_apart() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("acervo.sqlite3")).unwrap();
        let official = store.import_capture(&sample_capture()).unwrap();
        let year = chrono::Local::now().format("%Y").to_string();

        let first = store.create_manual_document(&fields()).unwrap();
        assert_eq!(first.effective_outcome(), ImportOutcome::Imported);
        let detail = store.load_document(first.document_id).unwrap();
        assert_eq!(
            detail.summary.document_number,
            format!("MANUAL-{year}/0001")
        );
        assert!(detail.summary.manual);
        assert_eq!(
            detail.capture.source_url,
            format!("{MANUAL_ORIGIN}MANUAL-{year}/0001")
        );
        assert_eq!(
            detail.capture.metadata["document_type"],
            "Ligação telefônica"
        );
        assert!(!detail.summary.is_joined, "free text never marks a juntada");
        assert_ne!(first.document_id, official.document_id);
        // The triage task exists like for any document.
        assert!(store
            .list_tasks()
            .unwrap()
            .iter()
            .any(|t| t.document_id == Some(first.document_id)));

        let second = store.create_manual_document(&fields()).unwrap();
        assert_eq!(
            store
                .load_document(second.document_id)
                .unwrap()
                .summary
                .document_number,
            format!("MANUAL-{year}/0002"),
            "same content, new record: manual records are never merged"
        );

        // Editing = new version with the same number; identical edit is ignored.
        let mut edited = fields();
        edited.text.push_str("\nRetorno dado em 05/11.");
        let version = store
            .update_manual_document(first.document_id, &edited)
            .unwrap();
        assert_eq!(version.effective_outcome(), ImportOutcome::Imported);
        assert_eq!(version.document_id, first.document_id);
        let detail = store.load_document(first.document_id).unwrap();
        assert_eq!(
            detail.summary.document_number,
            format!("MANUAL-{year}/0001")
        );
        assert!(detail.capture.text.ends_with("05/11."));
        assert_eq!(store.capture_versions(first.document_id).unwrap().len(), 2);
        let same = store
            .update_manual_document(first.document_id, &edited)
            .unwrap();
        assert!(unchanged(&same));
        assert!(store
            .update_manual_document(official.document_id, &edited)
            .is_err());
        assert_eq!(
            ManualFields::from_capture(&detail.capture).title,
            fields().title
        );

        // Numbers are not reused after trashing.
        store
            .trash_item(crate::trash::Target {
                kind: crate::trash::Kind::Document,
                id: second.document_id,
            })
            .unwrap();
        let third = store.create_manual_document(&fields()).unwrap();
        assert_eq!(
            store
                .load_document(third.document_id)
                .unwrap()
                .summary
                .document_number,
            format!("MANUAL-{year}/0003")
        );

        // Validation guides the person.
        let mut bad = fields();
        bad.title = "ab".into();
        assert!(store
            .create_manual_document(&bad)
            .unwrap_err()
            .to_string()
            .contains("título"));
        bad = fields();
        bad.document_date = "04/11/2026".into();
        assert!(store.create_manual_document(&bad).is_err());

        // The export tells manual records apart.
        let out = dir.path().join("csv");
        std::fs::create_dir_all(&out).unwrap();
        crate::export::export_to(&store, &out).unwrap();
        let csv = std::fs::read_to_string(out.join("documentos.csv")).unwrap();
        assert!(csv.contains(&format!(
            "MANUAL-{year}/0001;Ligação do gabinete sobre a reforma;Manual;"
        )));
    }

    #[test]
    fn the_creation_key_is_not_searchable() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("acervo.sqlite3")).unwrap();
        let mut f = fields();
        let created = store.create_manual_document(&f).unwrap();
        let creation = store.record_creation(created.document_id).unwrap().unwrap();
        f.text.push_str(" Retorno dado.");
        store
            .update_manual_document(created.document_id, &f)
            .unwrap();
        let detail = store.load_document(created.document_id).unwrap();
        assert_eq!(detail.capture.metadata.get(CREATION_KEY), Some(&creation));
        assert!(store.list_documents("creation_request").unwrap().is_empty());
        assert!(store.list_documents(&creation).unwrap().is_empty());
        assert_eq!(store.list_documents("Retorno").unwrap().len(), 1);
    }

    #[test]
    fn versions_stored_at_the_same_moment_are_ordered_alike_on_every_device() {
        // Two versions with the same stored moment and different carried
        // creations, inserted in opposite orders (other row numbers): the
        // payload request id decides, never the row number.
        let mut first = None;
        for reversed in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let mut store = Store::open(&dir.path().join("acervo.sqlite3")).unwrap();
            let doc = store.create_manual_document(&fields()).unwrap().document_id;
            store
                .conn
                .execute("DELETE FROM requests WHERE document_id=?1", [doc])
                .unwrap();
            store
                .conn
                .execute("DELETE FROM captures WHERE document_id=?1", [doc])
                .unwrap_or_default();
            let mut versions = vec![
                ("bbbbbbbb-0000-4000-8000-000000000000", "criacao-b"),
                ("aaaaaaaa-0000-4000-8000-000000000000", "criacao-a"),
            ];
            if reversed {
                versions.reverse();
            }
            for (request, carried) in versions {
                let mut capture = fields().capture("MANUAL-2026/0001", "Teste");
                capture.request_id = request.into();
                capture.metadata.insert(CREATION_KEY.into(), carried.into());
                let payload =
                    crate::protection::seal(&serde_json::to_vec(&capture).unwrap()).unwrap();
                store
                    .conn
                    .execute(
                        "INSERT INTO captures(document_id,content_hash,payload,created_at) VALUES(?1,randomblob(32),?2,'2026-11-25T10:00:00.000Z')",
                        rusqlite::params![doc, payload],
                    )
                    .unwrap();
            }
            let creation = store.record_creation(doc).unwrap().unwrap();
            assert_eq!(creation, "criacao-a", "reversed {reversed}");
            match &first {
                None => first = Some(creation),
                Some(previous) => assert_eq!(previous, &creation),
            }
        }
    }

    #[test]
    fn the_form_opened_before_a_renumber_also_carries_the_creation() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("acervo.sqlite3")).unwrap();
        let mut f = fields();
        let doc = store.create_manual_document(&f).unwrap().document_id;
        let creation = store.record_creation(doc).unwrap().unwrap();
        f.title = "Título revisto".into();
        store
            .update_manual_document_expecting(doc, None, &f)
            .unwrap();
        let detail = store.load_document(doc).unwrap();
        assert_eq!(detail.capture.metadata.get(CREATION_KEY), Some(&creation));
    }
}
