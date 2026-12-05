//! P6a: "Alterações recentes" (stub antes do código).
use crate::storage::Store;
use anyhow::Result;

pub(crate) const FAILED: &str =
    "A lista de alterações recentes não pôde ser atualizada nesta sincronização.";
pub(crate) const KEPT_ROWS: i64 = 1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    New,
    Changed,
    Trashed,
    Purged,
    Gone,
    Epoch,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Arrival {
    pub id: i64,
    pub arrived_at: String,
    pub revision: i64,
    pub kind: String,
    pub key: String,
    pub event: Event,
    pub label: String,
    pub by: String,
    pub at: String,
}

impl Arrival {
    pub fn words(&self) -> String {
        String::new()
    }
}

impl Store {
    pub fn recent_arrivals(&self, _limit: usize) -> Result<Vec<Arrival>> {
        Ok(Vec::new())
    }
}
