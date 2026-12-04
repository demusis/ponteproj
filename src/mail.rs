//! E-mails saved as `.eml` (Gmail "Mostrar original ▸ Baixar original",
//! Outlook "Salvar como"), imported as manual records of the kind
//! "E-mail recebido": the message becomes a document with its headers and
//! text, and its files become attachments. Nothing here talks to any mail
//! server; the file is read once, here, and the record is sealed like any
//! other.
//!
//! The decoder is deliberately small and works on bytes: RFC 2822 headers
//! (folded, RFC 2047 encoded words), MIME multipart with nesting (boundaries
//! anchored at line starts), base64 and quoted-printable, UTF-8,
//! Windows-1252/ISO-8859-1 and UTF-16, RFC 2231 parameters (encoded and
//! split). It prefers the plain-text rendering of each alternative and
//! falls back to the HTML part stripped of tags; several text parts of a
//! mixed message are kept in order. Anything it cannot read is said in a
//! note, never silently dropped.
//!
//! The same message imported twice is recognized by its Message-ID (the
//! import's `request_id` derives from it), so nothing is duplicated; files
//! that could not be attached the first time are attached on a re-import.
use crate::{
    attachments::Owner,
    intranet::{
        ConflictResolution, IntranetMode, IntranetMutation, MutationReply, OutboxEntry, RequestRow,
        SyncConflict,
    },
    manual::ManualFields,
    model::{Capture, ImportOutcome, ImportReceipt, MANUAL_PENDING, MAX_CAPTURE_TEXT_BYTES},
    storage::Store,
};
use anyhow::{bail, ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

pub const MAX_EML_BYTES: u64 = 32 * 1024 * 1024;
const MAX_PARTS: usize = 200;
const MAX_DEPTH: usize = 8;
/// A metadata value of the record (the capture allows 64 KiB each).
const MAX_META_BYTES: usize = 4000;

/// One file carried by the message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MailAttachment {
    pub name: String,
    pub mime: String,
    pub data: Vec<u8>,
}

/// What a `.eml` says, decoded.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ParsedMail {
    pub subject: String,
    pub from: String,
    pub to: String,
    pub cc: String,
    /// The Date header as written.
    pub date_raw: String,
    /// The Date header as `AAAA-MM-DD`, when it parses.
    pub date: String,
    pub message_id: String,
    /// Plain text of the message (text parts in order; HTML stripped when
    /// there is no plain rendering).
    pub body: String,
    pub attachments: Vec<MailAttachment>,
    /// What could not be read or was left out.
    pub notes: Vec<String>,
    /// The digest of the whole message (see [`mime_digest`]).
    pub mime_digest: String,
}

struct Part<'a> {
    headers: Vec<(String, String)>,
    body: &'a [u8],
}

fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

/// Splits headers (unfolded) from the body at the first blank line.
fn split_part(bytes: &[u8]) -> Part<'_> {
    let mut headers = Vec::new();
    let mut position = 0usize;
    let mut current: Option<(String, String)> = None;
    while position < bytes.len() {
        let end = bytes[position..]
            .iter()
            .position(|&b| b == b'\n')
            .map(|i| position + i)
            .unwrap_or(bytes.len());
        let line = &bytes[position..end];
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let next = (end + 1).min(bytes.len());
        if line.is_empty() {
            position = next;
            break;
        }
        let text = String::from_utf8_lossy(line).into_owned();
        if text.starts_with(' ') || text.starts_with('\t') {
            if let Some((_, value)) = current.as_mut() {
                value.push(' ');
                value.push_str(text.trim());
            }
        } else {
            if let Some(done) = current.take() {
                headers.push(done);
            }
            if let Some((name, value)) = text.split_once(':') {
                current = Some((name.trim().to_owned(), value.trim().to_owned()));
            }
        }
        position = next;
        if end >= bytes.len() {
            break;
        }
    }
    if let Some(done) = current.take() {
        headers.push(done);
    }
    Part {
        headers,
        body: &bytes[position.min(bytes.len())..],
    }
}

/// `type/subtype` and its parameters (lower-cased names). Quoted values
/// may contain `;`. RFC 2231 continuations (`name*0*=…; name*1*=…`) are
/// joined under `name*` (or `name` when none of the pieces is encoded).
fn parse_content_type(value: &str) -> (String, BTreeMap<String, String>) {
    let mut fields: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    for c in value.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                current.push(c);
            }
            ';' if !quoted => fields.push(std::mem::take(&mut current)),
            _ => current.push(c),
        }
    }
    fields.push(current);
    let mime = fields
        .first()
        .map(|m| m.trim().to_ascii_lowercase())
        .unwrap_or_default();
    let mut params: BTreeMap<String, String> = BTreeMap::new();
    // (name, index, encoded, value) for split parameters.
    let mut pieces: Vec<(String, usize, bool, String)> = Vec::new();
    for field in fields.iter().skip(1) {
        let Some((name, raw)) = field.split_once('=') else {
            continue;
        };
        let name = name.trim().to_ascii_lowercase();
        let raw = raw.trim();
        let value = raw
            .strip_prefix('"')
            .and_then(|v| v.strip_suffix('"'))
            .unwrap_or(raw)
            .to_owned();
        let encoded = name.ends_with('*');
        let base = name.trim_end_matches('*');
        match base.rsplit_once('*') {
            Some((stem, index)) if index.bytes().all(|b| b.is_ascii_digit()) => {
                pieces.push((stem.to_owned(), index.parse().unwrap_or(0), encoded, value));
            }
            _ => {
                params.insert(name, value);
            }
        }
    }
    pieces.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
    let mut joined: BTreeMap<String, (bool, String)> = BTreeMap::new();
    for (stem, _, encoded, value) in pieces {
        let entry = joined.entry(stem).or_insert((false, String::new()));
        // Unencoded pieces of an encoded parameter are literal: percent
        // signs in them are escaped so the final decoding leaves them.
        if encoded {
            entry.0 = true;
            entry.1.push_str(&value);
        } else {
            entry.1.push_str(&value.replace('%', "%25"));
        }
    }
    for (stem, (encoded, value)) in joined {
        if encoded {
            params.entry(format!("{stem}*")).or_insert(value);
        } else {
            params
                .entry(stem)
                .or_insert_with(|| value.replace("%25", "%"));
        }
    }
    (mime, params)
}

/// A parameter that may come RFC 2231-encoded (`name*=utf-8''...`) or as
/// an RFC 2047 encoded word.
fn param(params: &BTreeMap<String, String>, name: &str) -> Option<String> {
    if let Some(extended) = params.get(&format!("{name}*")) {
        let mut pieces = extended.splitn(3, '\'');
        let first = pieces.next().unwrap_or("");
        let (charset, encoded) = match (pieces.next(), pieces.next()) {
            (Some(_language), Some(rest)) => (first, rest),
            _ => ("utf-8", extended.as_str()),
        };
        let bytes = percent_decode(encoded.as_bytes());
        return Some(decode_charset(&bytes, charset));
    }
    params.get(name).map(|v| decode_encoded_words(v))
}

fn percent_decode(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && bytes[index + 1].is_ascii_hexdigit()
            && bytes[index + 2].is_ascii_hexdigit()
        {
            let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).unwrap_or("00");
            out.push(u8::from_str_radix(hex, 16).unwrap_or(b'?'));
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    out
}

/// Text in `charset` as a String. Unknown charsets are read as UTF-8.
fn decode_charset(bytes: &[u8], charset: &str) -> String {
    let charset = charset.trim().to_ascii_lowercase();
    match charset.as_str() {
        "iso-8859-1" | "latin1" | "iso8859-1" | "windows-1252" | "cp1252" | "iso-8859-15"
        | "us-ascii" | "ascii" => bytes
            .iter()
            .map(|&b| crate::extraction::windows_1252(b))
            .collect(),
        "utf-16" | "utf-16le" | "utf-16be" => {
            let (little, body) = if let Some(body) = bytes.strip_prefix(b"\xFF\xFE") {
                (true, body)
            } else if let Some(body) = bytes.strip_prefix(b"\xFE\xFF") {
                (false, body)
            } else {
                (charset != "utf-16be", bytes)
            };
            let units: Vec<u16> = body
                .as_chunks::<2>()
                .0
                .iter()
                .map(|p| {
                    if little {
                        u16::from_le_bytes(*p)
                    } else {
                        u16::from_be_bytes(*p)
                    }
                })
                .collect();
            String::from_utf16_lossy(&units)
        }
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

fn decode_base64(bytes: &[u8]) -> Vec<u8> {
    use base64::Engine;
    let compact: Vec<u8> = bytes
        .iter()
        .copied()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    let trimmed: Vec<u8> = compact.iter().copied().take_while(|&b| b != b'=').collect();
    base64::engine::general_purpose::STANDARD
        .decode(&compact)
        .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(&trimmed))
        .unwrap_or_default()
}

fn decode_quoted_printable(bytes: &[u8], header_mode: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'=' => {
                // Soft line break: "=" then optional blanks, then CRLF or LF.
                let mut look = index + 1;
                while look < bytes.len() && (bytes[look] == b' ' || bytes[look] == b'\t') {
                    look += 1;
                }
                if look >= bytes.len() {
                    index = look;
                    continue;
                }
                if bytes[look] == b'\r' || bytes[look] == b'\n' {
                    if bytes[look] == b'\r' && look + 1 < bytes.len() && bytes[look + 1] == b'\n' {
                        look += 1;
                    }
                    index = look + 1;
                    continue;
                }
                if index + 2 < bytes.len()
                    && bytes[index + 1].is_ascii_hexdigit()
                    && bytes[index + 2].is_ascii_hexdigit()
                {
                    let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).unwrap_or("3F");
                    out.push(u8::from_str_radix(hex, 16).unwrap_or(b'?'));
                    index += 3;
                    continue;
                }
                out.push(b'=');
                index += 1;
            }
            b'_' if header_mode => {
                out.push(b' ');
                index += 1;
            }
            byte => {
                out.push(byte);
                index += 1;
            }
        }
    }
    out
}

