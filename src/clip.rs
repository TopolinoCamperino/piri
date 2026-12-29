//! Appunti condivisi: testo, immagini e file copiati su un PC arrivano a quelli collegati.
//! Il testo viaggia nella sessione; immagini e file su una connessione propria.

use crate::{
    protocol::{MAX_TEXT, bad},
    sys::clipboard,
    transfer,
};
use flate2::{Compression, read::ZlibDecoder, write::ZlibEncoder};
use std::{
    collections::HashMap,
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex, MutexGuard, Once},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// Oltre queste dimensioni non si copia da sé: per i file restano i pulsanti di invio.
pub const MAX_FILES: u64 = 500 << 20;
pub const MAX_IMAGE: usize = 128 << 20;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Content {
    Text(String),
    /// Immagine come la tiene Windows (CF_DIB).
    Image(Vec<u8>),
    Files(Vec<PathBuf>),
}

impl Content {
    fn fits(&self) -> bool {
        match self {
            Content::Text(t) => !t.is_empty() && t.len() <= MAX_TEXT,
            Content::Image(i) => !i.is_empty() && i.len() <= MAX_IMAGE,
            Content::Files(f) => !f.is_empty(),
        }
    }

    /// Riconosce lo stesso contenuto, per non rimandarlo avanti e indietro.
    fn print(&self) -> u64 {
        let mut h = DefaultHasher::new();
        match self {
            Content::Text(t) => (0, t).hash(&mut h),
            Content::Image(i) => (1, i).hash(&mut h),
            Content::Files(f) => {
                2.hash(&mut h);
                for p in f {
                    let meta = fs::metadata(p).ok();
                    (p, meta.as_ref().map(|m| (m.len(), m.modified().ok()))).hash(&mut h);
                }
            }
        }
        h.finish()
    }
}

/// Riceve il contenuto e il numero della copia a cui appartiene. Non deve fermarsi.
type Sink = Box<dyn Fn(&Content, u64) + Send>;

#[derive(Default)]
struct Hub {
    sinks: HashMap<u64, Sink>,
    next: u64,
    /// L'ultimo contenuto in comune, per non rimandarlo a chi lo ha appena inviato.
    last: Option<u64>,
    /// Numero dell'ultima copia: un trasferimento di una copia precedente va abbandonato.
    copy: u64,
}

impl Hub {
    fn add(&mut self, sink: Sink) -> u64 {
        self.next += 1;
        self.sinks.insert(self.next, sink);
        self.next
    }

    /// Lo inoltra a tutti tranne `from`. Falso se era già quello in comune.
    fn spread(&mut self, from: Option<u64>, content: &Content) -> bool {
        if !content.fits() {
            return false;
        }
        let print = content.print();
        if self.last == Some(print) {
            return false;
        }
        self.last = Some(print);
        self.forward(from, content);
        true
    }

    fn forward(&mut self, from: Option<u64>, content: &Content) {
        self.copy += 1;
        let copy = self.copy;
        self.sinks.iter().filter(|(id, _)| Some(**id) != from).for_each(|(_, s)| s(content, copy));
    }
}

static HUB: LazyLock<Mutex<Hub>> = LazyLock::new(Default::default);

fn hub() -> MutexGuard<'static, Hub> {
    HUB.lock().unwrap()
}

/// Numero dell'ultima copia.
pub fn latest() -> u64 {
    hub().copy
}

/// Annuncia una copia più recente, anche se il contenuto deve ancora arrivare.
pub fn newer() -> u64 {
    let mut hub = hub();
    hub.copy += 1;
    hub.copy
}

/// Mette negli appunti ciò che è arrivato dal collegamento `from`, se nel frattempo
/// (da quando gli appunti erano al numero `seen`) qui non è stato copiato altro.
pub fn arrived(from: u64, content: Content, seen: u32) -> bool {
    // Il lucchetto resta chiuso finché `last` è aggiornato, così chi osserva non lo rimanda.
    let mut hub = hub();
    if clipboard::sequence() != seen || !clipboard::set(&content) {
        return false;
    }
    // Riletto: Windows può restituirlo con qualche byte in più.
    let back = clipboard::content().unwrap_or_else(|| content.clone());
    hub.last = Some(back.print());
    // Agli altri collegati, per chi controlla più PC insieme.
    hub.forward(Some(from), &back);
    true
}

