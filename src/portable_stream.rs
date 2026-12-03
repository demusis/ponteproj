//! "Cópia portátil", format 2 (E4, RF14): the encrypted stream.
//!
//! ```text
//! PONTE-COPIA1\n
//! {"formato":2,"esquema":…,"gravada_em":…,"gravada_por":…,"documentos":…,
//!  "sal":"…16 bytes…","nonce":"…7 bytes…","bloco":1048576,
//!  "kdf":{"nome":"PBKDF2-SHA256","iteracoes":600000}}\n
//! <block 0><block 1>…<last block>
//! ```
//!
//! - The magic is the one of format 1, and the header line carries every
//!   field that format 1's does, with the same meaning of the ones a reader
//!   of format 1 looks at before it decrypts anything (`formato`, `esquema`,
//!   `sal`, `nonce`): a 0.52 or a 0.53 reads the line, sees `formato` 2 and
//!   asks for an update, without opening anything (a file above 512 MB they
//!   refuse by its size, before the line). `nonce` keeps its name for
//!   that reason; in format 2 it is the 7-byte prefix of the block nonces.
//! - The key is PBKDF2-HMAC-SHA256 (600,000 iterations) of the password with
//!   the file's own 16-byte random salt: a new key for every file.
//! - The body is the plain stream cut into blocks of up to `bloco` bytes
//!   (1 MiB), each sealed with AES-256-GCM:
//!   - nonce = the 7-byte prefix ‖ the block number (4 bytes, big-endian) ‖
//!     a last-block flag (1 byte, `00` or `01`): unique under each key;
//!   - authenticated data = the SHA-256 of the header line as written, so
//!     every block is tied to the header of its own copy;
//!   - a block that is moved, dropped, repeated, taken from another file or
//!     cut off fails its tag; and nothing may follow the block flagged last.
//!
//! The reader looks one block ahead to know which block is the last: that is
//! how a stream cut at a block boundary, or with bytes after the end, is
//! refused. Memory: one block (and the one looked ahead) at a time.
use crate::sharedfolder::PORTABLE_MAGIC;
use anyhow::{ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use ring::aead::{self, LessSafeKey, Nonce};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, Read, Seek, SeekFrom, Write};

/// The format this module writes and reads.
pub const FORMAT_2: u32 = 2;
/// The size of the blocks this build writes.
pub const BLOCK_BYTES: usize = 1 << 20;
/// The smallest block a reader accepts (the tests use small blocks).
pub const MIN_BLOCK_BYTES: usize = 1 << 10;
/// The random prefix of the block nonces.
pub const NONCE_PREFIX_BYTES: usize = 7;
/// The random salt of the file.
pub const SALT_BYTES: usize = 16;
/// The name of the key derivation, as the header says it.
pub const KDF_NAME: &str = "PBKDF2-SHA256";
const TAG_BYTES: usize = 16;
/// The longest header line a reader looks at.
const MAX_HEADER_BYTES: u64 = 64 * 1024;

const NEWER: &str = "Esta cópia portátil foi gravada por uma versão mais nova do Ponte. Atualize o Ponte e tente de novo. Nada foi criado.";
const WRONG_PASSWORD: &str = "Senha incorreta, ou a cópia portátil está danificada. Confira a senha (maiúsculas e minúsculas contam). Nada foi criado.";

/// The key derivation of the file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Kdf {
    pub nome: String,
    pub iteracoes: u32,
}

/// The plain header line.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Header2 {
    pub formato: u32,
    /// The library schema of the computer that wrote it.
    pub esquema: i64,
    /// When it was written (UTC, RFC 3339).
    pub gravada_em: String,
    /// Who wrote it (the member name of that computer).
    pub gravada_por: String,
    pub documentos: usize,
    /// The salt of this file, base64 (16 bytes).
    pub sal: String,
    /// The prefix of the block nonces of this file, base64 (7 bytes).
    pub nonce: String,
    /// The size of the blocks of plain content.
    pub bloco: u32,
    pub kdf: Kdf,
}