/// RFC 2047: `=?charset?B?...?=` and `=?charset?Q?...?=` inside a header.
/// Adjacent words of the same charset are decoded together, since some
/// encoders split one multibyte character across two words.
fn decode_encoded_words(value: &str) -> String {
    let mut out = String::new();
    let mut rest = value;
    let mut pending: Option<(String, Vec<u8>)> = None; // (charset, bytes)
    let flush = |pending: &mut Option<(String, Vec<u8>)>, out: &mut String| {
        if let Some((charset, bytes)) = pending.take() {
            out.push_str(&decode_charset(&bytes, &charset));
        }
    };
    while let Some(start) = rest.find("=?") {
        let literal = &rest[..start];
        // Whitespace between two encoded words is not text.
        if !(pending.is_some() && literal.trim().is_empty()) {
            flush(&mut pending, &mut out);
            out.push_str(literal);
        }
        let after = &rest[start + 2..];
        let parsed = after.find('?').and_then(|charset_end| {
            let charset = &after[..charset_end];
            let tail = &after[charset_end + 1..];
            let encoding_end = tail.find('?')?;
            let encoding = &tail[..encoding_end];
            let tail = &tail[encoding_end + 1..];
            let text_end = tail.find("?=")?;
            Some((charset, encoding, &tail[..text_end], &tail[text_end + 2..]))
        });
        let Some((charset, encoding, encoded, remainder)) = parsed else {
            flush(&mut pending, &mut out);
            out.push_str(&rest[start..]);
            return out;
        };
        let bytes = match encoding.to_ascii_uppercase().as_str() {
            "B" => decode_base64(encoded.as_bytes()),
            "Q" => decode_quoted_printable(encoded.as_bytes(), true),
            _ => encoded.as_bytes().to_vec(),
        };
        let charset = charset.trim().to_ascii_lowercase();
        match pending.as_mut() {
            Some((current, buffer)) if *current == charset => buffer.extend_from_slice(&bytes),
            _ => {
                flush(&mut pending, &mut out);
                pending = Some((charset, bytes));
            }
        }
        rest = remainder;
    }
    flush(&mut pending, &mut out);
    out.push_str(rest);
    out
}

/// The bytes of a part after its transfer encoding.
fn decode_body(part: &Part<'_>) -> Vec<u8> {
    let encoding = header(&part.headers, "Content-Transfer-Encoding")
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    match encoding.as_str() {
        "base64" => decode_base64(part.body),
        "quoted-printable" => decode_quoted_printable(part.body, false),
        _ => part.body.to_vec(),
    }
}

/// Latin-1 named entities (what Portuguese HTML mail actually uses).
fn named_entity(name: &str) -> Option<char> {
    Some(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => ' ',
        "aacute" => 'á',
        "agrave" => 'à',
        "atilde" => 'ã',
        "acirc" => 'â',
        "auml" => 'ä',
        "eacute" => 'é',
        "egrave" => 'è',
        "ecirc" => 'ê',
        "iacute" => 'í',
        "icirc" => 'î',
        "oacute" => 'ó',
        "ograve" => 'ò',
        "otilde" => 'õ',
        "ocirc" => 'ô',
        "ouml" => 'ö',
        "uacute" => 'ú',
        "ucirc" => 'û',
        "uuml" => 'ü',
        "ccedil" => 'ç',
        "ntilde" => 'ñ',
        "Aacute" => 'Á',
        "Agrave" => 'À',
        "Atilde" => 'Ã',
        "Acirc" => 'Â',
        "Eacute" => 'É',
        "Ecirc" => 'Ê',
        "Iacute" => 'Í',
        "Oacute" => 'Ó',
        "Otilde" => 'Õ',
        "Ocirc" => 'Ô',
        "Uacute" => 'Ú',
        "Ccedil" => 'Ç',
        "ordm" => 'º',
        "ordf" => 'ª',
        "sect" => '§',
        "deg" => '°',
        "ndash" => '–',
        "mdash" => '—',
        "lsquo" => '‘',
        "rsquo" => '’',
        "ldquo" => '“',
        "rdquo" => '”',
        "hellip" => '…',
        "laquo" => '«',
        "raquo" => '»',
        "copy" => '©',
        "reg" => '®',
        "euro" => '€',
        "bull" => '•',
        _ => return None,
    })
}

fn push_entities(out: &mut String, text: &str) {
    let mut rest = text;
    while let Some(start) = rest.find('&') {
        out.push_str(&rest[..start]);
        // An entity is short: look no further than a dozen bytes.
        let mut window_end = (start + 12).min(rest.len());
        while !rest.is_char_boundary(window_end) {
            window_end -= 1;
        }
        let Some(end) = rest[start..window_end].find(';') else {
            out.push('&');
            rest = &rest[start + 1..];
            continue;
        };
        let entity = &rest[start + 1..start + end];
        let decoded = named_entity(entity).or_else(|| {
            entity
                .strip_prefix('#')
                .and_then(|n| {
                    if let Some(hex) = n.strip_prefix('x').or(n.strip_prefix('X')) {
                        u32::from_str_radix(hex, 16).ok()
                    } else {
                        n.parse().ok()
                    }
                })
                .and_then(char::from_u32)
        });
        match decoded {
            Some(c) => out.push(c),
            None => out.push_str(&rest[start..start + end + 1]),
        }
        rest = &rest[start + end + 1..];
    }
    out.push_str(rest);
}

/// HTML as plain text: block elements become line breaks, tags vanish,
/// entities are decoded, scripts, styles and the head are dropped.
pub fn html_to_text(html: &str) -> String {
    let mut out = String::new();
    let mut rest = html;
    let mut skip_until: Option<&'static str> = None;
    while let Some(start) = rest.find('<') {
        if skip_until.is_none() {
            push_entities(&mut out, &rest[..start]);
        }
        let Some(end) = rest[start..].find('>') else {
            break;
        };
        let tag = &rest[start + 1..start + end];
        let name = tag
            .trim_start_matches('/')
            .split(|c: char| c.is_whitespace() || c == '/')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        let closing = tag.starts_with('/');
        if let Some(waiting) = skip_until {
            if closing && name == waiting {
                skip_until = None;
            }
        } else {
            match name.as_str() {
                "script" if !closing => skip_until = Some("script"),
                "style" if !closing => skip_until = Some("style"),
                "head" if !closing => skip_until = Some("head"),
                "br" => out.push('\n'),
                "p" | "div" | "li" => out.push('\n'),
                "tr" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "blockquote" | "table" | "ul"
                | "ol"
                    if closing =>
                {
                    out.push('\n')
                }
                "td" | "th" if closing => out.push('\t'),
                _ => {}
            }
        }
        rest = &rest[start + end + 1..];
    }
    if skip_until.is_none() {
        push_entities(&mut out, rest);
    }
    // Collapse the whitespace HTML ignores, keep paragraph breaks.
    let mut tidy = String::with_capacity(out.len());
    let mut blank = 0;
    for line in out.lines() {
        let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
        if line.is_empty() {
            blank += 1;
            if blank > 1 {
                continue;
            }
        } else {
            blank = 0;
        }
        tidy.push_str(&line);
        tidy.push('\n');
    }
    tidy.trim().to_owned()
}

/// The sections of a multipart body: the bytes between boundary lines,
/// which are `--boundary` at the start of a line. Nothing is re-encoded,
/// so 8-bit and binary children keep their bytes.
fn multipart_sections<'a>(body: &'a [u8], boundary: &str) -> Vec<&'a [u8]> {
    let marker = format!("--{boundary}");
    let marker = marker.as_bytes();
    let mut sections = Vec::new();
    let mut open: Option<usize> = None; // start of the current section
    let mut position = 0usize;
    while position <= body.len() {
        let line_end = body[position..]
            .iter()
            .position(|&b| b == b'\n')
            .map(|i| position + i)
            .unwrap_or(body.len());
        let line = &body[position..line_end];
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if line.starts_with(marker) {
            let after = &line[marker.len()..];
            let is_end = after.starts_with(b"--");
            if let Some(start) = open.take() {
                // The CRLF before the boundary belongs to the boundary.
                let mut end = position;
                if end > start && body[end - 1] == b'\n' {
                    end -= 1;
                    if end > start && body[end - 1] == b'\r' {
                        end -= 1;
                    }
                }
                sections.push(&body[start..end]);
                if sections.len() > MAX_PARTS {
                    break;
                }
            }
            if is_end {
                break;
            }
            open = Some((line_end + 1).min(body.len()));
        }
        if line_end >= body.len() {
            break;
        }
        position = line_end + 1;
    }
    sections
}

/// Decodes a `.eml`.
pub fn parse(bytes: &[u8]) -> Result<ParsedMail> {
    ensure!(
        bytes.len() as u64 <= MAX_EML_BYTES,
        "O arquivo .eml passa de {} MB.",
        MAX_EML_BYTES / (1024 * 1024)
    );
    let root = split_part(bytes);
    ensure!(
        header(&root.headers, "From").is_some()
            || header(&root.headers, "Subject").is_some()
            || header(&root.headers, "Date").is_some(),
        "O arquivo não parece um e-mail (.eml): não tem remetente, assunto nem data."
    );
    let text_header = |name: &str| {
        clean_header(
            &header(&root.headers, name)
                .map(decode_encoded_words)
                .unwrap_or_default(),
        )
    };
    let mut parsed = ParsedMail {
        subject: text_header("Subject"),
        from: text_header("From"),
        to: text_header("To"),
        cc: text_header("Cc"),
        date_raw: text_header("Date"),
        message_id: header(&root.headers, "Message-ID")
            .unwrap_or("")
            .trim()
            .trim_matches(|c| c == '<' || c == '>')
            .chars()
            .filter(|c| !c.is_control())
            .take(500)
            .collect(),
        // Before anything is chosen or cut.
        mime_digest: mime_digest(&root),
        ..Default::default()
    };
    if let Ok(date) = chrono::DateTime::parse_from_rfc2822(&parsed.date_raw) {
        parsed.date = date.format("%Y-%m-%d").to_string();
    }
    let mut texts: Vec<(String, String)> = Vec::new(); // (mime, text)
    let mut count = 0usize;
    walk(&root, 0, &mut count, &mut texts, &mut parsed)?;
    // Every text part of the message, in order; an alternative already
    // chose its best rendering.
    let mut body = String::new();
    for (mime, text) in &texts {
        let piece = if mime == "text/html" {
            html_to_text(text)
        } else {
            text.replace("\r\n", "\n")
        };
        let piece = piece.trim();
        if piece.is_empty() {
            continue;
        }
        if !body.is_empty() {
            body.push_str("\n\n");
        }
        body.push_str(piece);
    }
    parsed.body = body;
    if parsed.body.is_empty() && parsed.attachments.is_empty() {
        parsed
            .notes
            .push("A mensagem não tem texto legível nem anexos.".into());
    }
    Ok(parsed)
}

