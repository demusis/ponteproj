//! A troca de senha da pasta compartilhada, no computador, até o ponto sem
//! volta (etapa P4p1 do desenho do fechamento, §7.2; RF11, RF17, RF18).
use crate::ai::Reporter;
use crate::intranet::IntranetConfig;
use crate::storage::Store;
use anyhow::{bail, Result};

/// Até onde a troca de senha chegou.
pub enum RotationOutcome {
    /// O destino novo está em preparo, conferido em todos os espelhos.
    Preparada { destino: u32, notes: Vec<String> },
    /// O plano foi desfeito (outra troca ao mesmo tempo).
    Desfeita { message: String },
}

impl Store {
    /// Troca a senha da pasta para `nova`, até o ponto sem volta.
    pub fn rotate_folder_password(
        &mut self,
        cfg: &IntranetConfig,
        key: &str,
        nova: &str,
        reporter: &Reporter,
    ) -> Result<RotationOutcome> {
        self.begin_folder_rotation(cfg, key, nova, reporter)?;
        bail!("troca de senha da pasta: ainda não feita (P4p1)")
    }

    /// O passo 1: o número do destino novo e o plano.
    pub(crate) fn begin_folder_rotation(
        &mut self,
        _cfg: &IntranetConfig,
        _key: &str,
        _nova: &str,
        _reporter: &Reporter,
    ) -> Result<(u32, Vec<String>)> {
        bail!("troca de senha da pasta: ainda não feita (P4p1)")
    }

    /// Retoma o plano gravado; `None` quando não há plano.
    pub fn resume_folder_rotation(
        &mut self,
        _cfg: &IntranetConfig,
        _key: &str,
        _typed: Option<&str>,
        _reporter: &Reporter,
    ) -> Result<Option<RotationOutcome>> {
        bail!("troca de senha da pasta: ainda não feita (P4p1)")
    }

    /// "Desistir da troca": o plano sai sem a senha nova.
    pub fn give_up_folder_rotation(&mut self) -> Result<()> {
        bail!("troca de senha da pasta: ainda não feita (P4p1)")
    }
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

    #[allow(dead_code)]
    pub(super) fn hit(label: &str) -> anyhow::Result<()> {
        let hook = AT.with(|a| {
            let mut a = a.borrow_mut();
            let at = a.iter().position(|(l, _)| *l == label)?;
            Some(a.remove(at).1)
        });
        hook.map_or(Ok(()), |hook| hook())
    }
}
