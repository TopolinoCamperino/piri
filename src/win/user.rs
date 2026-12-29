//! Il servizio ha tutti i permessi: per i file prende quelli di chi usa il PC,
//! così non legge né scrive nulla che quella persona non potrebbe.

use super::service::is_agent;
use std::{io, path::PathBuf};
use windows::Win32::{
    Foundation::{CloseHandle, HANDLE},
    Security::{ImpersonateLoggedOnUser, RevertToSelf},
    System::Com::CoTaskMemFree,
    UI::Shell::{FOLDERID_Downloads, KF_FLAG_DEFAULT, SHGetKnownFolderPath},
};

mod sys {
    use windows::{Win32::Foundation::HANDLE, core::BOOL};
    windows::core::link!("wtsapi32.dll" "system" fn WTSQueryUserToken(session: u32, token: *mut HANDLE) -> BOOL);
    windows::core::link!("kernel32.dll" "system" fn ProcessIdToSessionId(process: u32, session: *mut u32) -> BOOL);
}

pub struct AsUser(Option<HANDLE>);

pub fn enter() -> io::Result<AsUser> {
    if !is_agent() {
        return Ok(AsUser(None));
    }
    // SAFETY: puntatori a variabili locali; il token è chiuso da Drop o qui in caso di errore.
    unsafe {
        let mut session = 0;
        sys::ProcessIdToSessionId(std::process::id(), &mut session).ok()?;
        let mut token = HANDLE::default();
        sys::WTSQueryUserToken(session, &mut token).ok()?;
        if let Err(e) = ImpersonateLoggedOnUser(token) {
            let _ = CloseHandle(token);
            return Err(e.into());
        }
        Ok(AsUser(Some(token)))
    }
}

impl AsUser {
    pub fn downloads(&self) -> io::Result<PathBuf> {
        // SAFETY: la stringa restituita va liberata con CoTaskMemFree.
        unsafe {
            let p = SHGetKnownFolderPath(&FOLDERID_Downloads, KF_FLAG_DEFAULT, self.0)?;
            let path = p.to_string();
            CoTaskMemFree(Some(p.0 as _));
            path.map(PathBuf::from).map_err(io::Error::other)
        }
    }
}

impl Drop for AsUser {
    fn drop(&mut self) {
        if let Some(token) = self.0 {
            // SAFETY: token aperto in `enter`.
            unsafe {
                if RevertToSelf().is_err() {
                    // Mai proseguire con l'identità sbagliata.
                    std::process::abort();
                }
                let _ = CloseHandle(token);
            }
        }
    }
}