/// The digest of what the message is: the headers that tell it apart (not
/// those of the transport) and every leaf part with its type and its decoded
/// bytes, each field with its length. The same for a `.eml` and the mailbox:
/// the CR of line ends does not count in texts nor in parts sent as they are.
fn mime_digest(root: &Part<'_>) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"ponte-mail-mime:");
    for name in ["From", "To", "Cc", "Date", "Subject", "Message-ID"] {
        for (_, value) in root
            .headers
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case(name))
        {
            frame(&mut hasher, name.as_bytes());
            frame(&mut hasher, value.as_bytes());
        }
    }
    digest_leaves(root, 0, &mut 0, &mut hasher);
    format!("{:x}", hasher.finalize())
}

fn frame(hasher: &mut Sha256, bytes: &[u8]) {
    hasher.update((bytes.len() as u64).to_le_bytes());
    hasher.update(bytes);
}

/// The leaves of the tree, within the limits [`walk`] refuses beyond.
fn digest_leaves(part: &Part<'_>, depth: usize, count: &mut usize, hasher: &mut Sha256) {
    *count += 1;
    if *count > MAX_PARTS || depth > MAX_DEPTH {
        return;
    }
    let (mime, params) = parse_content_type(
        header(&part.headers, "Content-Type").unwrap_or("text/plain; charset=us-ascii"),
    );
    if mime.starts_with("multipart/") {
        let sections = params
            .get("boundary")
            .filter(|b| !b.is_empty())
            .map(|b| multipart_sections(part.body, b))
            .unwrap_or_default();
        if !sections.is_empty() {
            for section in sections {
                digest_leaves(&split_part(section), depth + 1, count, hasher);
            }
            return;
        }
    }
    let base64 = header(&part.headers, "Content-Transfer-Encoding")
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("base64"));
    let mut data = decode_body(part);
    // What cannot be decoded still tells two messages apart.
    let raw = data.is_empty();
    if raw {
        data = part.body.to_vec();
    }
    if raw || !base64 || mime.starts_with("text/") {
        data.retain(|byte| *byte != b'\r');
    }
    frame(hasher, mime.as_bytes());
    frame(hasher, &data);
}

/// The digests a file of a message is known by: of its bytes and, when it may
/// be a text, of the same with either line end (the same message saved to a
/// file or fetched from the mailbox).
pub(crate) fn file_digests(data: &[u8]) -> Vec<String> {
    let digest = |bytes: &[u8]| format!("{:x}", Sha256::digest(bytes));
    let mut out = vec![digest(data)];
    if !data.contains(&0) {
        let mut unix = data.to_vec();
        unix.retain(|byte| *byte != b'\r');
        let dos: Vec<u8> = unix
            .split(|byte| *byte == b'\n')
            .collect::<Vec<_>>()
            .join(&b"\r\n"[..]);
        out.push(digest(&unix));
        out.push(digest(&dos));
    }
    out
}

/// Header text as a single line without control characters.
fn clean_header(value: &str) -> String {
    value
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn walk(
    part: &Part<'_>,
    depth: usize,
    count: &mut usize,
    texts: &mut Vec<(String, String)>,
    parsed: &mut ParsedMail,
) -> Result<()> {
    *count += 1;
    ensure!(*count <= MAX_PARTS, "O e-mail tem partes demais.");
    ensure!(depth <= MAX_DEPTH, "O e-mail tem partes aninhadas demais.");
    let (mime, params) = parse_content_type(
        header(&part.headers, "Content-Type").unwrap_or("text/plain; charset=us-ascii"),
    );
    let (disposition, disposition_params) =
        parse_content_type(header(&part.headers, "Content-Disposition").unwrap_or(""));
    let filename = param(&disposition_params, "filename")
        .or_else(|| param(&params, "name"))
        .map(|n| clean_header(&n))
        .filter(|n| !n.is_empty());
    if mime.starts_with("multipart/") {
        let Some(boundary) = params.get("boundary").filter(|b| !b.is_empty()) else {
            parsed
                .notes
                .push("Uma parte multipart sem delimitador foi ignorada.".into());
            return Ok(());
        };
        let mut alternative_texts: Vec<(String, String)> = Vec::new();
        for section in multipart_sections(part.body, boundary) {
            let child = split_part(section);
            if mime == "multipart/alternative" {
                walk(&child, depth + 1, count, &mut alternative_texts, parsed)?;
            } else {
                walk(&child, depth + 1, count, texts, parsed)?;
            }
        }
        if mime == "multipart/alternative" {
            // One rendering of the same content: keep the best one only.
            if let Some(best) = alternative_texts
                .iter()
                .find(|(m, _)| m == "text/plain")
                .or_else(|| alternative_texts.first())
            {
                texts.push(best.clone());
            }
        }
        return Ok(());
    }
    let data = decode_body(part);
    let is_attachment =
        disposition == "attachment" || (filename.is_some() && !mime.starts_with("text/"));
    if is_attachment || mime == "message/rfc822" {
        let name = filename.unwrap_or_else(|| {
            let extension = match mime.as_str() {
                "message/rfc822" => "eml",
                "application/pdf" => "pdf",
                "image/png" => "png",
                "image/jpeg" => "jpg",
                "image/gif" => "gif",
                "text/plain" => "txt",
                "text/csv" => "csv",
                "application/msword" => "doc",
                "application/vnd.openxmlformats-officedocument.wordprocessingml.document" => "docx",
                "application/vnd.ms-excel" => "xls",
                "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" => "xlsx",
                _ => "bin",
            };
            format!("anexo-{}.{extension}", parsed.attachments.len() + 1)
        });
        if data.is_empty() {
            parsed
                .notes
                .push(format!("O anexo “{name}” veio vazio ou ilegível."));
            return Ok(());
        }
        parsed.attachments.push(MailAttachment { name, mime, data });
        return Ok(());
    }
    if mime == "text/plain" || mime == "text/html" {
        let charset = params
            .get("charset")
            .cloned()
            .unwrap_or_else(|| "utf-8".into());
        texts.push((mime, decode_charset(&data, &charset)));
        return Ok(());
    }
    // Inline images without a name, calendar invitations and the like.
    if !mime.is_empty() && !data.is_empty() {
        parsed.notes.push(format!(
            "Uma parte do tipo {mime} sem nome de arquivo foi deixada de fora."
        ));
    }
    Ok(())
}

/// A UUID that follows from the message: the same `.eml` imported twice
/// is the same request, so nothing is duplicated.
fn request_id_for(parsed: &ParsedMail, bytes: &[u8]) -> String {
    if parsed.message_id.is_empty() {
        let mut hasher = Sha256::new();
        hasher.update(bytes);
        return uuid_from_digest(hasher);
    }
    request_id_for_mime(&parsed.message_id, &parsed.mime_digest)
}

/// The request of a message with a Message-ID and the digest of its MIME.
fn request_id_for_mime(message_id: &str, mime_digest: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"ponte-mail-v2:");
    hasher.update(message_id.trim().as_bytes());
    hasher.update(b"\n");
    hasher.update(mime_digest.as_bytes());
    uuid_from_digest(hasher)
}

/// The request id a message with this Message-ID got up to 0.53, and the
/// key every record also answers to while no other holds it.
pub(crate) fn request_id_for_message_id(message_id: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"ponte-mail:");
    hasher.update(
        message_id
            .trim()
            .trim_matches(|c| c == '<' || c == '>')
            .as_bytes(),
    );
    uuid_from_digest(hasher)
}

/// The request id of a message that shares its Message-ID with a different
/// one already in the library: tied to the content, so importing it again
/// is still recognized.
fn request_id_for_content(message_id: &str, digest: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"ponte-mail-content:");
    hasher.update(message_id.trim().as_bytes());
    hasher.update(b"\n");
    hasher.update(digest.as_bytes());
    uuid_from_digest(hasher)
}

/// What a message says and carries: the record text and the content of
/// every attachment. Two messages with the same Message-ID are the same
/// message only when this matches (a Message-ID is not secret: anyone on
/// the thread has it).
fn content_digest(text: &str, attachments: &[MailAttachment]) -> String {
    let mut files: Vec<String> = attachments
        .iter()
        .map(|a| format!("{:x}", Sha256::digest(&a.data)))
        .collect();
    files.sort();
    let mut hasher = Sha256::new();
    hasher.update(b"ponte-mail-digest:");
    hasher.update(text.as_bytes());
    for file in files {
        hasher.update(b"\n");
        hasher.update(file.as_bytes());
    }
    format!("{:x}", hasher.finalize())
}

fn uuid_from_digest(hasher: Sha256) -> String {
    let digest = hasher.finalize();
    let mut raw = [0u8; 16];
    raw.copy_from_slice(&digest[..16]);
    // Version 8 (custom), RFC 4122 variant: a valid UUID string.
    raw[6] = (raw[6] & 0x0f) | 0x80;
    raw[8] = (raw[8] & 0x3f) | 0x80;
    uuid::Uuid::from_bytes(raw).to_string()
}

/// `text` cut at a character boundary so it has at most `max` bytes.
fn clip_bytes(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_owned();
    }
    let mut end = max;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_owned()
}

