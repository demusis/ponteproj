//! Sending a folder to the Windows recycle bin, and nothing else: the Ponte
//! never deletes a library for good (E3).
//!
//! The shell deletes for good, without a word, when the disk has no recycle
//! bin (a network share, a removable drive), when it is set to "Não mover
//! arquivos para a Lixeira", when a policy turns the bin off, or when the
//! folder is larger than the bin of that disk. [`SystemRecycler::check`] looks
//! at what it can BEFORE anything is touched ([`decide`]); but only the shell
//! knows, at the moment, what it would do. So the move is made with
//! `IFileOperation` and a progress sink that is asked before the item goes
//! (`PreDeleteItem`): the shell says in its flags whether the item goes to the
//! bin ([`TSF_DELETE_RECYCLE_IF_POSSIBLE`]), and the sink aborts the whole
//! operation when it does not ([`pre_delete_allowed`]). Nothing is asked of
//! the person (no confirmation, no window), there is no fallback to a
//! permanent deletion, and the move counts as done only when the shell made
//! the item in the bin AND the folder is gone from its place.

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
pub fn pre_delete_allowed(flags: u32) -> bool {
    flags & TSF_DELETE_RECYCLE_IF_POSSIBLE != 0
}

/// Whether a finished deletion really put the item in the recycle bin: the
/// shell answered success and gave the item it made there.
pub fn post_delete_recycled(succeeded: bool, item_in_bin: bool) -> bool {
    succeeded && item_in_bin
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
    use super::{post_delete_recycled, pre_delete_allowed};
    use std::cell::Cell;
    use std::path::Path;
    use windows::core::PCWSTR;
    use windows::core::{implement, Ref, HRESULT, PCWSTR as Pcwstr};
    use windows::Win32::Foundation::{E_ABORT, RPC_E_CHANGED_MODE};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::System::Registry::{
        RegGetValueW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD,
    };
    use windows::Win32::UI::Shell::{
        FileOperation, IFileOperation, IFileOperationProgressSink, IFileOperationProgressSink_Impl,
        IShellItem, SHCreateItemFromParsingName, FILEOPERATION_FLAGS, FOF_ALLOWUNDO,
        FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT,
    };

    const DRIVE_FIXED: u32 = 3;
    /// `FOFX_RECYCLEONDELETE`: recycle on delete (Windows 8 and later).
    const FOFX_RECYCLEONDELETE: u32 = 0x0008_0000;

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

    /// What the shell told while it worked.
    #[derive(Default)]
    struct Told {
        /// An item that would have been deleted for good: aborted.
        refused: Cell<bool>,
        /// An item that was deleted and is not in the bin.
        not_in_bin: Cell<bool>,
    }

    #[implement(IFileOperationProgressSink)]
    struct Watcher<'a>(&'a Told);

    #[allow(non_snake_case)]
    impl IFileOperationProgressSink_Impl for Watcher_Impl<'_> {
        fn StartOperations(&self) -> windows::core::Result<()> {
            Ok(())
        }
        fn FinishOperations(&self, _: HRESULT) -> windows::core::Result<()> {
            Ok(())
        }
        fn PreRenameItem(
            &self,
            _: u32,
            _: Ref<IShellItem>,
            _: &Pcwstr,
        ) -> windows::core::Result<()> {
            Ok(())
        }
        fn PostRenameItem(
            &self,
            _: u32,
            _: Ref<IShellItem>,
            _: &Pcwstr,
            _: HRESULT,
            _: Ref<IShellItem>,
        ) -> windows::core::Result<()> {
            Ok(())
        }
        fn PreMoveItem(
            &self,
            _: u32,
            _: Ref<IShellItem>,
            _: Ref<IShellItem>,
            _: &Pcwstr,
        ) -> windows::core::Result<()> {
            Ok(())
        }
        fn PostMoveItem(
            &self,
            _: u32,
            _: Ref<IShellItem>,
            _: Ref<IShellItem>,
            _: &Pcwstr,
            _: HRESULT,
            _: Ref<IShellItem>,
        ) -> windows::core::Result<()> {
            Ok(())
        }
        fn PreCopyItem(
            &self,
            _: u32,
            _: Ref<IShellItem>,
            _: Ref<IShellItem>,
            _: &Pcwstr,
        ) -> windows::core::Result<()> {
            Ok(())
        }
        fn PostCopyItem(
            &self,
            _: u32,
            _: Ref<IShellItem>,
            _: Ref<IShellItem>,
            _: &Pcwstr,
            _: HRESULT,
            _: Ref<IShellItem>,
        ) -> windows::core::Result<()> {
            Ok(())
        }
        fn PreDeleteItem(&self, flags: u32, _: Ref<IShellItem>) -> windows::core::Result<()> {
            if pre_delete_allowed(flags) {
                Ok(())
            } else {
                self.0.refused.set(true);
                Err(E_ABORT.into())
            }
        }
        fn PostDeleteItem(
            &self,
            _: u32,
            _: Ref<IShellItem>,
            result: HRESULT,
            in_bin: Ref<IShellItem>,
        ) -> windows::core::Result<()> {
            if !post_delete_recycled(result.is_ok(), in_bin.is_some()) {
                self.0.not_in_bin.set(true);
            }
            Ok(())
        }
        fn PreNewItem(&self, _: u32, _: Ref<IShellItem>, _: &Pcwstr) -> windows::core::Result<()> {
            Ok(())
        }
        fn PostNewItem(
            &self,
            _: u32,
            _: Ref<IShellItem>,
            _: &Pcwstr,
            _: &Pcwstr,
            _: u32,
            _: HRESULT,
            _: Ref<IShellItem>,
        ) -> windows::core::Result<()> {
            Ok(())
        }
        fn UpdateProgress(&self, _: u32, _: u32) -> windows::core::Result<()> {
            Ok(())
        }
        fn ResetTimer(&self) -> windows::core::Result<()> {
            Ok(())
        }
        fn PauseTimer(&self) -> windows::core::Result<()> {
            Ok(())
        }
        fn ResumeTimer(&self) -> windows::core::Result<()> {
            Ok(())
        }
    }

    /// Sends `folder` to the recycle bin. Never deletes for good and never
    /// asks: what the shell would delete for good it is told to leave alone.
    pub fn recycle(folder: &Path) -> Result<(), RecycleError> {
        let absolute = std::path::absolute(folder)
            .map_err(|e| RecycleError::Failed(format!("caminho inválido ({e})")))?;
        let text = absolute.to_string_lossy();
        let text = text.strip_prefix(r"\\?\").unwrap_or(&text);
        let text = text.trim_end_matches(['\\', '/']).to_owned();
        let told = Told::default();
        // COM for this thread: released only when this call started it.
        // SAFETY: plain COM calls on this thread; every pointer is the one the
        // call returned and the sink outlives the operation.
        let initialized = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        let started = initialized.is_ok();
        if !started && initialized != RPC_E_CHANGED_MODE {
            return Err(RecycleError::Failed(format!(
                "o Windows não iniciou o movimento para a Lixeira ({initialized:?})"
            )));
        }
        let performed = (|| -> windows::core::Result<()> {
            // SAFETY: see above.
            unsafe {
                let operation: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
                operation.SetOperationFlags(FILEOPERATION_FLAGS(
                    FOF_ALLOWUNDO.0
                        | FOF_NOCONFIRMATION.0
                        | FOF_NOERRORUI.0
                        | FOF_SILENT.0
                        | FOFX_RECYCLEONDELETE,
                ))?;
                let wide: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
                let item: IShellItem = SHCreateItemFromParsingName(Pcwstr(wide.as_ptr()), None)?;
                let sink: IFileOperationProgressSink = Watcher(&told).into();
                operation.DeleteItem(&item, &sink)?;
                operation.PerformOperations()
            }
        })();
        if started {
            // SAFETY: pairs the successful `CoInitializeEx` above.
            unsafe { CoUninitialize() };
        }
        if told.refused.get() {
            return Err(RecycleError::NoBin);
        }
        if let Err(error) = performed {
            return Err(RecycleError::Failed(format!(
                "o Windows não concluiu o movimento para a Lixeira ({error})"
            )));
        }
        if told.not_in_bin.get() {
            return Err(RecycleError::Failed(
                "o Windows não confirmou que a pasta foi para a Lixeira".to_owned(),
            ));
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
