//! Invio e ricezione di file e cartelle su una connessione dedicata.
//!
//! Formato: totale (8 byte), poi per ogni voce tipo (1 file, 2 cartella), nome con `/`,
//! dimensione e contenuto; infine 0. Chi riceve risponde 1 quando tutto è su disco.

use std::{
    collections::HashMap,
    fs::{self, File},
    io::{self, Read, Write},
    net::TcpStream,
    path::{Path, PathBuf},
    time::Duration,
};

const CHUNK: usize = 64 << 10;

/// Riceve byte fatti e totali; falso per fermare tutto.
type Watch<'a> = &'a mut dyn FnMut(u64, u64) -> bool;

pub fn prepare(stream: &TcpStream) -> io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(30)))?;
    stream.set_write_timeout(Some(Duration::from_secs(30)))
}

fn bad(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what)
}

fn stopped() -> io::Error {
    io::Error::other("interrotto")
}

struct Entry {
    path: PathBuf,
    name: String,
    /// `None` per le cartelle.
    size: Option<u64>,
}

fn collect(path: &Path, name: String, out: &mut Vec<Entry>) -> io::Result<()> {
    let meta = fs::metadata(path)?;
    if !meta.is_dir() {
        out.push(Entry { path: path.into(), name, size: Some(meta.len()) });
        return Ok(());
    }
    out.push(Entry { path: path.into(), name: name.clone(), size: None });
    for item in fs::read_dir(path)? {
        let item = item?;
        // I collegamenti dentro le cartelle si saltano: potrebbero portare ovunque o in tondo.
        if !item.file_type()?.is_symlink() {
            collect(&item.path(), format!("{name}/{}", item.file_name().to_string_lossy()), out)?;
        }
    }
    Ok(())
}

/// Byte totali di file e cartelle.
pub fn size(paths: &[PathBuf]) -> io::Result<u64> {
    let mut entries = Vec::new();
    for p in paths {
        collect(p, String::new(), &mut entries)?;
    }
    Ok(entries.iter().filter_map(|e| e.size).sum())
}

/// Restituisce il numero di file inviati.
pub fn send(stream: &mut (impl Read + Write), paths: &[PathBuf], watch: Watch) -> io::Result<usize> {
    let mut entries = Vec::new();
    for p in paths {
        let name = p.file_name().ok_or_else(|| bad("percorso senza nome"))?;
        collect(p, name.to_string_lossy().into_owned(), &mut entries)?;
    }
    let total = entries.iter().filter_map(|e| e.size).sum::<u64>();
    stream.write_all(&total.to_le_bytes())?;
    let (mut done, mut files) = (0, 0);
    let mut buf = vec![0; CHUNK];
    for e in &entries {
        let len = u16::try_from(e.name.len()).map_err(|_| bad("nome troppo lungo"))?;
        stream.write_all(&[if e.size.is_some() { 1 } else { 2 }])?;
        stream.write_all(&len.to_le_bytes())?;
        stream.write_all(e.name.as_bytes())?;
        stream.write_all(&e.size.unwrap_or(0).to_le_bytes())?;
        let Some(mut left) = e.size else { continue };
        let mut file = File::open(&e.path)?;
        while left > 0 {
            let n = file.read(&mut buf[..left.min(CHUNK as u64) as usize])?;
            if n == 0 {
                return Err(bad("il file si è accorciato durante l'invio"));
            }
            stream.write_all(&buf[..n])?;
            left -= n as u64;
            done += n as u64;
            if !watch(done, total) {
                return Err(stopped());
            }
        }
        files += 1;
    }
    stream.write_all(&[0])?;
    let mut ok = [0];
    stream.read_exact(&mut ok)?;
    if ok[0] == 1 { Ok(files) } else { Err(bad("ricezione non riuscita")) }
}