/// The record's text: a short header block, then the message.
fn record_text(parsed: &ParsedMail) -> (String, Option<String>) {
    let mut text = String::new();
    for (label, value) in [
        ("De", &parsed.from),
        ("Para", &parsed.to),
        ("Cc", &parsed.cc),
        ("Data", &parsed.date_raw),
        ("Assunto", &parsed.subject),
    ] {
        if !value.is_empty() {
            text.push_str(&format!("{label}: {value}\n"));
        }
    }
    if !parsed.attachments.is_empty() {
        let names: Vec<&str> = parsed.attachments.iter().map(|a| a.name.as_str()).collect();
        text.push_str(&format!("Anexos: {}\n", names.join("; ")));
    }
    text.push('\n');
    text.push_str(&parsed.body);
    if text.len() <= MAX_CAPTURE_TEXT_BYTES {
        return (text, None);
    }
    let mut clipped = clip_bytes(&text, MAX_CAPTURE_TEXT_BYTES - 64);
    clipped.push_str("\n[…texto cortado em 500 KiB…]");
    (
        clipped,
        Some("O texto da mensagem foi cortado em 500 KiB.".to_owned()),
    )
}

// ---------------------------------------------------------------------------
// Request, source and record (F5a)

/// The source of a record: the digest of the whole message.
pub(crate) const MIME_DIGEST: &str = "mail_mime_digest";
/// Kept as a record of its own, by choice: no old record is asked about
/// (see [`keep_apart`]).
const KEPT_APART: &str = "mail_apart";
/// What every question "Mesmo e-mail?" says, and how its card is known.
pub(crate) const SAME_MAIL_QUESTION: &str =
    "mesmo identificador de e-mail (Message-ID) e o mesmo texto";
/// How the description of a file that came with a message starts.
pub(crate) const MAIL_FILE: &str = "Anexo do e-mail (";
/// How a card says some files of the message are only in the original.
const NOT_KEPT: &str = "Não puderam ser guardados no aviso";
const CANDIDATE_CHANGED: &str =
    "O registro desta pergunta mudou desde que ela foi feita. Crie outro registro, ou descarte o aviso e importe o e-mail de novo.";
const CANDIDATE_GONE: &str = "O registro desta pergunta não pode ser reconhecido no acervo (foi excluído, ou ainda não chegou aqui). Sincronize e tente de novo, ou escolha criar outro registro.";

/// Marks an e-mail the person chose to keep as a record of its own.
pub(crate) fn keep_apart(capture: &mut Capture) {
    if is_mail(capture) {
        capture.metadata.insert(KEPT_APART.into(), "sim".into());
    }
}

/// Whether the creation `mutation` was answered with the record already there,
/// proved to be this message: what depends on it here follows that record.
pub(crate) fn joined_by(mutation: &IntranetMutation, reply: &MutationReply) -> bool {
    matches!(
        (mutation, reply),
        (IntranetMutation::ImportCapture { capture, .. }, MutationReply::Receipt(r))
            if r.duplicate && capture.metadata.contains_key(MIME_DIGEST)
    )
}

/// Whether a capture is the record of an e-mail message.
pub(crate) fn is_mail(capture: &Capture) -> bool {
    capture.is_manual()
        && capture.metadata.get("manual_kind").map(String::as_str) == Some("email")
        && ["mail_message_id", "mail_digest", MIME_DIGEST]
            .iter()
            .any(|key| capture.metadata.contains_key(*key))
}

fn normalized(request: &str) -> String {
    uuid::Uuid::parse_str(request)
        .map(|id| id.hyphenated().to_string())
        .unwrap_or_else(|_| request.to_owned())
}

fn message_id(capture: &Capture) -> Option<&str> {
    capture
        .metadata
        .get("mail_message_id")
        .map(String::as_str)
        .filter(|id| !id.is_empty())
}

fn v2_key(capture: &Capture) -> Option<String> {
    Some(request_id_for_mime(
        message_id(capture)?,
        capture.metadata.get(MIME_DIGEST)?,
    ))
}

/// The request keys of a message, the same wherever it is looked up: of its
/// MIME digest, of its Message-ID alone and of a second content of it (the
/// 0.53 keys). Without a Message-ID, its own request.
pub(crate) fn request_keys(capture: &Capture) -> Vec<String> {
    let Some(id) = message_id(capture) else {
        return vec![normalized(&capture.request_id)];
    };
    let mut keys: Vec<String> = v2_key(capture).into_iter().collect();
    keys.push(request_id_for_message_id(id));
    if let Some(digest) = capture.metadata.get("mail_digest") {
        keys.push(request_id_for_content(id, digest));
    }
    keys
}

/// Whether `request` is only an old key the version `made` also answers to:
/// it never proves that two copies hold the same record.
pub(crate) fn is_request_alias(request: &str, made: &Capture) -> bool {
    let request = normalized(request);
    is_mail(made)
        && made.metadata.contains_key(MIME_DIGEST)
        && request != normalized(&made.request_id)
        && request_keys(made).contains(&request)
}

/// The old rule (digest of shown text and files, or the text): enough to ask,
/// never to join.
fn old_rule_agrees(a: &Capture, b: &Capture) -> bool {
    match (a.metadata.get("mail_digest"), b.metadata.get("mail_digest")) {
        (Some(a), Some(b)) => a == b,
        _ => a.text.trim() == b.text.trim(),
    }
}

/// The record a request key leads to, with the version it made.
fn keyed_record(conn: &Connection, key: &str) -> Result<Option<(i64, i64, Capture)>> {
    let row: Option<(i64, i64, Vec<u8>)> = conn
        .query_row(
            "SELECT r.document_id,r.capture_id,c.payload FROM requests r JOIN captures c ON c.id=r.capture_id WHERE r.request_id=?1",
            [key],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    row.map(|(document, capture, blob)| {
        let stored = serde_json::from_slice(&crate::protection::unseal(&blob)?)?;
        Ok((document, capture, stored))
    })
    .transpose()
}

/// A record that may be the message, without proof.
pub(crate) struct Candidate {
    pub capture: i64,
    /// The request key it was found by.
    key: String,
    /// The moment its version was captured: it names that import on every
    /// computer.
    seen: String,
    /// The question, as the person reads it.
    pub reason: String,
}

pub(crate) enum Found {
    /// No record is this message: it is a record of its own.
    Nothing,
    /// Proved: the record there prevails.
    Same { document: i64, capture: i64 },
    /// Only the old rule says so: the person decides.
    Question(Candidate),
}

/// Looks `capture` up by all its keys. Two MIME digests decide by themselves;
/// without them on both sides there is no proof, only a question.
pub(crate) fn find_record(conn: &Connection, capture: &Capture) -> Result<Found> {
    if !is_mail(capture) {
        return Ok(Found::Nothing);
    }
    let own = normalized(&capture.request_id);
    let apart = capture.metadata.contains_key(KEPT_APART);
    let v2 = v2_key(capture);
    let others = if apart {
        v2.clone().into_iter().collect()
    } else {
        request_keys(capture)
    };
    let mut keys = vec![own.clone()];
    keys.extend(others.into_iter().filter(|key| *key != own));
    let mut question = None;
    for key in keys {
        let Some((document, version, stored)) = keyed_record(conn, &key)? else {
            continue;
        };
        if !is_mail(&stored) {
            continue;
        }
        let proven = match (
            capture.metadata.get(MIME_DIGEST),
            stored.metadata.get(MIME_DIGEST),
        ) {
            (Some(a), Some(b)) if a == b => true,
            (Some(_), Some(_)) => continue,
            // A key of this very digest on a record without one: the person
            // confirmed it.
            (Some(_), None) if v2.as_ref() == Some(&key) => true,
            // No Message-ID: the request is the digest of the bytes.
            _ if message_id(capture).is_none() && message_id(&stored).is_none() && key == own => {
                true
            }
            // Kept apart under a request of its own: only that very creation.
            _ if apart => {
                if key != own
                    || !stored.metadata.contains_key(KEPT_APART)
                    || !old_rule_agrees(capture, &stored)
                {
                    continue;
                }
                true
            }
            _ => false,
        };
        if proven {
            return Ok(Found::Same {
                document,
                capture: version,
            });
        }
        if question.is_none() && old_rule_agrees(capture, &stored) {
            let number = Store::live_document_number(conn, document)?
                .unwrap_or_else(|| stored.document_number.clone());
            let older = if stored.metadata.contains_key(MIME_DIGEST) {
                ". Esta importação foi feita por uma versão anterior do Ponte"
            } else {
                ", importado por uma versão anterior do Ponte"
            };
            question = Some(Candidate {
                capture: version,
                key,
                seen: stored.captured_at.clone(),
                reason: format!(
                    "Já existe no acervo o registro {number}, com o {SAME_MAIL_QUESTION}{older}. Não dá para confirmar que é a mesma mensagem."
                ),
            });
        }
    }
    Ok(question.map_or(Found::Nothing, Found::Question))
}

/// A record created with a MIME digest also answers to the old keys nobody
/// holds, written in the transaction of every replay of its creation.
pub(crate) fn register_aliases(
    conn: &Connection,
    capture: &Capture,
    document: i64,
    version: i64,
) -> Result<()> {
    if is_mail(capture) && capture.metadata.contains_key(MIME_DIGEST) {
        add_keys(conn, request_keys(capture), document, version)?;
    }
    Ok(())
}

fn add_keys(conn: &Connection, keys: Vec<String>, document: i64, version: i64) -> Result<usize> {
    let mut added = 0;
    for key in keys {
        added += conn.execute(
            "INSERT OR IGNORE INTO requests(request_id,document_id,capture_id) VALUES(?1,?2,?3)",
            params![key, document, version],
        )?;
    }
    Ok(added)
}

/// A file of a message, kept in the card of its question.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MailFile {
    pub name: String,
    pub description: String,
    pub data_base64: String,
}

/// What the card "Mesmo e-mail?" keeps besides the envelope.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct MailQuestion {
    /// The candidate asked about (see [`Candidate::seen`]); empty when this
    /// library did not know it.
    #[serde(default)]
    pub seen: String,
    #[serde(default)]
    pub files: Vec<MailFile>,
    /// Digests of the files of the message an earlier choice already left on
    /// the record (the card keeps only those that did not fit).
    #[serde(default)]
    pub on_record: Vec<String>,
}

/// The envelope of a card that asks whether it is the same e-mail.
pub(crate) fn question_of(card: &SyncConflict) -> Option<&Capture> {
    match &card.mutation {
        IntranetMutation::ImportCapture { capture, .. }
            if card.reason.contains(SAME_MAIL_QUESTION) =>
        {
            Some(capture)
        }
        _ => None,
    }
}

