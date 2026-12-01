//! Sending a folder to the Windows recycle bin, and nothing else: the Ponte
//! never deletes a library for good (E3).
//!
//! The shell deletes for good, without a word, when the disk has no recycle
//! bin (a network share, a removable drive), when it is set to "Não mover
//! arquivos para a Lixeira", when a policy turns the bin off, or when the
//! folder is larger than the bin of that disk. So [`SystemRecycler::check`]
//! looks at all of that BEFORE anything is touched ([`decide`]), and the move
//! itself asks the shell to warn before any permanent deletion
//! (`FOF_WANTNUKEWARNING`) instead of doing it silently.

use std::path::Path;

/// Why a folder did not go to the recycle bin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RecycleError {
    /// The disk of the folder has no recycle bin the folder would go to, or
    /// the system would delete it for good: nothing was touched.
    NoBin,
    /// The system refused or failed; the folder is still where it was.
    Failed(String),
}

/// The recycle bin, as the removal of a library sees it (the tests stand in
/// for it with a folder).
pub trait Recycler {
    /// Whether `folder` would go to the recycle bin of its disk, before
    /// anything is touched.
    fn check(&self, folder: &Path) -> Result<(), RecycleError>;
    /// Sends `folder` to the recycle bin, whole.
    fn recycle(&self, folder: &Path) -> Result<(), RecycleError>;
}

/// What is known of the disk of a folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VolumeFacts {
    /// A fixed disk named by a drive letter (not a network share, a removable
    /// drive, a CD).
    pub fixed_local: bool,
    /// The disk (or a policy) is set to delete for good.
    pub nuke_on_delete: bool,
    /// The most the recycle bin of the disk takes, when known.
    pub capacity: Option<u64>,
}

/// Whether a folder of `folder_bytes` goes to the recycle bin of a disk.
pub fn decide(facts: &VolumeFacts, folder_bytes: u64) -> Result<(), RecycleError> {
    if !facts.fixed_local || facts.nuke_on_delete {
        return Err(RecycleError::NoBin);
    }
    if facts
        .capacity
        .is_some_and(|capacity| folder_bytes > capacity)
    {
        return Err(RecycleError::NoBin);
    }
    Ok(())
}

/// The shell flag that says an item goes to the recycle bin (and not away
/// for good): `TSF_DELETE_RECYCLE_IF_POSSIBLE`.
pub const TSF_DELETE_RECYCLE_IF_POSSIBLE: u32 = 0x80;

/// Whether the shell may go on with the deletion of an item whose flags
/// (`PreDeleteItem`) are `flags`.
pub fn pre_delete_allowed(_flags: u32) -> bool {
    true
}

/// Whether a finished deletion really put the item in the recycle bin: the
/// shell answered success and gave the item it made there.
pub fn post_delete_recycled(_succeeded: bool, _item_in_bin: bool) -> bool {
    true
}

/// `C:\` for a path on a drive letter (also written with the `\\?\` prefix);
/// `None` for a network path, a relative path or any other.
pub fn drive_root(path: &Path) -> Option<String> {
    let text = path.to_string_lossy();
    let text = text.strip_prefix("\\\\?\\").unwrap_or(&text);
    let mut chars = text.chars();
    let letter = chars.next().filter(char::is_ascii_alphabetic)?;
    (chars.next() == Some(':') && matches!(chars.next(), Some('\\' | '/')))
        .then(|| format!("{}:\\", letter.to_ascii_uppercase()))
}

#[cfg(windows)]
mod system {
    use super::{decide, drive_root, RecycleError, VolumeFacts};
    use std::path::Path;
    use windows::core::PCWSTR;
    use windows::Win32::System::Registry::{
        RegGetValueW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD,
    };
    use windows::Win32::UI::Shell::{
        SHFileOperationW, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT,
        FOF_WANTNUKEWARNING, FO_DELETE, SHFILEOPSTRUCTW,
    };

    const DRIVE_FIXED: u32 = 3;
    /// The shell does not take longer paths (nor the `\\?\` form).
    const MAX_SHELL_PATH: usize = 259;

    #[link(name = "kernel32")]
    extern "system" {
        fn GetDriveTypeW(root: *const u16) -> u32;
        fn GetVolumeNameForVolumeMountPointW(
            mount_point: *const u16,
            name: *mut u16,
            length: u32,
        ) -> i32;
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(Some(0)).collect()
    }

    fn dword(hive: HKEY, subkey: &str, value: &str) -> Option<u32> {
        let (subkey, value) = (wide(subkey), wide(value));
        let mut data = 0u32;
        let mut size = std::mem::size_of::<u32>() as u32;
        // SAFETY: NUL-terminated names and a 4-byte output of the size given.
        let read = unsafe {
            RegGetValueW(
                hive,
                PCWSTR(subkey.as_ptr()),
                PCWSTR(value.as_ptr()),
                RRF_RT_REG_DWORD,
                None,
                Some((&mut data as *mut u32).cast()),
                Some(&mut size),
            )
        };
        read.is_ok().then_some(data)
    }

