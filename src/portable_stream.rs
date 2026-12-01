//! Portable copy, format 2: the encrypted stream (E4). Stub of the red step.
use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, Seek, Write};

pub const FORMAT_2: u32 = 2;
pub const BLOCK_BYTES: usize = 1 << 20;
pub const MIN_BLOCK_BYTES: usize = 1 << 10;
pub const NONCE_PREFIX_BYTES: usize = 7;
pub const SALT_BYTES: usize = 16;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Kdf {
    pub nome: String,
    pub iteracoes: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Header2 {
    pub formato: u32,
    pub esquema: i64,
    pub gravada_em: String,
    pub gravada_por: String,
    pub documentos: usize,
    pub sal: String,
    pub nonce: String,
    pub bloco: u32,
    pub kdf: Kdf,
}

pub struct Writer<W: Write> {
    out: W,
}

impl<W: Write> Writer<W> {
    pub fn create(
        _out: W,
        _password: &str,
        _esquema: i64,
        _gravada_em: &str,
        _gravada_por: &str,
        _documentos: usize,
        _block: usize,
    ) -> Result<Self> {
        bail!("E4: ainda não implementado")
    }
    pub fn put(&mut self, _data: &[u8]) -> Result<()> {
        bail!("E4: ainda não implementado")
    }
    pub fn finish(self) -> Result<(W, u64)> {
        bail!("E4: ainda não implementado")
    }
}

pub struct Reader<R: BufRead + Seek> {
    inp: R,
}

impl<R: BufRead + Seek> Reader<R> {
    pub fn open(_inp: R, _password: &str) -> Result<Self> {
        bail!("E4: ainda não implementado")
    }
    pub fn header(&self) -> &Header2 {
        unimplemented!()
    }
    pub fn verify_all(&mut self) -> Result<()> {
        bail!("E4: ainda não implementado")
    }
    pub fn rewind(&mut self) -> Result<()> {
        bail!("E4: ainda não implementado")
    }
    pub fn read_exact(&mut self, _buf: &mut [u8]) -> Result<()> {
        bail!("E4: ainda não implementado")
    }
    pub fn at_end(&mut self) -> Result<bool> {
        bail!("E4: ainda não implementado")
    }
    #[allow(dead_code)]
    fn _inp(&mut self) -> &mut R {
        &mut self.inp
    }
}

impl Header2 {
    /// What this reader accepts in a header, checked before any key is
    /// derived or any buffer made. (Stub of the red step.)
    pub fn check(&self) -> Result<()> {
        Ok(())
    }
}