/// A queued creation became a question, or a queued confirmation was refused
/// (its card then asks again): the files queued after it for it go into the
/// card. Answers the uids of those changes, then done with.
///
/// A confirmation takes only the files of the record it confirmed, which
/// `holder` has under its key; the queue numbers it as `rows` say (`None`: as
/// `holder` does). Those the record already had go into the card too.
pub(crate) fn gather_files<'a>(
    conn: &Connection,
    card: &mut SyncConflict,
    made: &IntranetMutation,
    created: &[crate::idmap::CreatedId],
    later: impl Iterator<Item = (&'a str, &'a IntranetMutation)>,
    (holder, rows): (&Store, Option<&[RequestRow]>),
) -> Result<BTreeSet<String>> {
    let mut taken = BTreeSet::new();
    // A confirmation: the contents of its files, and its record in `holder`
    // and in the numbers of the queue.
    let mut confirmed = None;
    if let IntranetMutation::ConfirmSameMail {
        capture,
        record,
        files,
        ..
    } = &card.mutation
    {
        let held = keyed_record(&holder.conn, record)?.map(|(document, ..)| document);
        let numbered = match rows {
            Some(rows) => rows
                .iter()
                .find(|r| r.request_id == *record)
                .map(|r| r.document_id),
            None => held,
        };
        confirmed = Some((files.clone(), held, numbered));
        card.reason = format!(
            "A confirmação de que um e-mail importado é o registro com o {SAME_MAIL_QUESTION} não pôde ser aplicada: {}",
            card.reason
        );
        card.mutation = IntranetMutation::ImportCapture {
            capture: capture.clone(),
            claim: None,
        };
        card.unresolved = false;
    }
    let Some(capture) = question_of(card) else {
        return Ok(taken);
    };
    let record = crate::renumber::creation_document(made, created);
    let mut files = Vec::new();
    for (uid, mutation) in later {
        let IntranetMutation::AddAttachment {
            owner_kind,
            owner_id,
            name,
            description,
            data_base64,
        } = mutation
        else {
            continue;
        };
        if owner_kind != "document" || !description.starts_with(MAIL_FILE) {
            continue;
        }
        // Never a file of another record, whatever its bytes: one whose
        // record cannot be told stays where it is.
        let its = match &confirmed {
            Some((wanted, _, numbered)) => {
                *numbered == Some(*owner_id)
                    && wanted.contains(&format!(
                        "{:x}",
                        Sha256::digest(STANDARD.decode(data_base64.trim())?)
                    ))
            }
            None => record == Some(*owner_id),
        };
        if its {
            files.push(MailFile {
                name: name.clone(),
                description: description.clone(),
                data_base64: data_base64.clone(),
            });
            taken.insert(uid.to_owned());
        }
    }
    if let Some((wanted, Some(document), _)) = confirmed {
        let mut got = Vec::new();
        for file in &files {
            got.extend(file_digests(&STANDARD.decode(file.data_base64.trim())?));
        }
        let owner = Owner::Document(document);
        for (id, _) in crate::attachments::contents_including_trash(&holder.conn, owner)? {
            // A damaged one is left out rather than stopping the exchange.
            let Ok((meta, data)) = holder.attachment_bytes(id) else {
                continue;
            };
            let digests = file_digests(&data);
            if digests.iter().any(|d| wanted.contains(d)) && !got.contains(&digests[0]) {
                got.extend(digests);
                files.push(MailFile {
                    name: meta.name,
                    description: meta.description,
                    data_base64: STANDARD.encode(&data),
                });
            }
        }
    }
    card.mail = Some(asked(conn, capture, files)?);
    Ok(taken)
}

fn asked(conn: &Connection, capture: &Capture, files: Vec<MailFile>) -> Result<MailQuestion> {
    let seen = match find_record(conn, capture)? {
        Found::Question(candidate) => candidate.seen,
        _ => String::new(),
    };
    Ok(MailQuestion {
        seen,
        files,
        ..MailQuestion::default()
    })
}

fn file_description(attachment: &MailAttachment) -> String {
    clip_bytes(&format!("{MAIL_FILE}{})", attachment.mime), 200)
}

impl Store {
    /// "É a mesma": the record of the key `record` (in the version captured at
    /// `seen`) also answers to the keys of this message. `files` are the
    /// contents of the files the same choice adds. A client sends it only to a
    /// main computer that takes it now: an older one could not read it, and
    /// would hold the queue.
    pub(crate) fn confirm_same_mail(
        &mut self,
        capture: &Capture,
        record: &str,
        seen: &str,
        files: &[String],
    ) -> Result<()> {
        if let Some(cfg) = self.client_config()? {
            let waiting =
                !self.list_offline_outbox()?.is_empty() || crate::idmap::has_pending(&self.conn)?;
            let before = self.send_only;
            self.send_only |= cfg.mode == IntranetMode::Client;
            let sent = self.remote_mutate(
                &cfg,
                IntranetMutation::ConfirmSameMail {
                    capture: capture.clone(),
                    record: record.to_owned(),
                    seen: seen.to_owned(),
                    files: files.to_vec(),
                },
            );
            self.send_only = before;
            return match sent {
                Ok(_) => Ok(()),
                Err(error) if error.is::<crate::intranet::WouldQueue>() && waiting => bail!(
                    "Há alterações esperando para ir ao computador principal. Sincronize primeiro e escolha de novo; o aviso continua guardado."
                ),
                Err(error) if error.is::<crate::intranet::WouldQueue>() => bail!(
                    "Para confirmar, o computador principal precisa estar ao alcance e com o Ponte atualizado. O aviso continua guardado."
                ),
                Err(error) => Err(error),
            };
        }
        let actor = self.active_actor();
        let tx = crate::storage::write_tx(&self.conn)?;
        let (document, version, stored) =
            keyed_record(&tx, &normalized(record))?.context(CANDIDATE_GONE)?;
        // Two digests that differ are never the same message.
        let differ = matches!(
            (stored.metadata.get(MIME_DIGEST), capture.metadata.get(MIME_DIGEST)),
            (Some(a), Some(b)) if a != b
        );
        ensure!(
            is_mail(&stored)
                && stored.captured_at == seen
                && old_rule_agrees(capture, &stored)
                && !differ,
            CANDIDATE_GONE
        );
        crate::trash::require_active_capture(&tx, version)?;
        let mut keys = vec![normalized(&capture.request_id)];
        keys.extend(request_keys(capture));
        let added = add_keys(&tx, keys, document, version)?;
        // The proof of the confirmation is its own key: never on another.
        if let Some(v2) = v2_key(capture) {
            ensure!(
                keyed_record(&tx, &v2)?.is_some_and(|(holder, ..)| holder == document),
                CANDIDATE_GONE
            );
        }
        if added > 0 {
            crate::intranet::record_mutation(
                &tx,
                &actor,
                "document",
                document,
                None,
                "import_capture",
                Some(document),
                &format!(
                    "Confirmou que um e-mail importado é o registro {}",
                    stored.document_number
                ),
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// The choice on a card "Mesmo e-mail?": the same (`Merge`), another
    /// record (`KeepLocal`) or discard (`KeepHost`). Repeating it after an
    /// interruption changes nothing more.
    pub(crate) fn resolve_mail_question(
        &mut self,
        card: &SyncConflict,
        resolution: ConflictResolution,
    ) -> Result<()> {
        let capture = question_of(card)
            .context("Este aviso não é de um e-mail.")?
            .clone();
        if resolution == ConflictResolution::KeepHost {
            return crate::intranet::retire_conflict(&self.conn, card.id);
        }
        let asked = card.mail.clone().unwrap_or_default();
        // Never another record than the one asked about.
        if resolution == ConflictResolution::Merge && !asked.seen.is_empty() {
            if let Found::Question(now) = find_record(&self.conn, &capture)? {
                ensure!(now.seen == asked.seen, CANDIDATE_CHANGED);
            }
        }
        let mut contents = Vec::new();
        for file in &asked.files {
            let data = STANDARD.decode(file.data_base64.trim())?;
            contents.push(format!("{:x}", Sha256::digest(data)));
        }
        // The card of a message whose files it could not all keep.
        let partial = card.reason.contains(NOT_KEPT);
        let apply = |store: &mut Store| -> Result<()> {
            let mut request = normalized(&capture.request_id);
            let record = if resolution == ConflictResolution::Merge {
                match find_record(&store.conn, &capture)? {
                    Found::Same { document, .. } => document,
                    Found::Question(c) => {
                        store.confirm_same_mail(&capture, &c.key, &c.seen, &contents)?;
                        keyed_record(&store.conn, &c.key)?
                            .context(CANDIDATE_GONE)?
                            .0
                    }
                    Found::Nothing => bail!(CANDIDATE_GONE),
                }
            } else {
                let mut apart = capture.clone();
                keep_apart(&mut apart);
                // An envelope of the old rules has no request of its own:
                // one that follows from the card.
                if !apart.metadata.contains_key(MIME_DIGEST) {
                    let mut hasher = Sha256::new();
                    hasher.update(b"ponte-mail-apart:");
                    hasher.update(capture.request_id.as_bytes());
                    hasher.update(card.mutation_uid.as_bytes());
                    apart.request_id = uuid_from_digest(hasher);
                }
                request = normalized(&apart.request_id);
                store.import_capture(&apart)?.document_id
            };
            // Each file the record never had, the Lixeira included, and none
            // deleted for good from the record asked about. Those it has no
            // room for stay in the card.
            let owner = Owner::Document(record);
            let had = if resolution == ConflictResolution::Merge {
                crate::storage::mail_receipt_files(&store.conn, &request, record)?
            } else {
                Default::default()
            };
            let mut left = Vec::new();
            let mut on_record = asked.on_record.clone();
            for file in &asked.files {
                let data = STANDARD.decode(file.data_base64.trim())?;
                let present = crate::attachments::hashes_including_trash(&store.conn, owner)?;
                let digest = format!("{:x}", Sha256::digest(&data));
                if !file_digests(&data)
                    .iter()
                    .any(|d| present.contains(d) || had.contains(d))
                {
                    match store.add_attachment(owner, &file.name, &file.description, &data) {
                        Err(error) if crate::attachments::is_owner_full(&error) => {
                            left.push(file.clone());
                            continue;
                        }
                        added => {
                            added?;
                        }
                    }
                }
                on_record.push(digest);
            }
            if left.is_empty() {
                // The record has every file of the message now (F5b).
                if !partial && store.nothing_waits()? {
                    on_record.extend(had);
                    crate::storage::write_mail_receipt(&store.conn, &request, record, on_record)?;
                }
                return crate::intranet::retire_conflict(&store.conn, card.id);
            }
            let names: Vec<_> = left.iter().map(|f| f.name.as_str()).collect();
            let mut kept = card.clone();
            kept.reason = format!(
                "{} Não couberam no registro e continuam neste aviso: {}. Abra espaço no registro e escolha “É a mesma” de novo.",
                card.reason.split(" Não couberam").next().unwrap_or_default(),
                names.join(", ")
            );
            kept.mail = Some(MailQuestion {
                seen: asked.seen.clone(),
                files: left,
                on_record,
            });
            crate::intranet::rewrite_conflict(&store.conn, &kept)
        };
        // On a client each step is a request to the main computer.
        if self.load_intranet_config()?.mode == IntranetMode::Client {
            apply(self)
        } else {
            self.in_one_transaction(apply)
        }
    }

    /// Keeps the question of a message in a card, with its files; once while
    /// it waits. Answers what the person who imported is told.
    fn keep_mail_question(
        &mut self,
        capture: &Capture,
        reason: &str,
        parsed: &ParsedMail,
    ) -> Result<anyhow::Error> {
        if self.folder_role == crate::formatfloor::FolderRole::Phone {
            // The phone shows no cards: the message stays in the mailbox.
            return Ok(anyhow::anyhow!(
                "{reason} Nada foi gravado; importe este e-mail no computador para escolher."
            ));
        }
        let (kept, refused): (Vec<_>, Vec<_>) = parsed
            .attachments
            .iter()
            .map(|a| (sanitize_name(&a.name), a))
            .partition(|(name, a)| crate::attachments::validate_file(name, &a.data).is_ok());
        let mut reason = reason.to_owned();
        if !refused.is_empty() {
            let names: Vec<_> = refused.iter().map(|(name, _)| name.as_str()).collect();
            reason = format!(
                "{reason} {NOT_KEPT} (tipo ou tamanho não aceito) e continuam só no e-mail original: {}.",
                names.join(", ")
            );
        }
        let told = anyhow::anyhow!(
            "{reason} O e-mail e os demais anexos ficaram guardados em Conflitos de edição, para você escolher."
        );
        if self
            .list_sync_conflicts()?
            .iter()
            .any(|card| question_of(card).is_some_and(|c| c.request_id == capture.request_id))
        {
            return Ok(told);
        }
        let files = kept
            .into_iter()
            .map(|(name, a)| MailFile {
                name,
                description: file_description(a),
                data_base64: STANDARD.encode(&a.data),
            })
            .collect();
        let entry = OutboxEntry {
            id: 0,
            created_at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            actor: self.active_actor(),
            label: "E-mail importado".into(),
            mutation: IntranetMutation::ImportCapture {
                capture: capture.clone(),
                claim: None,
            },
            base: None,
            uid: uuid::Uuid::new_v4().simple().to_string(),
            created: Vec::new(),
            attempted: false,
            idents: Vec::new(),
            refs: None,
            leaves: None,
        };
        let mut card = crate::intranet::build_sync_conflict(
            &entry,
            &reason,
            None,
            crate::intranet::Named::Gone,
        );
        card.local_summary = format!("E-mail: {}", capture.title);
        card.host_summary = String::new();
        card.mail = Some(asked(&self.conn, capture, files)?);
        self.in_one_transaction(|store| crate::intranet::insert_conflict(&store.conn, &card))?;
        Ok(told)
    }
}

/// How a message reached the Ponte (kept in the record, read by people and
/// by the AI).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MailSource {
    /// A `.eml` file chosen by the person.
    File,
    /// Downloaded from one of the person's mailboxes (IMAP): the name they
    /// gave it and its address, kept so the record says where it arrived.
    Account { name: String, address: String },
}

impl MailSource {
    pub fn label(&self) -> &'static str {
        match self {
            MailSource::File => "arquivo .eml",
            MailSource::Account { .. } => "conta de e-mail (IMAP)",
        }
    }
}

/// Result of importing one `.eml`.
#[derive(Clone, Debug)]
pub struct MailImport {
    pub receipt: ImportReceipt,
    pub subject: String,
    /// True when the message was already in the library (same Message-ID
    /// and same content).
    pub already_imported: bool,
    /// True when another message with the same Message-ID but different
    /// content was there: this one became a record of its own.
    pub separate_record: bool,
    pub attachments_added: usize,
    /// Files that could not be attached, with the reason.
    pub attachments_skipped: Vec<String>,
    pub notes: Vec<String>,
}

impl Store {
    /// Imports a `.eml` file as a manual record "E-mail recebido" with its
    /// attachments. On a client computer the record and the attachments go
    /// to the main one like any import.
    pub fn import_eml(&mut self, path: &std::path::Path) -> Result<MailImport> {
        let size = std::fs::metadata(path)
            .with_context(|| format!("Não foi possível ler {}", path.display()))?
            .len();
        ensure!(
            size <= MAX_EML_BYTES,
            "O arquivo tem {} MB; o limite é {} MB.",
            size / (1024 * 1024),
            MAX_EML_BYTES / (1024 * 1024)
        );
        let bytes = std::fs::read(path)
            .with_context(|| format!("Não foi possível ler {}", path.display()))?;
        self.import_eml_bytes(&bytes)
    }

