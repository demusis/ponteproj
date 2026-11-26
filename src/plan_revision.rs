//! `--revise-plan` (stub: written before the code).
use crate::storage::Store;
use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use std::io::Write;

pub const USAGE: &str = "--revise-plan ARQUIVO.json [--dry-run] [--saida RESULTADO.json]";
pub const EXIT_SOME_REFUSED: i32 = 8;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Revision {
    pub request_id: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RevisionResult {
    pub ok: bool,
}

pub fn parse_revision(bytes: &[u8]) -> Result<Revision> {
    Ok(serde_json::from_slice(bytes)?)
}

impl Store {
    pub fn revise_plan(&mut self, _revision: &Revision, _dry_run: bool) -> Result<RevisionResult> {
        bail!("--revise-plan ainda não foi implementado")
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct CliOptions {
    pub file: String,
    pub dry_run: bool,
    pub output: Option<String>,
}

pub fn parse_cli(_args: &[String]) -> Result<CliOptions> {
    bail!("--revise-plan ainda não foi implementado. Uso: {USAGE}")
}

pub fn execute(
    _options: &CliOptions,
    _place: &crate::cli_output::Place,
    _stdout: &mut dyn Write,
) -> Result<()> {
    bail!("--revise-plan ainda não foi implementado")
}
