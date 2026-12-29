pub mod capture;
pub mod clipboard;
pub mod desktop;
pub mod http;
pub mod input;
pub mod keys;
pub mod notice;
pub mod service;
pub mod user;

use windows::Win32::{
    Foundation::{LPARAM, RECT},
    Globalization::GetUserDefaultUILanguage,
    Graphics::Gdi::{EnumDisplayMonitors, HDC, HMONITOR},
    UI::{
        HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext},
        WindowsAndMessaging::{
            CURSOR_SHOWING, CURSORINFO, GetCursorInfo, HCURSOR, IDC_ARROW, IDC_CROSS, IDC_HAND,
            IDC_IBEAM, IDC_NO, IDC_SIZEALL, IDC_SIZENESW, IDC_SIZENS, IDC_SIZENWSE, IDC_SIZEWE,
            IDC_WAIT, LoadCursorW,
        },
    },
};
use windows::core::BOOL;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

pub fn prepare() {
    // SAFETY: chiamata senza puntatori; se fallisce la consapevolezza DPI è già impostata.
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

pub fn italian() -> bool {
    // SAFETY: nessun argomento.
    unsafe { GetUserDefaultUILanguage() & 0x3ff == 0x10 }
}

/// Gli schermi collegati, il principale per primo.
pub fn screens() -> Vec<Rect> {
    unsafe extern "system" fn add(_: HMONITOR, _: HDC, r: *mut RECT, out: LPARAM) -> BOOL {
        // SAFETY: `out` è il Vec passato qui sotto, vivo per tutta l'enumerazione.
        unsafe {
            let r = *r;
            (*(out.0 as *mut Vec<Rect>)).push(Rect {
                left: r.left,
                top: r.top,
                right: r.right,
                bottom: r.bottom,
            });
        }
        true.into()
    }
    let mut out: Vec<Rect> = Vec::new();
    // SAFETY: vedi `add`.
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(add), LPARAM(&raw mut out as isize));
    }
    // Il principale ha sempre l'origine in (0, 0).
    out.sort_by_key(|r| ((r.left, r.top) != (0, 0), r.left, r.top));
    out
}

/// Forma attuale del puntatore, con i numeri usati da ui/viewer.slint.
pub struct Cursors(Vec<(HCURSOR, u8)>);

impl Cursors {
    pub fn new() -> Self {
        let known = [
            (IDC_ARROW, 0),
            (IDC_IBEAM, 1),
            (IDC_HAND, 2),
            (IDC_SIZEWE, 3),
            (IDC_SIZENS, 4),
            (IDC_SIZENWSE, 5),
            (IDC_SIZENESW, 6),
            (IDC_SIZEALL, 7),
            (IDC_WAIT, 8),
            (IDC_CROSS, 9),
            (IDC_NO, 10),
        ];
        // SAFETY: cursori di sistema, condivisi e da non liberare.
        Self(known.iter().filter_map(|(id, n)| Some((unsafe { LoadCursorW(None, *id) }.ok()?, *n))).collect())
    }

    pub fn current(&self) -> u8 {
        let mut info = CURSORINFO { cbSize: size_of::<CURSORINFO>() as u32, ..Default::default() };
        // SAFETY: struttura inizializzata con la propria dimensione.
        if unsafe { GetCursorInfo(&mut info) }.is_err() || info.flags != CURSOR_SHOWING {
            return 0;
        }
        self.0.iter().find(|(h, _)| *h == info.hCursor).map_or(0, |(_, n)| *n)
    }
}
