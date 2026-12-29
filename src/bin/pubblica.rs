//! Pubblica la versione preparata nel ramo `pronto`: aggiunge la chiave di lettura,
//! firma e crea la release. Le chiavi restano su questo PC, cifrate da Windows.

#[cfg(windows)]
#[path = "../win/http.rs"]
mod http;
#[path = "../tail.rs"]
mod tail;

#[cfg(not(windows))]
fn main() {
    eprintln!("solo per Windows");
}

#[cfg(windows)]
fn main() {
    println!("PIRI - pubblicazione\n");
    if let Err(e) = windows_only::run() {
        println!("\nNon riuscita: {e}");
    }
    println!("\nPremi Invio per chiudere.");
    let _ = std::io::stdin().read_line(&mut String::new());
}

#[cfg(windows)]
mod windows_only {
    use crate::{http, http::Body, tail};
    use ed25519_dalek::{Signer, SigningKey, pkcs8::DecodePrivateKey};
    use serde::{Deserialize, Serialize};
    use std::{fs, io::Write, path::PathBuf};
    use windows::{
        Win32::{
            Foundation::{HLOCAL, LocalFree},
            Security::Cryptography::*,
            System::Console::*,
        },
        core::w,
    };

    #[derive(Serialize, Deserialize)]
    struct Keys {
        read: String,
        write: String,
        sign: String,
    }

    #[derive(Deserialize)]
    struct Release {
        id: u64,
        upload_url: String,
        #[serde(default)]
        html_url: String,
    }

    fn api() -> String {
        #[cfg(feature = "dev")]
        if let Ok(a) = std::env::var("PIRI_API_URL") {
            return a;
        }
        "https://api.github.com/repos/TopolinoCamperino/piri".into()
    }

    pub fn run() -> Result<(), String> {
        let keys = match load() {
            Some(k) => k,
            None => ask()?,
        };
        publish(&keys).map_err(|e| {
            // Token scaduto, sbagliato o con permessi insufficienti: va reinserito.
            if ["chiave di accesso", "chiave senza accesso", "risposta 403"].iter().any(|k| e.contains(k)) {
                let _ = fs::remove_file(path());
                return format!("{e}\nRiapri il programma per inserire di nuovo le chiavi.");
            }
            e
        })
    }

    fn publish(keys: &Keys) -> Result<(), String> {
        let signer = signer(&keys.sign)?;
        let api = api();
        let raw = |name: &str, max, progress: &dyn Fn(f32)| {
            let url = format!("{api}/contents/{name}?ref=pronto");
            http::get(&url, &keys.write, "application/vnd.github.raw", max, progress)
        };

        // La chiave destinata ai PC deve funzionare: scoprirlo dopo significherebbe aggiornarli a mano.
        http::get(&format!("{api}/releases"), &keys.read, "application/vnd.github+json", 32 << 20, |_| {})
            .map_err(|e| format!("token di sola lettura: {e}"))?;
        let version = raw("versione.txt", 100, &|_| {}).map_err(|e| format!("token di pubblicazione: {e}"))?;
        let version = String::from_utf8_lossy(&version).trim().to_owned();

        print!("Versione pronta: {version}. Pubblicarla per tutti i tuoi PC? [s/N] ");
        if !line()?.eq_ignore_ascii_case("s") {
            return Err("annullata".into());
        }
        println!("Scaricamento...");
        let mut program = raw("PIRI.exe", 100 << 20, &|_| {})?;
        if !program.starts_with(b"MZ") || tail::read(&program).is_some() {
            return Err("il programma pronto non è valido".into());
        }
        tail::add(&mut program, &keys.read);
        let signature = signer.sign(&tail::message(&version, &program)).to_bytes();

        println!("Caricamento...");
        // Bozza finché non è completa: i PC non vedono mai una release a metà.
        let json = |v: serde_json::Value| v.to_string().into_bytes();
        let draft = json(serde_json::json!({
            "tag_name": format!("v{version}"), "name": format!("PIRI {version}"), "draft": true,
        }));
        if http::get(&format!("{api}/releases/tags/v{version}"), &keys.write, "application/json", 4 << 20, |_| {})
            .is_ok()
        {
            return Err(format!("la versione {version} è già pubblicata"));
        }
        let kind = "application/json";
        let made = http::send(&format!("{api}/releases"), &keys.write, Body { method: w!("POST"), kind, data: &draft })?;
        let made: Release = serde_json::from_slice(&made).map_err(|e| e.to_string())?;
        let place = format!("{api}/releases/{}", made.id);
        let finish = || -> Result<Release, String> {
            let upload = made.upload_url.split('{').next().unwrap_or_default();
            for (name, data) in [("PIRI.exe", &program[..]), ("PIRI.exe.sig", &signature[..])] {
                let kind = "application/octet-stream";
                http::send(&format!("{upload}?name={name}"), &keys.write, Body { method: w!("POST"), kind, data })?;
            }
            let public = json(serde_json::json!({ "draft": false, "make_latest": "true" }));
            let done = http::send(&place, &keys.write, Body { method: w!("PATCH"), kind, data: &public })?;
            serde_json::from_slice(&done).map_err(|e| e.to_string())
        };
        match finish() {
            Ok(r) => {
                println!("\nPubblicata: {}", r.html_url);
                println!("I PC con PIRI sempre raggiungibile si aggiornano entro un giorno.");
                Ok(())
            }
            Err(e) => {
                let _ = http::send(&place, &keys.write, Body { method: w!("DELETE"), kind, data: &[] });
                Err(e)
            }
        }
    }