    pub fn import_eml_bytes(&mut self, bytes: &[u8]) -> Result<MailImport> {
        self.import_mail_bytes(bytes, &MailSource::File)
    }

    /// Imports one message, recording where it came from.
    pub fn import_mail_bytes(&mut self, bytes: &[u8], source: &MailSource) -> Result<MailImport> {
        let parsed = parse(bytes)?;
        let (text, clipped) = record_text(&parsed);
        let digest = content_digest(&text, &parsed.attachments);
        let title = if parsed.subject.chars().count() >= 3 {
            parsed.subject.clone()
        } else {
            format!(
                "E-mail de {}",
                if parsed.from.is_empty() {
                    "remetente não informado"
                } else {
                    parsed.from.as_str()
                }
            )
        };
        let fields = ManualFields {
            kind: "email".into(),
            title: clip_bytes(&title, 1000),
            origin: clip_bytes(&parsed.from, 1000),
            document_date: parsed.date.clone(),
            text: text.clone(),
        };
        fields.validate()?;
        let mut extra = BTreeMap::new();
        for (key, value) in [
            ("mail_from", &parsed.from),
            ("mail_to", &parsed.to),
            ("mail_cc", &parsed.cc),
            ("mail_message_id", &parsed.message_id),
            ("mail_date", &parsed.date_raw),
        ] {
            if !value.is_empty() {
                extra.insert(key.to_owned(), clip_bytes(value, MAX_META_BYTES));
            }
        }
        extra.insert("imported_from".to_owned(), source.label().to_owned());
        if let MailSource::Account { name, address } = source {
            if !address.trim().is_empty() {
                extra.insert(
                    "mail_account".to_owned(),
                    clip_bytes(address.trim(), MAX_META_BYTES),
                );
            }
            if !name.trim().is_empty() {
                extra.insert(
                    "mail_account_name".to_owned(),
                    clip_bytes(name.trim(), MAX_META_BYTES),
                );
            }
        }
        extra.insert("mail_digest".to_owned(), digest);
        extra.insert(MIME_DIGEST.to_owned(), parsed.mime_digest.clone());
        let actor = self.active_actor();
        let capture = fields.capture_with(
            MANUAL_PENDING,
            &actor,
            request_id_for(&parsed, bytes),
            extra,
        );
        // A question this library can already ask goes to no one else.
        if let Found::Question(candidate) = find_record(&self.conn, &capture)? {
            if crate::trash::require_active_capture(&self.conn, candidate.capture).is_ok() {
                return Err(self.keep_mail_question(&capture, &candidate.reason, &parsed)?);
            }
        }
        // The record, its files, the receipt of the import and, in the shared
        // folder, their queue entries are ONE transaction (F5b). Connected to
        // a main computer each of them is a request to it: importing again
        // completes what one cut short left out.
        let atomic = self
            .client_config()?
            .is_none_or(|cfg| cfg.mode == IntranetMode::SharedFolder);
        let stored = if atomic {
            self.in_one_transaction(|store| store.store_mail(&capture, &parsed, true))
        } else {
            self.store_mail(&capture, &parsed, false)
        };
        let stored = match stored {
            Ok(stored) => stored,
            // A question only the record there (here, or on the main
            // computer) can raise: nothing was written.
            Err(error) if error.to_string().contains(SAME_MAIL_QUESTION) => {
                return Err(self.keep_mail_question(&capture, &error.to_string(), &parsed)?);
            }
            Err(error) => return Err(error),
        };
        let mut notes = parsed.notes.clone();
        if let Some(note) = clipped {
            notes.push(note);
        }
        if stored.separate_record {
            notes.push(
                "Já havia no acervo outro e-mail com o mesmo identificador (Message-ID) e conteúdo diferente; este foi guardado como registro separado. Confira a origem.".to_owned(),
            );
        }
        if !stored.gone.is_empty() {
            notes.push(format!(
                "Anexos que este registro já teve e foram apagados de vez não voltaram: {}.",
                stored.gone.join(", ")
            ));
        }
        if !stored.proved {
            notes.push(
                "O registro já existente não pôde ser conferido neste computador; os anexos não foram acrescentados.".to_owned(),
            );
        }
        Ok(MailImport {
            already_imported: stored.receipt.effective_outcome() != ImportOutcome::Imported,
            receipt: stored.receipt,
            subject: fields.title,
            separate_record: stored.separate_record,
            attachments_added: stored.added,
            attachments_skipped: stored.skipped,
            notes,
        })
    }

