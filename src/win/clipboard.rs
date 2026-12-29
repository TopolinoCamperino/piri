use crate::{
    clip::{Content, MAX_IMAGE},
    protocol::MAX_TEXT,
};
use std::{
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::PathBuf,
    time::Duration,
};
use windows::{
    Win32::{
        Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND},
        System::{DataExchange::*, Memory::*, Ole::{CF_DIB, CF_HDROP, CF_UNICODETEXT}},
        UI::{Controls::Dialogs::*, Shell::{DragQueryFileW, HDROP}},
    },
    core::{PCWSTR, PWSTR, w},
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

const PRIVATE: [PCWSTR; 2] =
    [w!("ExcludeClipboardContentFromMonitorProcessing"), w!("Clipboard Viewer Ignore")];

/// File, testo o immagine, in quest'ordine: chi copia da un foglio di calcolo mette sia testo
/// sia immagine, e conta il testo. Nulla se chi ha copiato (per esempio un gestore di password)
/// chiede riserbo.
pub fn content() -> Option<Content> {
    let _open = Open::new()?;
    // SAFETY: appunti aperti.
    unsafe {
        for private in PRIVATE {
            if IsClipboardFormatAvailable(RegisterClipboardFormatW(private)).is_ok() {
                return None;
            }
        }
        let files = files_open();
        if !files.is_empty() {
            return Some(Content::Files(files));
        }
        if let Some(text) = read(CF_UNICODETEXT.0, MAX_TEXT * 2 + 2, |b| {
            let wide: Vec<u16> = b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
            let end = wide.iter().position(|c| *c == 0).unwrap_or(wide.len());
            String::from_utf16_lossy(&wide[..end])
        }) {
            return Some(Content::Text(text));
        }
        read(CF_DIB.0, MAX_IMAGE, <[u8]>::to_vec).map(Content::Image)
    }
}

/// Legge un formato dagli appunti già aperti, se c'è e non supera `max` byte.
unsafe fn read<T>(format: u16, max: usize, take: impl FnOnce(&[u8]) -> T) -> Option<T> {
    // SAFETY: il blocco letto non supera la dimensione dichiarata da GlobalSize.
    unsafe {
        let data = HGLOBAL(GetClipboardData(format as u32).ok()?.0);
        let size = GlobalSize(data);
        let p = GlobalLock(data) as *const u8;
        if p.is_null() {
            return None;
        }
        let out = (size <= max).then(|| take(std::slice::from_raw_parts(p, size)));
        let _ = GlobalUnlock(data);
        out
    }
}

/// Sostituisce gli appunti.
pub fn set(content: &Content) -> bool {
    let (format, bytes) = match content {
        Content::Text(text) => {
            let wide = text.encode_utf16().chain([0]);
            (CF_UNICODETEXT.0, wide.flat_map(u16::to_le_bytes).collect())
        }
        Content::Image(image) => (CF_DIB.0, image.clone()),
        Content::Files(files) => (CF_HDROP.0, drop_list(files)),
    };
    let Some(_open) = Open::new() else { return false };
    // SAFETY: il blocco ha la dimensione copiata; dopo SetClipboardData appartiene a Windows.
    unsafe {
        let Ok(mem) = GlobalAlloc(GMEM_MOVEABLE, bytes.len()) else { return false };
        let p = GlobalLock(mem) as *mut u8;
        if p.is_null() {
            let _ = GlobalFree(Some(mem));
            return false;
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
        let _ = GlobalUnlock(mem);
        let _ = EmptyClipboard();
        if SetClipboardData(format as u32, Some(HANDLE(mem.0))).is_err() {
            let _ = GlobalFree(Some(mem));
            return false;
        }
    }
    true
}

/// La struttura DROPFILES: 20 byte di intestazione, poi i percorsi separati da zeri.
fn drop_list(files: &[PathBuf]) -> Vec<u8> {
    let mut out = Vec::new();
    // Scostamento dei nomi, punto (due interi), fNC, fWide.
    for field in [20u32, 0, 0, 0, 1] {
        out.extend(field.to_le_bytes());
    }
    for f in files {
        out.extend(f.as_os_str().encode_wide().chain([0]).flat_map(u16::to_le_bytes));
    }
    out.extend([0, 0]);
    out
}

/// I file copiati in Esplora risorse.
pub fn files() -> Vec<PathBuf> {
    let Some(_open) = Open::new() else { return Vec::new() };
    // SAFETY: appunti aperti.
    unsafe { files_open() }
}

unsafe fn files_open() -> Vec<PathBuf> {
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

    /// Usa gli appunti veri: `cargo test --target x86_64-pc-windows-gnu -- --ignored`.
    #[test]
    #[ignore]
    fn text_images_and_files_go_through_windows() {
        let text = Content::Text("perché 🙂\r\n".into());
        assert!(set(&text));
        assert_eq!(content(), Some(text));
        // Intestazione di una bitmap 2x2 a 32 bit, poi i punti.
        let mut dib = Vec::new();
        for field in [40u32, 2, 2, 0x0020_0001, 0, 16, 0, 0, 0, 0] {
            dib.extend(field.to_le_bytes());
        }
        dib.extend([7u8; 16]);
        assert!(set(&Content::Image(dib.clone())));
        let Some(Content::Image(back)) = content() else { panic!("attesa un'immagine") };
        assert_eq!(back[..dib.len()], dib[..]);
        let files = vec![std::env::current_exe().unwrap(), std::env::temp_dir().join("è")];
        assert!(set(&Content::Files(files.clone())));
        assert_eq!(content(), Some(Content::Files(files)));
    }

    #[test]
    fn one_or_many_choices() {
        let wide = |s: &str| s.encode_utf16().collect::<Vec<_>>();
        assert_eq!(chosen(&wide("C:\\a\\b.txt\0\0")), [PathBuf::from("C:\\a\\b.txt")]);
        assert_eq!(chosen(&wide("C:\\a\0b\0c\0\0")), [PathBuf::from("C:\\a\\b"), "C:\\a\\c".into()]);
        assert!(chosen(&[0, 0]).is_empty());
    }
}
