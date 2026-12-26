use std::{ffi::OsString, io, os::windows::ffi::OsStringExt, path::PathBuf};
use windows::{
    Win32::UI::Controls::Dialogs::{
        CommDlgExtendedError, GetOpenFileNameW, OFN_DONTADDTORECENT, OFN_EXPLORER,
        OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OFN_PATHMUSTEXIST, OPENFILENAMEW,
    },
    core::{PCWSTR, PWSTR},
};

pub fn choose() -> io::Result<Option<PathBuf>> {
    // The synchronous common dialog can cause Windows to re-evaluate the owner frame.
    // Normalize immediately before entering it so the launcher remains borderless while
    // the dialog is open, not only on the next CPUI frame.
    if let Some(hwnd) = crate::workspace::main_window() {
        crate::workspace::normalize_borderless(hwnd);
    }
    let filter: Vec<_> = "应用程序 (*.exe)\0*.exe\0\0".encode_utf16().collect();
    let mut buffer = vec![0u16; 32768];
    let mut dialog = OPENFILENAMEW {
        // A topmost launcher must own the file picker or it can appear behind it.
        hwndOwner: crate::workspace::main_window().unwrap_or_default(),
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        lpstrFilter: PCWSTR(filter.as_ptr()),
        lpstrFile: PWSTR(buffer.as_mut_ptr()),
        nMaxFile: buffer.len() as u32,
        Flags: OFN_EXPLORER
            | OFN_FILEMUSTEXIST
            | OFN_PATHMUSTEXIST
            | OFN_NOCHANGEDIR
            | OFN_DONTADDTORECENT,
        ..Default::default()
    };
    // SAFETY: The struct and both buffers outlive the synchronous dialog. The filter is double-NUL terminated.
    if !unsafe { GetOpenFileNameW(&mut dialog) }.as_bool() {
        // SAFETY: Queried on the same thread immediately after the dialog closed.
        let code = unsafe { CommDlgExtendedError() }.0;
        return if code == 0 {
            Ok(None)
        } else {
            Err(io::Error::other(format!("选择文件失败（{code}）")))
        };
    }
    let end = buffer
        .iter()
        .position(|&n| n == 0)
        .ok_or_else(|| io::Error::other("文件路径太长"))?;
    let path = PathBuf::from(OsString::from_wide(&buffer[..end]));
    if let Some(hwnd) = crate::workspace::main_window() {
        crate::workspace::normalize_borderless(hwnd);
    }
    Ok(Some(path))
}