    /// Writes the record of a message and each of its files the record lacks.
    /// With `atomic` (inside one transaction) only a file the library never
    /// takes is left out; any other failure undoes the whole message.
    fn store_mail(
        &mut self,
        capture: &Capture,
        parsed: &ParsedMail,
        atomic: bool,
    ) -> Result<StoredMail> {
        let receipt = self.import_capture(capture)?;
        #[cfg(any(test, feature = "test-support"))]
        if crate::idents::hooks::LOSE_MAIL_TX.with(|h| h.replace(false)) {
            self.conn.execute_batch("ROLLBACK")?;
        }
        let request = normalized(&capture.request_id);
        // Another record holds the Message-ID: this message is one of its
        // own.
        let separate_record = !parsed.message_id.is_empty()
            && keyed_record(&self.conn, &request_id_for_message_id(&parsed.message_id))?
                .is_some_and(|(holder, ..)| holder != receipt.document_id);
        // Only a record this import made, or one proved to be this message,
        // may take its files.
        let proved = receipt.effective_outcome() == ImportOutcome::Imported
            || keyed_record(&self.conn, &request)?
                .is_some_and(|(holder, ..)| holder == receipt.document_id);
        let owner = Owner::Document(receipt.document_id);
        // Files already there (by content) are skipped quietly, so a second
        // import completes what a first one could not attach.
        // Every file the record ever had counts, those in the Lixeira too: a
        // re-import completes what was never stored, never brings back
        // what the person threw away.
        let mut present =
            crate::attachments::hashes_including_trash(&self.conn, owner).unwrap_or_default();
        // What the receipt of the import says this record had, and is gone,
        // was deleted for good. A new record takes all.
        let had = crate::storage::mail_receipt_files(&self.conn, &request, receipt.document_id)?;
        let mut added = 0usize;
        let mut skipped = Vec::new();
        let mut gone = Vec::new();
        for attachment in parsed.attachments.iter().filter(|_| proved) {
            let digests = file_digests(&attachment.data);
            if digests.iter().any(|d| present.contains(d)) {
                continue;
            }
            if digests.iter().any(|d| had.contains(d)) {
                gone.push(attachment.name.clone());
                continue;
            }
            let name = sanitize_name(&attachment.name);
            let description = file_description(attachment);
            if let Err(error) = crate::attachments::validate_file(&name, &attachment.data) {
                skipped.push(format!("{}: {error}", attachment.name));
                continue;
            }
            let stored = self.add_mail_file(owner, &name, &description, &attachment.data);
            match stored {
                Ok(_) => {
                    added += 1;
                    present.extend(digests.into_iter().take(1));
                }
                Err(error)
                    if !atomic
                        || crate::attachments::is_owner_full(&error)
                        || crate::attachments::is_same_content(&error) =>
                {
                    skipped.push(format!("{}: {error}", attachment.name))
                }
                Err(error) => {
                    return Err(error.context(format!(
                        "O anexo “{}” não pôde ser guardado; nada deste e-mail foi gravado",
                        attachment.name
                    )))
                }
            }
        }
        // Never a receipt of a record that never had a file of the message.
        if proved && skipped.is_empty() && self.nothing_waits()? {
            // The database may have undone the transaction under a step that
            // swallowed the error: alone, the receipt would outlive it.
            ensure!(
                !atomic || !self.conn.is_autocommit(),
                "{}",
                crate::storage::TRANSACTION_LOST
            );
            let files = parsed
                .attachments
                .iter()
                .map(|a| format!("{:x}", Sha256::digest(&a.data)));
            let written = crate::storage::write_mail_receipt(
                &self.conn,
                &request,
                receipt.document_id,
                files,
            );
            if atomic {
                written?;
            }
        }
        Ok(StoredMail {
            receipt,
            separate_record,
            proved,
            added,
            skipped,
            gone,
        })
    }

    /// Whether no change of a computer connected to a main computer waits to
    /// be sent: only then is what it just attached known to be on the record.
    fn nothing_waits(&self) -> Result<bool> {
        Ok(self.load_intranet_config()?.mode != IntranetMode::Client
            || self.list_offline_outbox()?.is_empty())
    }

    fn add_mail_file(
        &mut self,
        owner: Owner,
        name: &str,
        description: &str,
        data: &[u8],
    ) -> Result<i64> {
        #[cfg(any(test, feature = "test-support"))]
        crate::idents::hooks::fail_mail_file()?;
        self.add_attachment(owner, name, description, data)
    }
}

/// What [`Store::store_mail`] left in the library.
struct StoredMail {
    receipt: ImportReceipt,
    separate_record: bool,
    /// The record is proved to be this message.
    proved: bool,
    added: usize,
    skipped: Vec<String>,
    /// Files the record had and the person deleted for good.
    gone: Vec<String>,
}

fn sanitize_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .filter(|c| {
            !c.is_control() && !matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
        })
        .collect();
    let cleaned = cleaned.trim();
    if cleaned.is_empty() {
        "anexo".to_owned()
    } else {
        cleaned
            .chars()
            .take(crate::attachments::MAX_NAME_CHARS)
            .collect()
    }
}

/// Text of a `.eml` for an example file: subject and body only (no
/// addresses, which an example never needs).
pub fn example_text(bytes: &[u8]) -> Result<String> {
    let parsed = parse(bytes)?;
    let mut text = String::new();
    if !parsed.subject.is_empty() {
        text.push_str(&format!("Assunto: {}\n\n", parsed.subject));
    }
    text.push_str(&parsed.body);
    Ok(text.trim().to_owned())
}

/// F5a of the 0.54 plan: request, source and record of an e-mail (tests only).
#[cfg(test)]
#[path = "f5a_tests.rs"]
mod f5a_tests;