impl Header2 {
    /// What this reader accepts in a header, checked before any key is
    /// derived or any buffer made: the format and the schema are not newer
    /// than this build's, the key derivation is the one this build uses (a
    /// header cannot ask for more work than it does), the block is within
    /// bounds, the salt and the prefix have their sizes.
    pub fn check(&self) -> Result<()> {
        ensure!(self.formato <= FORMAT_2, NEWER);
        ensure!(self.formato == FORMAT_2, crate::portable_copy::DAMAGED);
        ensure!(self.esquema <= crate::storage::SCHEMA_VERSION, "Esta cópia portátil foi feita por uma versão mais nova do Ponte (versão {} do acervo; este Ponte conhece até a {}). Atualize o Ponte e tente de novo. Nada foi criado.", self.esquema, crate::storage::SCHEMA_VERSION);
        ensure!(
            self.kdf.nome == KDF_NAME
                && self.kdf.iteracoes == crate::sharedfolder::PBKDF2_ITERATIONS,
            crate::portable_copy::DAMAGED
        );
        ensure!(
            (MIN_BLOCK_BYTES..=BLOCK_BYTES).contains(&(self.bloco as usize)),
            crate::portable_copy::DAMAGED
        );
        ensure!(
            STANDARD.decode(&self.sal).map(|s| s.len()) == Ok(SALT_BYTES),
            crate::portable_copy::DAMAGED
        );
        ensure!(
            STANDARD.decode(&self.nonce).map(|n| n.len()) == Ok(NONCE_PREFIX_BYTES),
            crate::portable_copy::DAMAGED
        );
        Ok(())
    }
}

fn key_for(password: &str, salt: &[u8]) -> Result<LessSafeKey> {
    Ok(LessSafeKey::new(
        aead::UnboundKey::new(
            &aead::AES_256_GCM,
            &crate::sharedfolder::derive_key(password, salt),
        )
        .map_err(|_| anyhow::anyhow!("Senha da cópia portátil inválida."))?,
    ))
}

fn block_nonce(prefix: &[u8; NONCE_PREFIX_BYTES], number: u32, last: bool) -> Nonce {
    let mut bytes = [0u8; 12];
    bytes[..NONCE_PREFIX_BYTES].copy_from_slice(prefix);
    bytes[NONCE_PREFIX_BYTES..11].copy_from_slice(&number.to_be_bytes());
    bytes[11] = u8::from(last);
    Nonce::assume_unique_for_key(bytes)
}

fn header_digest(header_line: &[u8]) -> [u8; 32] {
    let digest = ring::digest::digest(&ring::digest::SHA256, header_line);
    let mut out = [0u8; 32];
    out.copy_from_slice(digest.as_ref());
    out
}

/// Writes the header and then the stream, block by block.
pub struct Writer<W: Write> {
    out: W,
    key: LessSafeKey,
    prefix: [u8; NONCE_PREFIX_BYTES],
    aad: [u8; 32],
    block: usize,
    /// The plain bytes of the block being filled (sealed in place).
    buf: Vec<u8>,
    counter: u32,
    written: u64,
}

impl<W: Write> Writer<W> {
    /// Starts a copy: a new salt and a new nonce prefix, the key of this file,
    /// and the header written. `block` is the size of the blocks of plain
    /// content ([`BLOCK_BYTES`] outside the tests).
    pub fn create(
        mut out: W,
        password: &str,
        esquema: i64,
        gravada_em: &str,
        gravada_por: &str,
        documentos: usize,
        block: usize,
    ) -> Result<Self> {
        ensure!(
            (MIN_BLOCK_BYTES..=BLOCK_BYTES).contains(&block),
            "Não foi possível montar a cópia portátil."
        );
        let salt = crate::sharedfolder::random(SALT_BYTES)?;
        let prefix_bytes = crate::sharedfolder::random(NONCE_PREFIX_BYTES)?;
        let header = Header2 {
            formato: FORMAT_2,
            esquema,
            gravada_em: gravada_em.to_owned(),
            gravada_por: gravada_por.to_owned(),
            documentos,
            sal: STANDARD.encode(&salt),
            nonce: STANDARD.encode(&prefix_bytes),
            bloco: block as u32,
            kdf: Kdf {
                nome: KDF_NAME.to_owned(),
                iteracoes: crate::sharedfolder::PBKDF2_ITERATIONS,
            },
        };
        let line = serde_json::to_vec(&header)?;
        ensure!(
            !line.contains(&b'\n'),
            "Não foi possível montar a cópia portátil."
        );
        let mut prefix = [0u8; NONCE_PREFIX_BYTES];
        prefix.copy_from_slice(&prefix_bytes);
        let key = key_for(password, &salt)?;
        out.write_all(PORTABLE_MAGIC)?;
        out.write_all(&line)?;
        out.write_all(b"\n")?;
        Ok(Self {
            out,
            key,
            prefix,
            aad: header_digest(&line),
            block,
            buf: Vec::with_capacity(block + TAG_BYTES),
            counter: 0,
            written: (PORTABLE_MAGIC.len() + line.len() + 1) as u64,
        })
    }