/// Un collegamento agli appunti; si stacca quando viene lasciato.
pub struct Link(u64);

impl Link {
    pub fn id(&self) -> u64 {
        self.0
    }

    /// Testo arrivato nella sessione.
    pub fn received(&self, text: String) {
        let content = Content::Text(text);
        if hub().spread(Some(self.0), &content) {
            clipboard::set(&content);
        }
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        hub().sinks.remove(&self.0);
    }
}

/// Con `greet` invia subito ciò che è già copiato su questo PC.
pub fn attach(greet: bool, send: impl Fn(&Content, u64) + Send + 'static) -> Link {
    static START: Once = Once::new();
    START.call_once(|| {
        thread::spawn(watch);
    });
    if greet && let Some(content) = clipboard::content().filter(Content::fits) {
        send(&content, latest());
    }
    Link(hub().add(Box::new(send)))
}

fn watch() {
    let mut seen = clipboard::sequence();
    loop {
        thread::sleep(Duration::from_millis(250));
        let now = clipboard::sequence();
        if now == seen {
            continue;
        }
        seen = now;
        if hub().sinks.is_empty() {
            continue;
        }
        if let Some(content) = clipboard::content() {
            hub().spread(None, &content);
        }
    }
}

/// Riceve byte fatti e totali; falso per fermare tutto.
type Watch<'a> = &'a mut dyn FnMut(u64, u64) -> bool;

const CHUNK: usize = 64 << 10;

/// Invia un'immagine o dei file sulla connessione dedicata; `None` se non c'è nulla.
pub fn send(stream: &mut (impl Read + Write), content: Option<&Content>, watch: Watch) -> io::Result<()> {
    match content {
        Some(Content::Image(image)) if image.len() <= MAX_IMAGE => {
            let mut zip = ZlibEncoder::new(Vec::new(), Compression::fast());
            zip.write_all(image)?;
            let data = zip.finish()?;
            stream.write_all(&[1])?;
            stream.write_all(&(image.len() as u32).to_le_bytes())?;
            stream.write_all(&(data.len() as u32).to_le_bytes())?;
            let mut done = 0;
            for chunk in data.chunks(CHUNK) {
                stream.write_all(chunk)?;
                done += chunk.len() as u64;
                if !watch(done, data.len() as u64) {
                    return Err(io::Error::other("interrotto"));
                }
            }
            let mut ok = [0];
            stream.read_exact(&mut ok)?;
            if ok[0] == 1 { Ok(()) } else { Err(bad("ricezione non riuscita")) }
        }
        Some(Content::Files(paths)) => {
            stream.write_all(&[2])?;
            transfer::send(stream, paths, watch).map(drop)
        }
        _ => stream.write_all(&[0]),
    }
}

/// Riceve ciò che invia `send`; i file finiscono in una cartella nuova dentro `base`.
pub fn receive(stream: &mut (impl Read + Write), base: &Path, watch: Watch) -> io::Result<Option<Content>> {
    let mut kind = [0];
    stream.read_exact(&mut kind)?;
    match kind[0] {
        0 => Ok(None),
        1 => {
            let mut four = [0; 4];
            stream.read_exact(&mut four)?;
            let size = u32::from_le_bytes(four) as usize;
            stream.read_exact(&mut four)?;
            let packed = u32::from_le_bytes(four) as usize;
            // Un po' di margine: i dati già compressi possono crescere.
            if size > MAX_IMAGE || packed > MAX_IMAGE + (1 << 20) {
                return Err(bad("immagine troppo grande"));
            }
            let mut data = vec![0; packed];
            let mut done = 0;
            for chunk in data.chunks_mut(CHUNK) {
                stream.read_exact(chunk)?;
                done += chunk.len() as u64;
                if !watch(done, packed as u64) {
                    return Err(io::Error::other("interrotto"));
                }
            }
            let mut image = Vec::new();
            ZlibDecoder::new(data.as_slice()).take(size as u64 + 1).read_to_end(&mut image)?;
            if image.len() != size {
                return Err(bad("immagine non valida"));
            }
            stream.write_all(&[1])?;
            Ok(Some(Content::Image(image)))
        }
        2 => {
            let folder = fresh(base)?;
            let got = transfer::receive(stream, &folder, &mut |done, total| {
                total <= MAX_FILES && done <= MAX_FILES && watch(done, total)
            });
            if let Err(e) = got {
                let _ = fs::remove_dir_all(&folder);
                return Err(e);
            }
            let mut paths: Vec<_> = fs::read_dir(&folder)?.map(|e| e.map(|e| e.path())).collect::<io::Result<_>>()?;
            paths.sort();
            Ok((!paths.is_empty()).then_some(Content::Files(paths)))
        }
        _ => Err(bad("appunti sconosciuti")),
    }
}