/// F5b of the 0.54 plan: the receipt in the same commit (tests only).
#[cfg(test)]
#[path = "f5b_tests.rs"]
mod f5b_tests;

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "From: =?UTF-8?Q?Jo=C3=A3o_Silva?= <joao@exemplo.gov.br>\r\n\
To: gabinete@exemplo.gov.br\r\n\
Cc: =?ISO-8859-1?B?TWFyaWEgQ29uY2Vp5+Nv?= <maria@exemplo.gov.br>\r\n\
Subject: =?UTF-8?B?UGVkaWRvIGRlIG1hdGVyaWFsIGRlIGVzY3JpdMOzcmlv?=\r\n\
Date: Tue, 3 Nov 2026 14:05:00 -0300\r\n\
Message-ID: <abc123@exemplo.gov.br>\r\n\
MIME-Version: 1.0\r\n\
Content-Type: multipart/mixed; boundary=\"outer\"\r\n\
\r\n\
--outer\r\n\
Content-Type: multipart/alternative; boundary=\"inner\"\r\n\
\r\n\
--inner\r\n\
Content-Type: text/plain; charset=utf-8\r\n\
Content-Transfer-Encoding: quoted-printable\r\n\
\r\n\
Prezados,\r\n\
Solicito a reposi=C3=A7=C3=A3o de papel A4 para o setor.\r\n\
Linha longa que termina com quebra suave=\r\n\
=20continuada.\r\n\
--inner\r\n\
Content-Type: text/html; charset=utf-8\r\n\
\r\n\
<html><body><p>Prezados,</p><p>Solicito a reposi&ccedil;&atilde;o.</p></body></html>\r\n\
--inner--\r\n\
--outer\r\n\
Content-Type: application/pdf; name=\"oficio.pdf\"\r\n\
Content-Disposition: attachment; filename*=utf-8''of%C3%ADcio%2012.pdf\r\n\
Content-Transfer-Encoding: base64\r\n\
\r\n\
JVBERi0xLjQKJWFuZXhvIGRlIHRlc3RlCg==\r\n\
--outer\r\n\
Content-Type: image/png\r\n\
Content-ID: <logo>\r\n\
Content-Disposition: inline\r\n\
Content-Transfer-Encoding: base64\r\n\
\r\n\
iVBORw0KGgo=\r\n\
--outer--\r\n";

    #[test]
    fn headers_text_and_attachments_are_decoded() {
        let mail = parse(SAMPLE.as_bytes()).unwrap();
        assert_eq!(mail.subject, "Pedido de material de escritório");
        assert_eq!(mail.from, "João Silva <joao@exemplo.gov.br>");
        assert_eq!(mail.cc, "Maria Conceição <maria@exemplo.gov.br>");
        assert_eq!(mail.date, "2026-11-03");
        assert_eq!(mail.message_id, "abc123@exemplo.gov.br");
        assert_eq!(
            mail.body,
            "Prezados,\nSolicito a reposição de papel A4 para o setor.\nLinha longa que termina com quebra suave continuada."
        );
        assert_eq!(mail.attachments.len(), 1, "{:?}", mail.notes);
        assert_eq!(mail.attachments[0].name, "ofício 12.pdf");
        assert!(mail.attachments[0].data.starts_with(b"%PDF-1.4"));
        assert!(mail.notes.iter().any(|n| n.contains("image/png")));
    }

    #[test]
    fn html_only_messages_fall_back_to_stripped_text() {
        let bytes: &[u8] = b"From: a@b\r\nSubject: Oi\r\nContent-Type: text/html; charset=iso-8859-1\r\n\r\n<html><head><style>p{}</style></head><body><h1>T\xedtulo</h1><p>Um &amp; dois<br>tr\xeas &eacute; &ordm;</p><script>x()</script></body></html>";
        let mail = parse(bytes).unwrap();
        // Block elements separate paragraphs; a line break stays a line break.
        assert_eq!(mail.body, "Título\n\nUm & dois\ntrês é º");
        assert!(parse(b"isto nao e um e-mail").is_err());
        // A pathological run of ampersands is handled in linear time.
        let big = "&".repeat(200_000);
        let started = std::time::Instant::now();
        assert_eq!(html_to_text(&big).len(), 200_000);
        assert!(started.elapsed().as_secs() < 5);
    }

    #[test]
    fn eight_bit_parts_split_names_and_several_texts_survive() {
        // A Latin-1 8-bit text part inside multipart must keep its bytes,
        // a filename split RFC 2231-style is joined, a tab in the subject
        // does not block anything, and two text parts are both kept.
        let mut eml: Vec<u8> = Vec::new();
        eml.extend_from_slice(b"From: a@b\r\nSubject: Com\ttab =?UTF-8?Q?a=C3?= =?UTF-8?Q?=A7=C3=A3o?=\r\nContent-Type: multipart/mixed; boundary=\"b1\"\r\n\r\n");
        eml.extend_from_slice(b"--b1\r\nContent-Type: text/plain; charset=iso-8859-1\r\nContent-Transfer-Encoding: 8bit\r\n\r\nPrimeira parte com \xe7 e \xe3.\r\n");
        eml.extend_from_slice(b"--b1\r\nContent-Type: application/octet-stream\r\nContent-Disposition: attachment;\r\n filename*0*=utf-8''relat%C3%B3rio%20final;\r\n filename*1*=%20de%202026.txt\r\nContent-Transfer-Encoding: 8bit\r\n\r\nbytes \xff\xfe crus\r\n");
        eml.extend_from_slice(
            b"--b1\r\nContent-Type: text/plain\r\n\r\nSegunda parte.\r\n--b1--\r\n",
        );
        let mail = parse(&eml).unwrap();
        assert_eq!(mail.subject, "Com tab ação");
        assert_eq!(mail.body, "Primeira parte com ç e ã.\n\nSegunda parte.");
        assert_eq!(mail.attachments.len(), 1, "{:?}", mail.notes);
        assert_eq!(mail.attachments[0].name, "relatório final de 2026.txt");
        assert_eq!(mail.attachments[0].data, b"bytes \xff\xfe crus");
        // A nameless attachment gets a name with the right extension.
        let nameless = b"From: a@b\r\nContent-Type: multipart/mixed; boundary=x\r\n\r\n--x\r\nContent-Type: application/pdf\r\nContent-Disposition: attachment\r\n\r\n%PDF-1.4 x\r\n--x--\r\n";
        let mail = parse(nameless).unwrap();
        assert_eq!(mail.attachments[0].name, "anexo-1.pdf");
    }

    #[test]
    fn emails_numbered_as_manual_records_are_renumbered_once() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("acervo.sqlite3")).unwrap();
        // A plain manual record and an e-mail as 0.22–0.23 numbered it.
        let plain = crate::manual::ManualFields {
            kind: "ligacao".into(),
            title: "Ligação do gabinete".into(),
            origin: "Gabinete".into(),
            document_date: "2026-11-03".into(),
            text: "Pedido por telefone.".into(),
        };
        let plain = store.create_manual_document(&plain).unwrap();
        let mail = store.import_eml_bytes(SAMPLE.as_bytes()).unwrap();
        let id = mail.receipt.document_id;
        let year = chrono::Local::now().format("%Y").to_string();
        let old_number = format!("MANUAL-{year}/0002");
        {
            let detail = store.load_document(id).unwrap();
            let old = crate::storage::tests_support::renumber_for_test(
                &store,
                id,
                &detail.capture,
                &old_number,
            );
            assert!(old);
        }
        assert_eq!(
            store.load_document(id).unwrap().capture.document_number,
            old_number
        );
        // Another old e-mail, in the trash: left as it is, and no failure.
        let other = SAMPLE.replace("To: gabinete@", "To: outro@");
        let trashed_id = store
            .import_eml_bytes(other.as_bytes())
            .unwrap()
            .receipt
            .document_id;
        let trashed_capture = store.load_document(trashed_id).unwrap().capture;
        assert!(crate::storage::tests_support::renumber_for_test(
            &store,
            trashed_id,
            &trashed_capture,
            &format!("MANUAL-{year}/0003"),
        ));
        store
            .trash_item(crate::trash::Target {
                kind: crate::trash::Kind::Document,
                id: trashed_id,
            })
            .unwrap();
        // As such a library is when the update seeds it: no `EMAIL-` number
        // was ever given there.
        store
            .conn
            .execute(
                "DELETE FROM manual_number_high WHERE series LIKE 'EMAIL-%'",
                [],
            )
            .unwrap();
        assert_eq!(
            crate::storage::renumber_imported_emails(&mut store).unwrap(),
            1
        );
        let detail = store.load_document(id).unwrap();
        assert_eq!(detail.capture.document_number, format!("EMAIL-{year}/0001"));
        assert_eq!(
            detail.capture.source_url,
            format!("{}EMAIL-{year}/0001", crate::model::MANUAL_ORIGIN)
        );
        assert_eq!(
            store.list_attachments(Owner::Document(id)).unwrap().len(),
            1
        );
        // The plain one keeps its number; nothing runs twice.
        assert!(store
            .load_document(plain.document_id)
            .unwrap()
            .capture
            .document_number
            .starts_with("MANUAL-"));
        assert_eq!(
            crate::storage::renumber_imported_emails(&mut store).unwrap(),
            0
        );
        // Importing the same message again finds the renumbered record.
        let again = store.import_eml_bytes(SAMPLE.as_bytes()).unwrap();
        assert!(again.already_imported);
        assert_eq!(again.receipt.document_id, id);
    }

    #[test]
    fn a_message_from_the_mailbox_records_the_account() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("acervo.sqlite3")).unwrap();
        let source = MailSource::Account {
            name: "Gmail pessoal".into(),
            address: "pessoa@gmail.com".into(),
        };
        let done = store.import_mail_bytes(SAMPLE.as_bytes(), &source).unwrap();
        let metadata = store
            .load_document(done.receipt.document_id)
            .unwrap()
            .capture
            .metadata;
        assert_eq!(metadata["mail_account"], "pessoa@gmail.com");
        assert_eq!(metadata["mail_account_name"], "Gmail pessoal");
        assert_eq!(metadata["imported_from"], "conta de e-mail (IMAP)");
        // From a file there is no account, only the recipients.
        let other = SAMPLE.replace("To: gabinete@", "To: outro@");
        let file = store.import_eml_bytes(other.as_bytes()).unwrap();
        let metadata = store
            .load_document(file.receipt.document_id)
            .unwrap()
            .capture
            .metadata;
        assert!(!metadata.contains_key("mail_account"));
        assert_eq!(metadata["imported_from"], "arquivo .eml");
    }

    #[test]
    fn a_different_message_with_a_known_message_id_never_joins_the_record() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("acervo.sqlite3")).unwrap();
        let first = store.import_eml_bytes(SAMPLE.as_bytes()).unwrap();
        let original = Owner::Document(first.receipt.document_id);
        assert_eq!(store.list_attachments(original).unwrap().len(), 1);
        // Anyone on the thread knows the Message-ID; the content differs.
        let forged = SAMPLE.replace("To: gabinete@", "To: outro@");
        assert_ne!(forged, SAMPLE);
        let second = store.import_eml_bytes(forged.as_bytes()).unwrap();
        assert!(second.separate_record);
        assert!(!second.already_imported);
        assert_ne!(second.receipt.document_id, first.receipt.document_id);
        assert_eq!(store.list_attachments(original).unwrap().len(), 1);
        assert!(second.notes.iter().any(|n| n.contains("registro separado")));
        // That message again is recognized as itself.
        let third = store.import_eml_bytes(forged.as_bytes()).unwrap();
        assert!(third.already_imported && third.separate_record);
        assert_eq!(third.receipt.document_id, second.receipt.document_id);
        assert_eq!(third.attachments_added, 0);
        assert_eq!(store.list_documents("").unwrap().len(), 2);
    }

    #[test]
    fn an_eml_becomes_a_manual_record_with_attachments_once() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("acervo.sqlite3")).unwrap();
        let first = store.import_eml_bytes(SAMPLE.as_bytes()).unwrap();
        assert!(!first.already_imported);
        assert_eq!(
            first.attachments_added, 1,
            "{:?}",
            first.attachments_skipped
        );
        let detail = store.load_document(first.receipt.document_id).unwrap();
        assert!(detail.capture.is_manual());
        // E-mails have a numbering of their own.
        assert!(
            crate::model::is_email_number(&detail.capture.document_number),
            "{}",
            detail.capture.document_number
        );
        assert!(crate::model::valid_manual_number(
            &detail.capture.document_number
        ));
        assert_eq!(detail.capture.title, "Pedido de material de escritório");
        assert_eq!(detail.capture.metadata["manual_kind"], "email");
        assert_eq!(detail.capture.metadata["document_type"], "E-mail recebido");
        assert_eq!(detail.capture.metadata["document_date"], "2026-11-03");
        assert_eq!(
            detail.capture.metadata["mail_message_id"],
            "abc123@exemplo.gov.br"
        );
        assert!(detail.capture.text.starts_with("De: João Silva"));
        assert!(detail.capture.text.contains("Anexos: ofício 12.pdf"));
        let attachments = store
            .list_attachments(Owner::Document(first.receipt.document_id))
            .unwrap();
        assert_eq!(attachments.len(), 1);
        assert_eq!(attachments[0].name, "ofício 12.pdf");
        assert_eq!(attachments[0].kind, "PDF");
        // The same message again: recognized, nothing duplicated.
        let second = store.import_eml_bytes(SAMPLE.as_bytes()).unwrap();
        assert!(second.already_imported);
        assert_eq!(second.attachments_added, 0);
        assert_eq!(second.receipt.document_id, first.receipt.document_id);
        assert_eq!(store.list_documents("").unwrap().len(), 1);
        assert_eq!(
            store
                .list_attachments(Owner::Document(first.receipt.document_id))
                .unwrap()
                .len(),
            1
        );
        // Deleted for good, it does not come back with a re-import.
        store
            .delete_attachment(attachments[0].id)
            .or_else(|_| {
                store
                    .trash_item(crate::trash::Target {
                        kind: crate::trash::Kind::Attachment,
                        id: attachments[0].id,
                    })
                    .map(|_| ())
            })
            .unwrap();
        let third = store.import_eml_bytes(SAMPLE.as_bytes()).unwrap();
        assert!(third.already_imported);
        assert_eq!(third.attachments_added, 0);
        // Without the receipt of the import (a record of an older Ponte), the
        // re-import completes what is not attached.
        store
            .conn
            .execute("DELETE FROM import_receipts", [])
            .unwrap();
        let fourth = store.import_eml_bytes(SAMPLE.as_bytes()).unwrap();
        assert_eq!(
            fourth.attachments_added, 1,
            "{:?}",
            fourth.attachments_skipped
        );
        // The example text leaves the addresses out.
        let text = example_text(SAMPLE.as_bytes()).unwrap();
        assert!(text.starts_with("Assunto: Pedido"));
        assert!(!text.contains("joao@"));
    }
}
