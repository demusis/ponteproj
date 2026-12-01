//! The small window of progress of a command without a window of its own
//! (`--restaurar-copia`, E3): the Windows progress dialog, with the steps in
//! the person's words. It never decides anything: when the system cannot show
//! it, the work goes on without it.

/// A progress dialog on the screen while it lives.
pub struct ProgressWindow {
    #[cfg(windows)]
    dialog: Option<windows::Win32::UI::Shell::IProgressDialog>,
    #[cfg(windows)]
    com_started: bool,
}

#[cfg(windows)]
impl ProgressWindow {
    /// Opens the window with `title`; without one when the system refuses.
    pub fn open(title: &str) -> Self {
        use windows::core::PCWSTR;
        use windows::Win32::System::Com::{
            CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
        };
        use windows::Win32::UI::Shell::{
            CLSID_ProgressDialog, IProgressDialog, PROGDLG_NOCANCEL, PROGDLG_NOMINIMIZE,
            PROGDLG_NOTIME,
        };
        let wide = |text: &str| -> Vec<u16> { text.encode_utf16().chain(Some(0)).collect() };
        // SAFETY: plain COM calls on this thread, the pointers live through them.
        unsafe {
            let started = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
            let dialog: Option<IProgressDialog> =
                CoCreateInstance(&CLSID_ProgressDialog, None, CLSCTX_INPROC_SERVER).ok();
            if let Some(dialog) = &dialog {
                let title = wide(title);
                let _ = dialog.SetTitle(PCWSTR(title.as_ptr()));
                let _ = dialog.StartProgressDialog(
                    None,
                    None::<&windows::core::IUnknown>,
                    PROGDLG_NOCANCEL | PROGDLG_NOMINIMIZE | PROGDLG_NOTIME,
                    None,
                );
            }
            Self {
                dialog,
                com_started: started,
            }
        }
    }

    /// What is being done now, and how far (`done` of `total`).
    pub fn step(&self, text: &str, done: u32, total: u32) {
        use windows::core::PCWSTR;
        let Some(dialog) = &self.dialog else { return };
        let wide: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
        // SAFETY: a live dialog and a NUL-terminated string.
        unsafe {
            let _ = dialog.SetLine(1, PCWSTR(wide.as_ptr()), false, None);
            let _ = dialog.SetProgress(done, total);
        }
    }
}

#[cfg(windows)]
impl Drop for ProgressWindow {
    fn drop(&mut self) {
        // SAFETY: closes what `open` started, on the same thread.
        unsafe {
            if let Some(dialog) = self.dialog.take() {
                let _ = dialog.StopProgressDialog();
            }
            if self.com_started {
                windows::Win32::System::Com::CoUninitialize();
            }
        }
    }
}

#[cfg(not(windows))]
impl ProgressWindow {
    pub fn open(_title: &str) -> Self {
        Self {}
    }

    pub fn step(&self, _text: &str, _done: u32, _total: u32) {}
}