/// Un nome ricevuto è accettato solo se resta dentro la cartella e Windows non lo reinterpreta.
fn parts(name: &str) -> io::Result<Vec<&str>> {
    let fine = |p: &&str| {
        let stem = p.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
        let port = stem.strip_prefix("COM").or(stem.strip_prefix("LPT"));
        let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
            || port.is_some_and(|n| n.chars().count() == 1 && "0123456789¹²³".contains(n));
        !p.is_empty()
            && p.encode_utf16().count() <= 240
            && !p.ends_with(['.', ' '])
            && !p.contains(|c: char| c < ' ' || "<>:\"/\\|?*".contains(c))
            && !reserved
    };
    let all: Vec<_> = name.split('/').collect();
    if all.iter().all(|p| fine(p)) { Ok(all) } else { Err(bad("nome di file non ammesso")) }
}

/// "foto.jpg" diventa "foto (2).jpg" se esiste già: non si sovrascrive mai nulla.
fn unused(folder: &Path, name: &str) -> String {
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => name.split_at(i),
        _ => (name, ""),
    };
    let mut candidate = name.to_owned();
    let mut n = 2;
    while folder.join(&candidate).symlink_metadata().is_ok() {
        candidate = format!("{stem} ({n}){ext}");
        n += 1;
    }
    candidate
}