    fn signer(pem: &str) -> Result<SigningKey, String> {
        let key = SigningKey::from_pkcs8_pem(pem.trim()).map_err(|_| "il file della firma non è valido")?;
        #[cfg(feature = "dev")]
        if std::env::var_os("PIRI_API_URL").is_some() {
            return Ok(key);
        }
        if key.verifying_key().as_bytes() != include_bytes!("../firma.pub") {
            return Err("questa firma non è quella che i PC si aspettano".into());
        }
        Ok(key)
    }

    // ---- Chiavi ----------------------------------------------------------------------------

    fn ask() -> Result<Keys, String> {
        println!("Prima configurazione. Ciò che incolli non viene mostrato (tasto destro per incollare).\n");
        print!("1. Token di SOLA LETTURA, che finisce dentro PIRI: ");
        let read = secret()?;
        print!("2. Token di PUBBLICAZIONE (Contents: Read and write), resta solo qui: ");
        let write = secret()?;
        if read.is_empty() || write.is_empty() {
            return Err("servono entrambi i token".into());
        }
        if read == write {
            return Err("i due token devono essere diversi: quello dentro PIRI non deve poter scrivere".into());
        }
        print!("3. Trascina qui il file PIRI_SIGNING_KEY.txt e premi Invio: ");
        let file = line()?;
        let sign = fs::read_to_string(file.trim_matches('"')).map_err(|e| format!("file della firma: {e}"))?;
        signer(&sign)?;
        let keys = Keys { read, write, sign };
        save(&keys)?;
        println!("Chiavi salvate, cifrate per il tuo utente Windows.\n");
        Ok(keys)
    }

    fn line() -> Result<String, String> {
        let _ = std::io::stdout().flush();
        let mut s = String::new();
        std::io::stdin().read_line(&mut s).map_err(|e| e.to_string())?;
        Ok(s.trim().to_owned())
    }

    fn secret() -> Result<String, String> {
        // SAFETY: riferimento standard della console; la modalità viene ripristinata.
        unsafe {
            let input = GetStdHandle(STD_INPUT_HANDLE).map_err(|e| e.to_string())?;
            let mut mode = CONSOLE_MODE(0);
            let console = GetConsoleMode(input, &mut mode).is_ok();
            if console {
                let _ = SetConsoleMode(input, mode & !ENABLE_ECHO_INPUT);
            }
            let s = line();
            if console {
                let _ = SetConsoleMode(input, mode);
            }
            let s = s?;
            println!("{}", if s.is_empty() { "vuoto" } else { "ricevuto" });
            Ok(s)
        }
    }

    fn path() -> PathBuf {
        PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join("PIRI").join("pubblica.dat")
    }

    fn save(keys: &Keys) -> Result<(), String> {
        let data = protect(&serde_json::to_vec(keys).map_err(|e| e.to_string())?, true).ok_or("cifratura non riuscita")?;
        let path = path();
        fs::create_dir_all(path.parent().unwrap()).and_then(|_| fs::write(path, data)).map_err(|e| e.to_string())
    }

    fn load() -> Option<Keys> {
        serde_json::from_slice(&protect(&fs::read(path()).ok()?, false)?).ok()
    }

    /// Cifra o decifra con la chiave dell'utente Windows (DPAPI).
    fn protect(data: &[u8], lock: bool) -> Option<Vec<u8>> {
        let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr().cast_mut() };
        let mut out = CRYPT_INTEGER_BLOB::default();
        // SAFETY: `input` è solo letto; `out` è allocato da Windows e va liberato con LocalFree.
        unsafe {
            if lock {
                CryptProtectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out).ok()?;
            } else {
                CryptUnprotectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out).ok()?;
            }
            let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
            LocalFree(Some(HLOCAL(out.pbData.cast())));
            Some(v)
        }
    }
}