    fn seal_block(&mut self, last: bool) -> Result<()> {
        let nonce = block_nonce(&self.prefix, self.counter, last);
        self.key
            .seal_in_place_append_tag(nonce, aead::Aad::from(&self.aad[..]), &mut self.buf)
            .map_err(|_| anyhow::anyhow!("Não foi possível proteger a cópia portátil."))?;
        self.out.write_all(&self.buf)?;
        self.written += self.buf.len() as u64;
        self.buf.clear();
        self.counter = self
            .counter
            .checked_add(1)
            .context("A cópia portátil tem blocos demais.")?;
        Ok(())
    }

    /// Adds `data` to the stream. A full block is only sealed when more
    /// comes after it (the last block is the one `finish` seals), so the
    /// last-block flag is always right, even for a stream that ends exactly
    /// at a block boundary.
    pub fn put(&mut self, mut data: &[u8]) -> Result<()> {
        while !data.is_empty() {
            if self.buf.len() == self.block {
                self.seal_block(false)?;
            }
            let room = self.block - self.buf.len();
            let take = room.min(data.len());
            self.buf.extend_from_slice(&data[..take]);
            data = &data[take..];
        }
        Ok(())
    }

    /// Seals the last block and ends the stream. Answers the output and the
    /// bytes written in all (the header included).
    pub fn finish(mut self) -> Result<(W, u64)> {
        self.seal_block(true)?;
        self.out.flush()?;
        Ok((self.out, self.written))
    }
}

/// Reads the stream back, block by block, authenticating each.
pub struct Reader<R: BufRead + Seek> {
    inp: R,
    header: Header2,
    key: LessSafeKey,
    prefix: [u8; NONCE_PREFIX_BYTES],
    aad: [u8; 32],
    block: usize,
    body_start: u64,
    counter: u32,
    /// The raw bytes of the next block, already read (to know whether the
    /// block before it is the last).
    ahead: Option<Vec<u8>>,
    finished: bool,
    /// The plain bytes of the block being read, and how many were taken.
    plain: Vec<u8>,
    pos: usize,
}

impl<R: BufRead + Seek> Reader<R> {
    /// Reads the magic and the header line, checks the header, derives the
    /// key. The password is only proved by the first block.
    pub fn open(mut inp: R, password: &str) -> Result<Self> {
        let mut magic = vec![0u8; PORTABLE_MAGIC.len()];
        inp.read_exact(&mut magic)
            .map_err(|_| anyhow::anyhow!(crate::portable_copy::DAMAGED))?;
        ensure!(magic == PORTABLE_MAGIC, crate::portable_copy::DAMAGED);
        let mut line = Vec::new();
        inp.by_ref()
            .take(MAX_HEADER_BYTES + 1)
            .read_until(b'\n', &mut line)?;
        ensure!(
            line.last() == Some(&b'\n') && line.len() as u64 <= MAX_HEADER_BYTES,
            crate::portable_copy::DAMAGED
        );
        line.pop();
        let header: Header2 =
            serde_json::from_slice(&line).context(crate::portable_copy::DAMAGED)?;
        header.check()?;
        let salt = STANDARD.decode(&header.sal)?;
        let prefix_bytes = STANDARD.decode(&header.nonce)?;
        let mut prefix = [0u8; NONCE_PREFIX_BYTES];
        prefix.copy_from_slice(&prefix_bytes);
        let key = key_for(password, &salt)?;
        let body_start = inp.stream_position()?;
        Ok(Self {
            block: header.bloco as usize,
            inp,
            header,
            key,
            prefix,
            aad: header_digest(&line),
            body_start,
            counter: 0,
            ahead: None,
            finished: false,
            plain: Vec::new(),
            pos: 0,
        })
    }