/// Una cartella vuota per i file ricevuti. Quelle di più di un giorno fa si cancellano.
fn fresh(base: &Path) -> io::Result<PathBuf> {
    fs::create_dir_all(base)?;
    let now = SystemTime::now();
    for old in fs::read_dir(base)?.flatten() {
        let age = old.metadata().and_then(|m| m.modified()).ok().and_then(|t| now.duration_since(t).ok());
        if age.is_some_and(|a| a > Duration::from_secs(24 * 3600)) {
            let _ = fs::remove_dir_all(old.path());
        }
    }
    let stamp = now.duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
    let folder = base.join(stamp.to_string());
    fs::create_dir(&folder)?;
    Ok(folder)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        net::{TcpListener, TcpStream},
        sync::mpsc::channel,
    };

    #[test]
    fn content_reaches_everyone_once_and_never_bounces() {
        let mut hub = Hub::default();
        let (ta, a) = channel();
        let (tb, b) = channel();
        let ida = hub.add(Box::new(move |c, _| ta.send(c.clone()).unwrap()));
        hub.add(Box::new(move |c, _| tb.send(c.clone()).unwrap()));
        let text = |t: &str| Content::Text(t.into());
        assert!(hub.spread(Some(ida), &text("uno")));
        assert_eq!((a.try_iter().count(), b.try_iter().count()), (0, 1));
        assert!(!hub.spread(None, &text("uno")), "è il testo appena ricevuto, non uno nuovo");
        assert!(hub.spread(None, &text("due")));
        assert_eq!((a.try_iter().count(), b.try_iter().count()), (1, 1));
        assert!(hub.spread(None, &text("uno")), "di nuovo valido dopo un altro testo");
        assert!(!hub.spread(None, &text(&"x".repeat(MAX_TEXT + 1))));
        assert!(hub.spread(None, &Content::Image(vec![1; 9])));
        assert!(!hub.spread(None, &Content::Image(vec![1; 9])));
    }

    fn there_and_back(content: Content, base: PathBuf) -> Option<Content> {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut a = TcpStream::connect(l.local_addr().unwrap()).unwrap();
        let mut b = l.accept().unwrap().0;
        let sender = thread::spawn(move || send(&mut a, Some(&content), &mut |_, _| true));
        let got = receive(&mut b, &base, &mut |_, _| true).unwrap();
        sender.join().unwrap().unwrap();
        got
    }

    #[test]
    fn images_and_files_arrive_identical() {
        let dir = std::env::temp_dir().join(format!("piri-{}-appunti", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("da/cartella")).unwrap();
        fs::write(dir.join("da/cartella/a.txt"), "ciao").unwrap();
        let image = Content::Image((0..1_000_000u32).map(|i| (i / 300) as u8).collect());
        assert_eq!(there_and_back(image.clone(), dir.join("a")), Some(image));
        let Some(Content::Files(got)) = there_and_back(Content::Files(vec![dir.join("da/cartella")]), dir.join("a"))
        else {
            panic!("attesi dei file")
        };
        assert_eq!(fs::read(got[0].join("a.txt")).unwrap(), b"ciao");
        fs::remove_dir_all(dir).unwrap();
    }
}
