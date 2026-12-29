use std::{os::windows::ffi::OsStringExt, path::PathBuf, time::Duration};
use windows::{
    Win32::{
        Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND},
        System::{DataExchange::*, Memory::*, Ole::{CF_HDROP, CF_UNICODETEXT}},
        UI::{Controls::Dialogs::*, Shell::{DragQueryFileW, HDROP}},
    },
    core::{PWSTR, w},
};

pub fn sequence() -> u32 {
    // SAFETY: nessun argomento.
    unsafe { GetClipboardSequenceNumber() }
}

struct Open;

impl Open {
    fn new() -> Option<Self> {
        for _ in 0..10 {
            // SAFETY: chiuso da Drop sullo stesso thread.
            if unsafe { OpenClipboard(None) }.is_ok() {
                return Some(Self);
            }
            // Un altro programma lo sta usando.
            std::thread::sleep(Duration::from_millis(10));
        }
        None
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        // SAFETY: aperto in `new`.
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

/// Il testo copiato, se chi lo ha copiato (per esempio un gestore di password) non chiede riserbo.
pub fn text() -> Option<String> {
    let _open = Open::new()?;
    // SAFETY: appunti aperti; il blocco letto non supera la dimensione dichiarata da GlobalSize.
    unsafe {
        for private in [
            w!("ExcludeClipboardContentFromMonitorProcessing"),
            w!("Clipboard Viewer Ignore"),
        ] {
            if IsClipboardFormatAvailable(RegisterClipboardFormatW(private)).is_ok() {
                return None;
            }
        }
        let data = HGLOBAL(GetClipboardData(CF_UNICODETEXT.0 as u32).ok()?.0);
        let p = GlobalLock(data) as *const u16;
        if p.is_null() {
            return None;
        }
        let all = std::slice::from_raw_parts(p, GlobalSize(data) / 2);
        let end = all.iter().position(|c| *c == 0).unwrap_or(all.len());
        let text = String::from_utf16_lossy(&all[..end]);
        let _ = GlobalUnlock(data);
        Some(text)
    }
}

pub fn set_text(text: &str) {
    let Some(_open) = Open::new() else { return };
    let wide: Vec<u16> = text.encode_utf16().chain([0]).collect();
    // SAFETY: il blocco ha la dimensione copiata; dopo SetClipboardData appartiene a Windows.
    unsafe {
        let Ok(mem) = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2) else { return };
        let p = GlobalLock(mem) as *mut u16;
        if p.is_null() {
            let _ = GlobalFree(Some(mem));
            return;
        }
        std::ptr::copy_nonoverlapping(wide.as_ptr(), p, wide.len());
        let _ = GlobalUnlock(mem);
        let _ = EmptyClipboard();
        if SetClipboardData(CF_UNICODETEXT.0 as u32, Some(HANDLE(mem.0))).is_err() {
            let _ = GlobalFree(Some(mem));
        }
    }
}

/// I file copiati in Esplora risorse.
pub fn files() -> Vec<PathBuf> {
    let Some(_open) = Open::new() else { return Vec::new() };
    // SAFETY: appunti aperti; ogni buffer ha la lunghezza chiesta a DragQueryFileW.
    unsafe {
        let Ok(data) = GetClipboardData(CF_HDROP.0 as u32) else { return Vec::new() };
        let drop = HDROP(data.0);
        (0..DragQueryFileW(drop, u32::MAX, None))
            .map(|i| {
                let mut name = vec![0; DragQueryFileW(drop, i, None) as usize + 1];
                let n = DragQueryFileW(drop, i, Some(&mut name)) as usize;
                std::ffi::OsString::from_wide(&name[..n]).into()
            })
            .collect()
    }
}

/// Finestra di scelta dei file; ferma il thread che la chiama.
pub fn choose_files(owner: isize) -> Vec<PathBuf> {
    let mut buf = vec![0u16; 32 << 10];
    let mut ask = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: HWND(owner as _),
        lpstrFile: PWSTR(buf.as_mut_ptr()),
        nMaxFile: buf.len() as u32,
        Flags: OFN_EXPLORER | OFN_ALLOWMULTISELECT | OFN_FILEMUSTEXIST | OFN_NOCHANGEDIR | OFN_HIDEREADONLY,
        ..Default::default()
    };
    // SAFETY: il buffer è lungo `nMaxFile` e vive per tutta la chiamata.
    if !unsafe { GetOpenFileNameW(&mut ask) }.as_bool() {
        return Vec::new();
    }
    chosen(&buf)
}

/// Un solo percorso, oppure la cartella seguita dai nomi, separati da zeri.
fn chosen(buf: &[u16]) -> Vec<PathBuf> {
    let mut all = buf
        .split(|c| *c == 0)
        .take_while(|p| !p.is_empty())
        .map(|p| PathBuf::from(std::ffi::OsString::from_wide(p)));
    let Some(first) = all.next() else { return Vec::new() };
    let names: Vec<_> = all.map(|n| first.join(n)).collect();
    if names.is_empty() { vec![first] } else { names }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_or_many_choices() {
        let wide = |s: &str| s.encode_utf16().collect::<Vec<_>>();
        assert_eq!(chosen(&wide("C:\\a\\b.txt\0\0")), [PathBuf::from("C:\\a\\b.txt")]);
        assert_eq!(chosen(&wide("C:\\a\0b\0c\0\0")), [PathBuf::from("C:\\a\\b"), "C:\\a\\c".into()]);
        assert!(chosen(&[0, 0]).is_empty());
    }
}