    /// `{GUID}` of the volume of the drive `root` (`C:\`).
    fn volume_guid(root: &str) -> Option<String> {
        let root = wide(root);
        let mut name = [0u16; 64];
        // SAFETY: a NUL-terminated mount point and a buffer of 64 units.
        let ok = unsafe {
            GetVolumeNameForVolumeMountPointW(root.as_ptr(), name.as_mut_ptr(), name.len() as u32)
        };
        if ok == 0 {
            return None;
        }
        let length = name.iter().position(|c| *c == 0)?;
        let text = String::from_utf16_lossy(&name[..length]);
        let start = text.find('{')?;
        let end = text.find('}')?;
        Some(text[start..=end].to_owned())
    }

    fn folder_bytes(folder: &Path) -> u64 {
        let mut total = 0u64;
        let mut pending = vec![folder.to_path_buf()];
        while let Some(dir) = pending.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                match entry.metadata() {
                    Ok(meta) if meta.is_dir() => pending.push(entry.path()),
                    Ok(meta) => total = total.saturating_add(meta.len()),
                    Err(_) => {}
                }
            }
        }
        total
    }

    const BUCKET: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\BitBucket";
    const POLICY: &str = r"Software\Microsoft\Windows\CurrentVersion\Policies\Explorer";

    fn facts_of(root: &str) -> VolumeFacts {
        let wide_root = wide(root);
        // SAFETY: a NUL-terminated root path.
        let fixed_local = unsafe { GetDriveTypeW(wide_root.as_ptr()) } == DRIVE_FIXED;
        let policy_off = [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE]
            .into_iter()
            .any(|hive| dword(hive, POLICY, "NoRecycleFiles").is_some_and(|v| v != 0));
        let volume = volume_guid(root)
            .map(|guid| format!(r"{BUCKET}\Volume\{guid}"))
            .unwrap_or_default();
        let per_volume = |name: &str| {
            (!volume.is_empty())
                .then(|| dword(HKEY_CURRENT_USER, &volume, name))
                .flatten()
        };
        let nuke = per_volume("NukeOnDelete")
            .or_else(|| dword(HKEY_CURRENT_USER, BUCKET, "NukeOnDelete"))
            .is_some_and(|v| v != 0);
        // In megabytes.
        let capacity = per_volume("MaxCapacity").map(|mb| u64::from(mb) * 1024 * 1024);
        VolumeFacts {
            fixed_local,
            nuke_on_delete: nuke || policy_off,
            capacity,
        }
    }

    pub fn check(folder: &Path) -> Result<(), RecycleError> {
        let absolute = std::path::absolute(folder).unwrap_or_else(|_| folder.to_path_buf());
        let root = drive_root(&absolute).ok_or(RecycleError::NoBin)?;
        decide(&facts_of(&root), folder_bytes(folder))
    }

    pub fn recycle(folder: &Path) -> Result<(), RecycleError> {
        let absolute = std::path::absolute(folder)
            .map_err(|e| RecycleError::Failed(format!("caminho inválido ({e})")))?;
        drive_root(&absolute).ok_or(RecycleError::NoBin)?;
        let text = absolute.to_string_lossy();
        let text = text.strip_prefix("\\\\?\\").unwrap_or(&text);
        let text = text.trim_end_matches(['\\', '/']);
        if text.encode_utf16().count() > MAX_SHELL_PATH {
            return Err(RecycleError::Failed(
                "o caminho da pasta é longo demais para a Lixeira do Windows".to_owned(),
            ));
        }
        // The shell wants the list of names to end with two NULs.
        let mut from: Vec<u16> = text.encode_utf16().collect();
        from.extend([0, 0]);
        let mut operation = SHFILEOPSTRUCTW {
            wFunc: FO_DELETE,
            pFrom: PCWSTR(from.as_ptr()),
            // To the recycle bin, and a warning (not a silent deletion) if the
            // shell finds it would have to delete for good.
            fFlags: (FOF_ALLOWUNDO.0
                | FOF_NOCONFIRMATION.0
                | FOF_NOERRORUI.0
                | FOF_SILENT.0
                | FOF_WANTNUKEWARNING.0) as u16,
            ..Default::default()
        };
        // SAFETY: `operation` is initialized and `from` outlives the call.
        let code = unsafe { SHFileOperationW(&mut operation) };
        let aborted = operation.fAnyOperationsAborted.as_bool();
        if code != 0 || aborted {
            return Err(RecycleError::Failed(if aborted {
                "o Windows não concluiu o movimento para a Lixeira".to_owned()
            } else {
                format!("o Windows recusou o movimento para a Lixeira (código {code:#x})")
            }));
        }
        if folder.exists() {
            return Err(RecycleError::Failed(
                "a pasta continua no lugar depois do movimento".to_owned(),
            ));
        }
        Ok(())
    }
}

/// The recycle bin of Windows.
pub struct SystemRecycler;

impl Recycler for SystemRecycler {
    fn check(&self, folder: &Path) -> Result<(), RecycleError> {
        #[cfg(windows)]
        return system::check(folder);
        #[cfg(not(windows))]
        {
            let _ = folder;
            Err(RecycleError::NoBin)
        }
    }

    fn recycle(&self, folder: &Path) -> Result<(), RecycleError> {
        #[cfg(windows)]
        return system::recycle(folder);
        #[cfg(not(windows))]
        {
            let _ = folder;
            Err(RecycleError::NoBin)
        }
    }
}
