//! Aggiornamenti dalle release del repository privato.
//!
//! La chiave di accesso (sola lettura) serve a scaricare, non a fidarsi: si installa soltanto
//! un programma firmato con la chiave di PIRI, e la firma comprende il numero di versione.

use crate::{sys::http, tail};
use ed25519_dalek::{Signature, VerifyingKey};
use serde::Deserialize;
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    sync::OnceLock,
};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const LATEST: &str = "https://api.github.com/repos/TopolinoCamperino/piri/releases/latest";
const PROGRAM: &str = "PIRI.exe";
const SIGNATURE: &str = "PIRI.exe.sig";
const MAX_PROGRAM: usize = 100 << 20;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Update {
    pub version: String,
    program: String,
    signature: String,
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    url: String,
}

/// Presente solo nei programmi passati da `pubblica`, che la aggiunge in coda al file.
fn token() -> Option<&'static str> {
    static TOKEN: OnceLock<Option<String>> = OnceLock::new();
    TOKEN
        .get_or_init(|| {
            let mut file = File::open(std::env::current_exe().ok()?).ok()?;
            let from = file.metadata().ok()?.len().saturating_sub(1024);
            file.seek(SeekFrom::Start(from)).ok()?;
            let mut end = Vec::new();
            file.read_to_end(&mut end).ok()?;
            tail::read(&end).map(str::to_owned)
        })
        .as_deref()
        .or(cfg!(feature = "dev").then_some("prova"))
}

pub fn enabled() -> bool {
    token().is_some()
}

fn numbers(version: &str) -> Option<[u32; 3]> {
    let mut parts = version.split('.').map(|p| p.parse().ok());
    let all = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(all)
}

pub fn newer(version: &str, than: &str) -> bool {
    matches!((numbers(version), numbers(than)), (Some(a), Some(b)) if a > b)
}

fn choose(json: &[u8], current: &str) -> Result<Option<Update>, String> {
    let release: Release = serde_json::from_slice(json).map_err(|e| e.to_string())?;
    let version = release.tag_name.strip_prefix('v').unwrap_or(&release.tag_name);
    if !newer(version, current) {
        return Ok(None);
    }
    let find = |name| release.assets.iter().find(|a| a.name == name).map(|a| a.url.clone());
    match (find(PROGRAM), find(SIGNATURE)) {
        (Some(program), Some(signature)) => {
            Ok(Some(Update { version: version.into(), program, signature }))
        }
        _ => Err(format!("la release {version} non contiene programma e firma")),
    }
}

/// La versione più recente, se è successiva a questa.
pub fn check() -> Result<Option<Update>, String> {
    let token = token().ok_or("aggiornamenti non configurati")?;
    #[cfg(feature = "dev")]
    let address = std::env::var("PIRI_UPDATE_URL").unwrap_or(LATEST.into());
    #[cfg(not(feature = "dev"))]
    let address = LATEST;
    choose(&http::get(&address, token, "application/vnd.github+json", 4 << 20, |_| {})?, VERSION)
}

/// Scarica il programma e lo restituisce solo se la firma è valida.
pub fn download(update: &Update, progress: impl Fn(f32)) -> Result<Vec<u8>, String> {
    let token = token().ok_or("aggiornamenti non configurati")?;
    let raw = "application/octet-stream";
    let signature = http::get(&update.signature, token, raw, 1024, |_| {})?;
    let program = http::get(&update.program, token, raw, MAX_PROGRAM, progress)?;
    verify(&key(), &update.version, &program, &signature)?;
    Ok(program)
}

fn key() -> [u8; 32] {
    #[cfg(feature = "dev")]
    if let Some(k) = std::env::var("PIRI_UPDATE_KEY").ok().and_then(|p| std::fs::read(p).ok()) {
        return k.try_into().unwrap();
    }
    *include_bytes!("firma.pub")
}

fn verify(key: &[u8; 32], version: &str, program: &[u8], signature: &[u8]) -> Result<(), String> {
    let bad = |_| "firma dell'aggiornamento non valida".to_owned();
    let message = tail::message(version, program);
    VerifyingKey::from_bytes(key)
        .map_err(bad)?
        .verify_strict(&message, &Signature::from_slice(signature).map_err(bad)?)
        .map_err(bad)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    #[test]
    fn only_later_versions_count() {
        assert!(newer("0.10.0", "0.9.9") && newer("1.0.0", "0.99.0"));
        for v in ["0.2.0", "0.1.9", "0.3", "0.3.0.1", "", "x.y.z", "0.3.0-beta"] {
            assert!(!newer(v, "0.2.0"), "{v}");
        }
    }

    #[test]
    fn releases_are_read_and_incomplete_ones_refused() {
        let json = |tag: &str, names: &[&str]| {
            let assets: Vec<_> =
                names.iter().map(|n| format!(r#"{{"name":"{n}","url":"https://x/{n}"}}"#)).collect();
            format!(r#"{{"tag_name":"{tag}","assets":[{}]}}"#, assets.join(",")).into_bytes()
        };
        let both = [PROGRAM, SIGNATURE];
        let u = choose(&json("v0.4.0", &both), "0.3.0").unwrap().unwrap();
        assert_eq!((u.version.as_str(), u.program.as_str()), ("0.4.0", "https://x/PIRI.exe"));
        assert_eq!(choose(&json("v0.3.0", &both), "0.3.0"), Ok(None));
        assert!(choose(&json("v0.4.0", &[PROGRAM]), "0.3.0").is_err());
        assert!(choose(br#"{"message":"Bad credentials"}"#, "0.3.0").is_err());
    }

    #[test]
    fn the_signature_covers_program_and_version() {
        let k = SigningKey::from_bytes(&[7; 32]);
        let public = k.verifying_key().to_bytes();
        let good = k.sign(b"PIRI-update\x000.4.0\0programma").to_bytes();
        assert!(verify(&public, "0.4.0", b"programma", &good).is_ok());
        assert!(verify(&public, "0.5.0", b"programma", &good).is_err());
        assert!(verify(&public, "0.4.0", b"programmA", &good).is_err());
        assert!(verify(&[1; 32], "0.4.0", b"programma", &good).is_err());
        assert!(verify(&public, "0.4.0", b"programma", &good[..63]).is_err());
        assert!(VerifyingKey::from_bytes(include_bytes!("firma.pub")).is_ok());
    }
}
