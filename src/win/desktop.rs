//! La schermata di blocco e le finestre UAC stanno su un desktop separato, accessibile
//! solo al servizio. I thread che catturano o inviano input si spostano su quello attivo.

use std::cell::Cell;
use windows::Win32::{
    Foundation::{GENERIC_ALL, HANDLE},
    System::{StationsAndDesktops::*, Threading::GetCurrentThreadId},
};

thread_local!(static HELD: Cell<Option<HDESK>> = const { Cell::new(None) });

fn name(desk: HDESK) -> Vec<u16> {
    let mut buf = [0u16; 64];
    let mut len = 0;
    // SAFETY: `buf` è lungo quanto dichiarato.
    unsafe {
        let _ = GetUserObjectInformationW(
            HANDLE(desk.0),
            UOI_NAME,
            Some(buf.as_mut_ptr().cast()),
            size_of_val(&buf) as u32,
            Some(&mut len),
        );
    }
    buf.into_iter().take_while(|c| *c != 0).collect()
}

/// Vero se il thread si è spostato. Fuori dal servizio non fa nulla.
pub fn follow() -> bool {
    if !super::service::is_agent() {
        return false;
    }
    // SAFETY: questi thread non possiedono finestre né ganci; ogni desktop aperto viene chiuso.
    unsafe {
        let Ok(input) = OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_ACCESS_FLAGS(GENERIC_ALL.0))
        else {
            return false;
        };
        let here = GetThreadDesktop(GetCurrentThreadId()).map(name).unwrap_or_default();
        if here == name(input) || SetThreadDesktop(input).is_err() {
            let _ = CloseDesktop(input);
            return false;
        }
        if let Some(old) = HELD.replace(Some(input)) {
            let _ = CloseDesktop(old);
        }
        true
    }
}
