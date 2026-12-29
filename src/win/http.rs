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

/// Ciò che si invia insieme alla richiesta.
pub struct Body<'a> {
    pub method: PCWSTR,
    pub kind: &'a str,
    pub data: &'a [u8],
}

/// Invia dati senza seguire rinvii. In caso di rifiuto restituisce la spiegazione del server.
#[allow(dead_code)] // usata da `pubblica`
pub fn send(url: &str, token: &str, body: Body) -> Result<Vec<u8>, String> {
    let headers = format!(
        "Accept: application/vnd.github+json\r\nAuthorization: Bearer {token}\r\nContent-Type: {}\r\n",
        body.kind
    );
    fetch(url, &headers, Some(body), 4 << 20, &|_| {})?.map_err(|_| "rinvio inatteso".into())
}

pub fn get(url: &str, token: &str, accept: &str, max: usize, progress: impl Fn(f32)) -> Result<Vec<u8>, String> {
    let mut url = url.to_owned();
    // La chiave va solo al primo indirizzo: GitHub poi rimanda a un archivio esterno.
    let mut headers = format!("Accept: {accept}\r\nAuthorization: Bearer {token}\r\n");
    for _ in 0..4 {
        match fetch(&url, &headers, None, max, &progress)? {
            Ok(body) => return Ok(body),
            Err(next) => url = next,
        }
        headers = format!("Accept: {accept}\r\n");
    }
    Err("troppi rinvii".into())
}

/// Il contenuto, oppure l'indirizzo a cui si viene rimandati.
fn fetch(
    url: &str,
    headers: &str,
    body: Option<Body>,
    max: usize,
    progress: &impl Fn(f32),
) -> Result<Result<Vec<u8>, String>, String> {
    let (secure, host, port, path) = split(url)?;
    let text = |e: windows::core::Error| e.to_string();
    // SAFETY: riferimenti chiusi da Drop in ordine inverso; ogni buffer ha la dimensione dichiarata.
    unsafe {
        let session =
            Handle::new(WinHttpOpen(w!("PIRI"), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, None, None, 0))?;
        // L'invio di un programma su una linea lenta può richiedere minuti.
        let send = if body.is_some() { 900_000 } else { 30_000 };
        WinHttpSetTimeouts(session.0, 15_000, 15_000, send, send.min(120_000)).map_err(text)?;
        let connection = Handle::new(WinHttpConnect(session.0, &HSTRING::from(host), port, 0))?;
        let flags = if secure { WINHTTP_FLAG_SECURE } else { WINHTTP_OPEN_REQUEST_FLAGS(0) };
        let request = Handle::new(WinHttpOpenRequest(
            connection.0,
            body.as_ref().map_or(w!("GET"), |b| b.method),
            &HSTRING::from(path),
            None,
            None,
            std::ptr::null(),
            flags,
        ))?;
        let never = WINHTTP_OPTION_REDIRECT_POLICY_NEVER.to_ne_bytes();
        WinHttpSetOption(Some(request.0), WINHTTP_OPTION_REDIRECT_POLICY, Some(&never)).map_err(text)?;
        let headers: Vec<u16> = headers.encode_utf16().collect();
        let data = body.as_ref().map_or(&[][..], |b| b.data);
        let (start, size) = ((!data.is_empty()).then_some(data.as_ptr().cast()), data.len() as u32);
        WinHttpSendRequest(request.0, Some(&headers), start, size, size, 0).map_err(text)?;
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
            200 | 201 => {}
            204 => return Ok(Ok(Vec::new())),
            401 => return Err("la chiave di accesso a GitHub è scaduta o revocata".into()),
            404 => return Err("nessuna release, o chiave senza accesso al repository".into()),
            other => {
                let mut why = vec![0u8; 600];
                let mut got = 0;
                let _ = WinHttpReadData(request.0, why.as_mut_ptr().cast(), why.len() as u32, &mut got);
                return Err(format!("risposta {other} {}", String::from_utf8_lossy(&why[..got as usize])));
            }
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