    pub fn header(&self) -> &Header2 {
        &self.header
    }

    /// The next stretch of up to a block (and its tag) of the file.
    fn read_raw(&mut self) -> Result<Vec<u8>> {
        let want = self.block + TAG_BYTES;
        let mut raw = Vec::with_capacity(want);
        self.inp
            .by_ref()
            .take(want as u64)
            .read_to_end(&mut raw)
            .context("Não foi possível ler a cópia portátil.")?;
        Ok(raw)
    }

    /// The plain bytes of the next block, authenticated; `None` after the
    /// block flagged last.
    fn next_block(&mut self) -> Result<Option<Vec<u8>>> {
        if self.finished {
            return Ok(None);
        }
        let mut raw = match self.ahead.take() {
            Some(raw) => raw,
            None => self.read_raw()?,
        };
        ensure!(raw.len() >= TAG_BYTES, crate::portable_copy::DAMAGED);
        // A block shorter than a full one can only be the last. A full one
        // is the last when nothing follows it: whatever follows is read now.
        let last = if raw.len() < self.block + TAG_BYTES {
            true
        } else {
            let next = self.read_raw()?;
            let nothing = next.is_empty();
            self.ahead = Some(next);
            nothing
        };
        let nonce = block_nonce(&self.prefix, self.counter, last);
        let opened = self
            .key
            .open_in_place(nonce, aead::Aad::from(&self.aad[..]), &mut raw)
            .map(|plain| plain.len());
        let Ok(length) = opened else {
            // The first block is where a wrong password shows; a later one
            // that fails is a copy cut off, changed or with something added.
            if self.counter == 0 {
                anyhow::bail!(WRONG_PASSWORD);
            }
            anyhow::bail!(crate::portable_copy::DAMAGED);
        };
        raw.truncate(length);
        self.counter += 1;
        self.finished = last;
        Ok(Some(raw))
    }

    /// Reads and authenticates every block to the end, keeping nothing: a
    /// wrong password, a changed, moved, cut off or lengthened stream is an
    /// error. Call [`Reader::rewind`] to read the content afterwards.
    pub fn verify_all(&mut self) -> Result<()> {
        while self.next_block()?.is_some() {}
        Ok(())
    }

    /// Back to the first block.
    pub fn rewind(&mut self) -> Result<()> {
        self.inp.seek(SeekFrom::Start(self.body_start))?;
        self.counter = 0;
        self.ahead = None;
        self.finished = false;
        self.plain = Vec::new();
        self.pos = 0;
        Ok(())
    }

    /// Fills the next block into `plain`; `false` at the end of the stream.
    fn fill(&mut self) -> Result<bool> {
        match self.next_block()? {
            Some(plain) => {
                self.plain = plain;
                self.pos = 0;
                Ok(true)
            }
            None => Ok(false),
        }
    }

    /// Fills `out` from the stream; the stream ending first is an error.
    pub fn read_exact(&mut self, out: &mut [u8]) -> Result<()> {
        let mut done = 0;
        while done < out.len() {
            if self.pos == self.plain.len() {
                ensure!(self.fill()?, crate::portable_copy::DAMAGED);
                continue;
            }
            let take = (self.plain.len() - self.pos).min(out.len() - done);
            out[done..done + take].copy_from_slice(&self.plain[self.pos..self.pos + take]);
            self.pos += take;
            done += take;
        }
        Ok(())
    }

    /// Whether the stream has nothing left to read.
    pub fn at_end(&mut self) -> Result<bool> {
        loop {
            if self.pos < self.plain.len() {
                return Ok(false);
            }
            if !self.fill()? {
                return Ok(true);
            }
        }
    }
}
