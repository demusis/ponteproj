//! The `--saida` file of the commands that answer in JSON and read or change
//! the library without the window (`--export-state`, `--sync`).
//!
//! As with `--import-plan`, the file must not exist yet (so it can never be
//! the library or any other file of the person) and it is created
//! exclusively BEFORE the library is touched: a command that cannot report
//! its result does nothing. The file carries content of the library in
//! clear, so on Windows it is given, right after it is created and before
//! anything is written to it, an access list that lets only the account
//! that runs the command in (when the system allows it; the result says
//! whether it did).
use anyhow::{anyhow, ensure, Result};
use std::fs::File;
use std::io::Write;
use std::path::Path;

/// The output file, created and (when possible) closed to other accounts.
pub struct Output {
    pub path: String,
    file: File,
    /// Only the account that runs the command can open the file.
    pub private: bool,
}

/// Creates the NEW file `path`. `nothing_done` ends the refusal ("Nada foi
/// lido.", "Nada foi sincronizado.").
pub fn create(path: &str, nothing_done: &str) -> Result<Output> {
    let target = Path::new(path);
    let folder = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    ensure!(
        folder.is_dir(),
        "A pasta do arquivo de saída ({}) não existe. {nothing_done}",
        folder.display()
    );
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(target)
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::AlreadyExists {
                anyhow!(
                    "O arquivo de saída {} já existe; informe um arquivo novo (ele nunca é sobrescrito). {nothing_done}",
                    target.display()
                )
            } else {
                anyhow!(
                    "Não foi possível criar o arquivo de saída {}: {error}. {nothing_done}",
                    target.display()
                )
            }
        })?;
    let private = restrict_to_current_user(target);
    Ok(Output {
        path: path.to_owned(),
        file,
        private,
    })
}

impl Output {
    /// Writes the whole answer and makes it durable.
    pub fn write_all(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        self.file.write_all(bytes)?;
        self.file.sync_all()
    }

    /// The refusal `{"ok":false,"erro":"..."}`, best effort: the error
    /// itself is what the caller gets.
    pub fn write_error(&mut self, error: &anyhow::Error) {
        let report = serde_json::json!({"ok": false, "erro": format!("{error:#}")});
        let _ = self.write_all(report.to_string().as_bytes());
    }
}

/// Gives `path` an access list with one entry, full access for the account
/// of this process, not inherited from the folder. False when that could not
/// be done (the file then keeps the access of its folder).
#[cfg(windows)]
fn restrict_to_current_user(path: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{CloseHandle, GENERIC_ALL, HANDLE};
    use windows::Win32::Security::Authorization::{SetNamedSecurityInfoW, SE_FILE_OBJECT};
    use windows::Win32::Security::{
        AddAccessAllowedAce, GetLengthSid, GetTokenInformation, InitializeAcl, TokenUser,
        ACCESS_ALLOWED_ACE, ACL, ACL_REVISION, DACL_SECURITY_INFORMATION,
        PROTECTED_DACL_SECURITY_INFORMATION, TOKEN_QUERY, TOKEN_USER,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    // SAFETY: every buffer handed to the system is sized by the system's own
    // answer (the token's user) or by the documented ACL layout, and lives
    // until the last call that reads it; the token handle is closed once.
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut needed = 0u32;
        let _ = GetTokenInformation(token, TokenUser, None, 0, &mut needed);
        // u64 words keep the TOKEN_USER (pointers inside) aligned.
        let mut user = vec![0u64; (needed as usize).div_ceil(8).max(1)];
        let read = GetTokenInformation(
            token,
            TokenUser,
            Some(user.as_mut_ptr().cast()),
            needed,
            &mut needed,
        );
        let _ = CloseHandle(token);
        if read.is_err() {
            return false;
        }
        let sid = (*(user.as_ptr() as *const TOKEN_USER)).User.Sid;
        let size = std::mem::size_of::<ACL>() + std::mem::size_of::<ACCESS_ALLOWED_ACE>()
            - std::mem::size_of::<u32>()
            + GetLengthSid(sid) as usize;
        let mut acl = vec![0u64; size.div_ceil(8)];
        let acl_ptr = acl.as_mut_ptr() as *mut ACL;
        if InitializeAcl(acl_ptr, (acl.len() * 8) as u32, ACL_REVISION).is_err()
            || AddAccessAllowedAce(acl_ptr, ACL_REVISION, GENERIC_ALL.0, sid).is_err()
        {
            return false;
        }
        SetNamedSecurityInfoW(
            PCWSTR(wide.as_ptr()),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            None,
            None,
            Some(acl_ptr as *const ACL),
            None,
        )
        .is_ok()
    }
}

/// Elsewhere: read and write for the owner only.
#[cfg(unix)]
fn restrict_to_current_user(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).is_ok()
}

#[cfg(not(any(windows, unix)))]
fn restrict_to_current_user(_path: &Path) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_output_is_new_private_and_never_overwrites() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("saida.json");
        let path = path.to_str().unwrap();
        let mut out = create(path, "Nada foi lido.").unwrap();
        assert!(out.private, "the file is closed to other accounts");
        out.write_all(b"{\"ok\":true}").unwrap();
        drop(out);
        // The owner still reads it.
        assert_eq!(std::fs::read_to_string(path).unwrap(), "{\"ok\":true}");
        let again = create(path, "Nada foi lido.").err().unwrap().to_string();
        assert!(
            again.contains("já existe") && again.ends_with("Nada foi lido."),
            "{again}"
        );
        assert_eq!(std::fs::read_to_string(path).unwrap(), "{\"ok\":true}");
        let missing = dir.path().join("nao-existe").join("saida.json");
        let error = create(missing.to_str().unwrap(), "Nada foi sincronizado.")
            .err()
            .unwrap()
            .to_string();
        assert!(error.contains("não existe"), "{error}");
    }
}