/// Cancella il file incompleto se la ricezione non arriva in fondo.
struct Partial(PathBuf);
impl Drop for Partial {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// Salva in `folder` e restituisce il numero di file ricevuti.
pub fn receive(stream: &mut (impl Read + Write), folder: &Path, watch: Watch) -> io::Result<usize> {
    let mut eight = [0; 8];
    stream.read_exact(&mut eight)?;
    let total = u64::from_le_bytes(eight);
    // Il primo pezzo di ogni percorso è nuovo, quindi tutto finisce in cartelle create qui.
    let mut roots: HashMap<String, String> = HashMap::new();
    let (mut done, mut files) = (0u64, 0);
    let mut buf = vec![0; CHUNK];
    loop {
        let mut kind = [0];
        stream.read_exact(&mut kind)?;
        if kind[0] == 0 {
            break;
        }
        let mut len = [0; 2];
        stream.read_exact(&mut len)?;
        let mut name = vec![0; u16::from_le_bytes(len) as usize];
        stream.read_exact(&mut name)?;
        let name = String::from_utf8(name).map_err(|_| bad("nome di file non ammesso"))?;
        stream.read_exact(&mut eight)?;
        let mut left = u64::from_le_bytes(eight);

        let parts = parts(&name)?;
        let (first, rest) = (parts[0], &parts[1..]);
        if rest.is_empty() {
            roots.insert(first.into(), unused(folder, first));
        }
        let root = roots.get(first).ok_or_else(|| bad("file fuori dalla sua cartella"))?;
        let path = rest.iter().fold(folder.join(root), |p, r| p.join(r));
        match kind[0] {
            1 => {
                let mut part = path.clone().into_os_string();
                part.push(".piri");
                let part = PathBuf::from(part);
                let mut file = File::options().write(true).create_new(true).open(&part)?;
                let guard = Partial(part);
                while left > 0 {
                    let n = stream.read(&mut buf[..left.min(CHUNK as u64) as usize])?;
                    if n == 0 {
                        return Err(io::ErrorKind::UnexpectedEof.into());
                    }
                    file.write_all(&buf[..n])?;
                    left -= n as u64;
                    done += n as u64;
                    if !watch(done, total) {
                        return Err(stopped());
                    }
                }
                drop(file);
                if path.symlink_metadata().is_ok() {
                    return Err(bad("nome ripetuto"));
                }
                fs::rename(&guard.0, &path)?;
                files += 1;
            }
            2 if left == 0 => fs::create_dir(&path)?,
            _ => return Err(bad("voce sconosciuta")),
        }
    }
    stream.write_all(&[1])?;
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    fn folder(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("piri-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn pair() -> (TcpStream, TcpStream) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let a = TcpStream::connect(l.local_addr().unwrap()).unwrap();
        (a, l.accept().unwrap().0)
    }

    #[test]
    fn files_and_folders_arrive_identical_without_overwriting() {
        let (from, to) = (folder("da"), folder("a"));
        let big: Vec<u8> = (0..3_000_000u32).map(|i| (i * 7 >> 3) as u8).collect();
        fs::write(from.join("grande.bin"), &big).unwrap();
        fs::write(from.join("vuoto"), "").unwrap();
        fs::create_dir_all(from.join("cartella.d/dentro/vuota")).unwrap();
        fs::write(from.join("cartella.d/dentro/è.txt"), "ciao").unwrap();
        fs::write(to.join("grande.bin"), "già qui").unwrap();
        fs::create_dir(to.join("cartella.d")).unwrap();

        let (mut a, mut b) = pair();
        let (t, dest) = (from.clone(), to.clone());
        let sender = std::thread::spawn(move || {
            send(&mut a, &["grande.bin", "vuoto", "cartella.d"].map(|n| t.join(n)), &mut |_, _| true)
        });
        let mut seen = (0, 0);
        let got = receive(&mut b, &dest, &mut |d, t| {
            seen = (d, t);
            true
        });
        assert_eq!((got.unwrap(), sender.join().unwrap().unwrap()), (3, 3));
        assert_eq!(seen, (3_000_004, 3_000_004));
        assert_eq!(fs::read(to.join("grande.bin")).unwrap(), "già qui".as_bytes());
        assert_eq!(fs::read(to.join("grande (2).bin")).unwrap(), big);
        assert_eq!(fs::read(to.join("cartella (2).d/dentro/è.txt")).unwrap(), b"ciao");
        assert!(to.join("cartella (2).d/dentro/vuota").is_dir() && to.join("vuoto").exists());
        fs::remove_dir_all(from).unwrap();
        fs::remove_dir_all(to).unwrap();
    }

    #[test]
    fn stopping_leaves_no_partial_file() {
        let (from, to) = (folder("stop-da"), folder("stop-a"));
        fs::write(from.join("x"), vec![1; 5_000_000]).unwrap();
        let (mut a, mut b) = pair();
        let f = from.join("x");
        let sender = std::thread::spawn(move || send(&mut a, &[f], &mut |_, _| true));
        assert!(receive(&mut b, &to, &mut |d, _| d < 1_000_000).is_err());
        drop(b);
        assert!(sender.join().unwrap().is_err());
        assert_eq!(fs::read_dir(&to).unwrap().count(), 0);
        fs::remove_dir_all(from).unwrap();
        fs::remove_dir_all(to).unwrap();
    }

    #[test]
    fn dangerous_names_are_refused() {
        for n in [
            "", "..", "../x", "a/../b", "/etc/x", "a//b", "C:x", "a\\b", "x:flusso", "nul", "NUL.txt",
            "com1.log", "LPT¹", "punto.", "spazio ", "a\nb", "con .txt",
        ] {
            assert!(parts(n).is_err(), "{n:?} non deve passare");
        }
        for n in ["a", "a/b c/d.txt", ".gitignore", "console.log", "COM10", "è 🙂.png", "a..b"] {
            assert!(parts(n).is_ok(), "{n:?} deve passare");
        }
    }

    #[test]
    fn a_file_cannot_enter_a_folder_that_was_not_sent() {
        let to = folder("estranea");
        fs::create_dir(to.join("mia")).unwrap();
        let (mut a, mut b) = pair();
        let mut raw = vec![0u8; 8];
        raw.push(1);
        raw.extend(5u16.to_le_bytes());
        raw.extend(b"mia/x");
        raw.extend(0u64.to_le_bytes());
        a.write_all(&raw).unwrap();
        assert!(receive(&mut b, &to, &mut |_, _| true).is_err());
        assert_eq!(fs::read_dir(to.join("mia")).unwrap().count(), 0);
        fs::remove_dir_all(to).unwrap();
    }
}
