//! Lettura via HTTPS con WinHTTP: usa certificati e proxy di Windows.

use std::ffi::c_void;
use windows::{
    Win32::Networking::WinHttp::*,
    core::{HSTRING, PCWSTR, w},
};

struct Handle(*mut c_void);

impl Handle {
    fn new(h: *mut c_void) -> Result<Self, String> {
        if h.is_null() { Err(windows::core::Error::from_thread().to_string()) } else { Ok(Self(h)) }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: riferimento valido creato da WinHTTP.
        unsafe {
            let _ = WinHttpCloseHandle(self.0);
        }
    }
}

/// Protocollo cifrato, nome, porta e percorso.
fn split(url: &str) -> Result<(bool, &str, u16, &str), String> {
    let (secure, rest) = match url.strip_prefix("https://") {
        Some(rest) => (true, rest),
        // In chiaro solo nelle prove.
        None if cfg!(feature = "dev") => (false, url.strip_prefix("http://").ok_or("indirizzo non valido")?),
        None => return Err("indirizzo non cifrato".into()),
    };
    let (place, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let (host, port) = match place.split_once(':') {
        Some((h, p)) => (h, p.parse().map_err(|_| "porta non valida")?),
        None => (place, if secure { 443 } else { 80 }),
    };
    if host.is_empty() || host.contains('@') {
        return Err("indirizzo non valido".into());
    }
    Ok((secure, host, port, if path.is_empty() { "/" } else { path }))
}

pub fn get(url: &str, token: &str, accept: &str, max: usize, progress: impl Fn(f32)) -> Result<Vec<u8>, String> {
    let mut url = url.to_owned();
    // La chiave va solo al primo indirizzo: GitHub poi rimanda a un archivio esterno.
    let mut headers = format!("Accept: {accept}\r\nAuthorization: Bearer {token}\r\n");
    for _ in 0..4 {
        match fetch(&url, &headers, max, &progress)? {
            Ok(body) => return Ok(body),
            Err(next) => url = next,
        }
        headers = format!("Accept: {accept}\r\n");
    }
    Err("troppi rinvii".into())
}

/// Il contenuto, oppure l'indirizzo a cui si viene rimandati.
fn fetch(url: &str, headers: &str, max: usize, progress: &impl Fn(f32)) -> Result<Result<Vec<u8>, String>, String> {
    let (secure, host, port, path) = split(url)?;
    let text = |e: windows::core::Error| e.to_string();
    // SAFETY: riferimenti chiusi da Drop in ordine inverso; ogni buffer ha la dimensione dichiarata.
    unsafe {
        let session =
            Handle::new(WinHttpOpen(w!("PIRI"), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, None, None, 0))?;
        WinHttpSetTimeouts(session.0, 15_000, 15_000, 30_000, 30_000).map_err(text)?;
        let connection = Handle::new(WinHttpConnect(session.0, &HSTRING::from(host), port, 0))?;
        let flags = if secure { WINHTTP_FLAG_SECURE } else { WINHTTP_OPEN_REQUEST_FLAGS(0) };
        let request = Handle::new(WinHttpOpenRequest(
            connection.0,
            w!("GET"),
            &HSTRING::from(path),
            None,
            None,
            std::ptr::null(),
            flags,
        ))?;
        let never = WINHTTP_OPTION_REDIRECT_POLICY_NEVER.to_ne_bytes();
        WinHttpSetOption(Some(request.0), WINHTTP_OPTION_REDIRECT_POLICY, Some(&never)).map_err(text)?;
        let headers: Vec<u16> = headers.encode_utf16().collect();
        WinHttpSendRequest(request.0, Some(&headers), None, 0, 0, 0).map_err(text)?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut()).map_err(text)?;

        let number = |what: u32| {
            let (mut value, mut size) = (0u32, 4);
            WinHttpQueryHeaders(
                request.0,
                what | WINHTTP_QUERY_FLAG_NUMBER,
                PCWSTR::null(),
                Some((&raw mut value).cast()),
                &mut size,
                std::ptr::null_mut(),
            )
            .map(|_| value)
        };
        let status = number(WINHTTP_QUERY_STATUS_CODE).map_err(text)?;
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            let mut place = vec![0u16; 8192];
            let mut size = (place.len() * 2) as u32;
            WinHttpQueryHeaders(
                request.0,
                WINHTTP_QUERY_LOCATION,
                PCWSTR::null(),
                Some(place.as_mut_ptr().cast()),
                &mut size,
                std::ptr::null_mut(),
            )
            .map_err(text)?;
            return Ok(Err(String::from_utf16_lossy(&place[..size as usize / 2])));
        }
        match status {
            200 => {}
            401 => return Err("la chiave di accesso a GitHub è scaduta o revocata".into()),
            404 => return Err("nessuna release, o chiave senza accesso al repository".into()),
            other => return Err(format!("risposta {other}")),
        }
        let total = number(WINHTTP_QUERY_CONTENT_LENGTH).unwrap_or(0) as usize;
        let mut body = Vec::with_capacity(total.min(max));
        let mut chunk = vec![0u8; 64 << 10];
        loop {
            let mut got = 0;
            WinHttpReadData(request.0, chunk.as_mut_ptr().cast(), chunk.len() as u32, &mut got).map_err(text)?;
            if got == 0 {
                break;
            }
            body.extend_from_slice(&chunk[..got as usize]);
            if body.len() > max {
                return Err("file troppo grande".into());
            }
            if total > 0 {
                progress(body.len() as f32 / total as f32);
            }
        }
        if total > 0 && body.len() != total { Err("scaricamento incompleto".into()) } else { Ok(Ok(body)) }
    }
}

#[cfg(test)]
mod tests {
    use super::split;

    #[test]
    fn addresses() {
        assert_eq!(split("https://a.b/c?d=1"), Ok((true, "a.b", 443, "/c?d=1")));
        assert_eq!(split("https://a.b:8443"), Ok((true, "a.b", 8443, "/")));
        assert!(split("https://me@evil/").is_err() && split("ftp://a").is_err());
    }
}
