//! Sending a folder to the Windows recycle bin, and nothing else: the Ponte
//! never deletes a library for good (E3).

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
    /// The disk is set to delete for good ("Não mover arquivos para a Lixeira").
    pub nuke_on_delete: bool,
    /// The most the recycle bin of the disk takes, when known.
    pub capacity: Option<u64>,
}

/// Whether a folder of `folder_bytes` goes to the recycle bin of a disk.
pub fn decide(_facts: &VolumeFacts, _folder_bytes: u64) -> Result<(), RecycleError> {
    Ok(())
}

/// `C:\` for a path on a drive letter; `None` for a network path or any other.
pub fn drive_root(_path: &Path) -> Option<String> {
    Some(String::new())
}

/// The recycle bin of Windows.
pub struct SystemRecycler;

impl Recycler for SystemRecycler {
    fn check(&self, _folder: &Path) -> Result<(), RecycleError> {
        Ok(())
    }

    fn recycle(&self, _folder: &Path) -> Result<(), RecycleError> {
        Err(RecycleError::Failed("não implementado".to_owned()))
    }
}
