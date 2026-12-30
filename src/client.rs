//! Lato che controlla: riceve e decodifica il video, invia gli eventi.

use crate::{
    codec::VideoDecoder,
    clip::{self, Content},
    protocol::{Answer, CLIP_PULL, CLIP_PUSH, Down, HELLO, PORT, PULL, PUSH, SESSION, Up},
    sys::{clipboard, user},
    transfer,
};
use slint::{Rgba8Pixel, SharedPixelBuffer};
use std::{
    io::{self, Write},
    path::PathBuf,
    net::{IpAddr, Shutdown, SocketAddr, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering::SeqCst},
        mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    },
    thread,
    time::Duration,
};

pub type Pixels = SharedPixelBuffer<Rgba8Pixel>;

/// Numeri usati da ui/viewer.slint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    Unreachable = 1,
    Refused = 2,
    Busy = 3,
    Version = 4,
    Closed = 5,
}

pub enum Event {
    Connected,
    /// C'è un nuovo fotogramma da prendere con `Link::frame`.
    Frame,
    Screens { count: u8, current: u8 },
    Cursor(u8),
    Latency(u16),
    Clipboard(Clip),
    Ended(End),
}

/// Il passaggio di un'immagine o di file attraverso gli appunti.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Clip {
    Copying(f32),
    /// Si può incollare.
    Ready,
    TooBig,
    Failed,
    /// Abbandonato: nel frattempo è stato copiato altro.
    Dropped,
}

type Notify = Arc<dyn Fn(Event) + Send + Sync>;

#[derive(Default)]
struct Shared {
    /// Solo il più recente: se l'interfaccia è in ritardo, i vecchi si saltano.
    frame: Mutex<Option<(Pixels, u32)>>,
    stream: Mutex<Option<TcpStream>>,
    closed: AtomicBool,
}

pub struct Link {
    shared: Arc<Shared>,
    pub events: Sender<Up>,
}

impl Link {
    pub fn open(ip: IpAddr, notify: impl Fn(Event) + Send + Sync + 'static) -> Self {
        let notify: Notify = Arc::new(notify);
        let shared = Arc::new(Shared::default());
        let (events, rx) = channel();
        let (s, tx) = (shared.clone(), events.clone());
        thread::spawn(move || {
            let end = session(SocketAddr::new(ip, PORT), &s, &tx, rx, &notify);
            notify(Event::Ended(end));
        });
        Self { shared, events }
    }

    /// Prende l'ultimo fotogramma e lo conferma.
    pub fn frame(&self) -> Option<Pixels> {
        let (pixels, seq) = self.shared.frame.lock().unwrap().take()?;
        let _ = self.events.send(Up::Ack { seq });
        Some(pixels)
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        self.shared.closed.store(true, SeqCst);
        if let Some(s) = &*self.shared.stream.lock().unwrap() {
            let _ = s.shutdown(Shutdown::Both);
        }
    }
}

fn session(to: SocketAddr, shared: &Arc<Shared>, events: &Sender<Up>, rx: Receiver<Up>, notify: &Notify) -> End {
    let Ok(mut stream) = TcpStream::connect_timeout(&to, Duration::from_secs(8)) else {
        return End::Unreachable;
    };
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(6)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(6)));
    let Ok(writer) = stream.try_clone() else { return End::Closed };
    *shared.stream.lock().unwrap() = stream.try_clone().ok();
    if shared.closed.load(SeqCst) || greet(&mut stream, SESSION).is_err() {
        return End::Closed;
    }
    match Down::read(&mut stream) {
        Ok(Down::Answer(Answer::Accepted)) => {}
        Ok(Down::Answer(Answer::Refused)) => return End::Refused,
        Ok(Down::Answer(Answer::Busy)) => return End::Busy,
        Ok(_) => return End::Version,
        Err(_) => return End::Closed,
    }
    notify(Event::Connected);
    thread::spawn(move || send_events(writer, &rx));
    let to_peer = events.clone();
    let (s, n) = (shared.clone(), notify.clone());
    let shared_text = clip::attach(true, move |content, copy| match content {
        Content::Text(text) => {
            let _ = to_peer.send(Up::Clipboard(text.clone()));
        }
        other => {
            let (content, s, n) = (other.clone(), s.clone(), n.clone());
            thread::spawn(move || report(&s, &n, copy, |watch| push_clipboard(to, &content, watch)));
        }
    });

    let Ok(mut decoder) = VideoDecoder::new() else { return End::Closed };
    while let Ok(message) = Down::read(&mut stream) {
        match message {
            Down::Video { seq, data } => {
                let image = decoder.decode(&data, |w, h| Frame(Pixels::new(w, h)));
                let Ok(image) = image else { break };
                let Some(Frame(pixels)) = image else { continue };
                let waiting = shared.frame.lock().unwrap().replace((pixels, seq)).is_some();
                if !waiting {
                    notify(Event::Frame);
                }
            }
            Down::Screens { count, current } => notify(Event::Screens { count, current }),
            Down::Cursor(c) => notify(Event::Cursor(c)),
            Down::Latency(ms) => notify(Event::Latency(ms)),
            Down::Clipboard(text) => shared_text.received(text),
            Down::ClipboardOffer => {
                let (s, n, id) = (shared.clone(), notify.clone(), shared_text.id());
                let (copy, seen) = (clip::newer(), clipboard::sequence());
                thread::spawn(move || report(&s, &n, copy, |watch| pull_clipboard(to, id, seen, watch)));
            }
            Down::Ping => {}
            Down::Answer(_) | Down::Devices(_) => break,
        }
    }
    let _ = stream.shutdown(Shutdown::Both);
    End::Closed
}

struct Frame(Pixels);
impl AsMut<[u8]> for Frame {
    fn as_mut(&mut self) -> &mut [u8] {
        self.0.make_mut_bytes()
    }
}

fn send_events(mut stream: TcpStream, rx: &Receiver<Up>) {
    loop {
        let mut next = match rx.recv_timeout(Duration::from_secs(1)) {
            Ok(e) => Some(e),
            Err(RecvTimeoutError::Timeout) => Some(Up::Ping),
            Err(RecvTimeoutError::Disconnected) => return,
        };
        let mut batch = Vec::new();
        while let Some(event) = next {
            next = rx.try_recv().ok();
            // Di più spostamenti di fila conta solo l'ultimo.
            if matches!((&event, &next), (Up::Move { .. }, Some(Up::Move { .. }))) {
                continue;
            }
            let _ = event.write(&mut batch);
        }
        if stream.write_all(&batch).is_err() {
            return;
        }
    }
}

fn greet(stream: &mut TcpStream, purpose: u8) -> io::Result<()> {
    stream.write_all(&HELLO)?;
    stream.write_all(&[purpose])
}

type Watch<'a> = &'a mut dyn FnMut(u64, u64) -> bool;

/// Esegue un passaggio degli appunti raccontandone l'andamento. Si ferma se la sessione
/// si chiude o se viene copiato altro.
fn report(shared: &Shared, notify: &Notify, copy: u64, job: impl FnOnce(Watch) -> io::Result<Clip>) {
    let wanted = || !shared.closed.load(SeqCst) && clip::latest() == copy;
    if !wanted() {
        return;
    }
    notify(Event::Clipboard(Clip::Copying(0.0)));
    let mut last = 0.0;
    let outcome = job(&mut |done, total| {
        let part = if total == 0 { 1.0 } else { (done as f64 / total as f64) as f32 };
        if part - last >= 0.02 {
            last = part;
            notify(Event::Clipboard(Clip::Copying(part)));
        }
        wanted()
    });
    notify(Event::Clipboard(match outcome {
        Ok(done) => done,
        Err(_) if !wanted() => Clip::Dropped,
        Err(_) => Clip::Failed,
    }));
}

fn side_connection(to: SocketAddr, purpose: u8) -> io::Result<TcpStream> {
    let mut stream = TcpStream::connect_timeout(&to, Duration::from_secs(8))?;
    transfer::prepare(&stream)?;
    greet(&mut stream, purpose)?;
    Ok(stream)
}

fn push_clipboard(to: SocketAddr, content: &Content, watch: Watch) -> io::Result<Clip> {
    if let Content::Files(files) = content
        && transfer::size(files)? > clip::MAX_FILES
    {
        return Ok(Clip::TooBig);
    }
    let mut stream = side_connection(to, CLIP_PUSH)?;
    match Down::read(&mut stream)? {
        Down::Answer(Answer::Accepted) => {}
        _ => return Ok(Clip::Failed),
    }
    clip::send(&mut stream, Some(content), watch)?;
    Ok(Clip::Ready)
}

fn pull_clipboard(to: SocketAddr, link: u64, seen: u32, watch: Watch) -> io::Result<Clip> {
    let mut stream = side_connection(to, CLIP_PULL)?;
    match Down::read(&mut stream)? {
        Down::Answer(Answer::Accepted) => {}
        Down::Answer(Answer::TooBig) => return Ok(Clip::TooBig),
        _ => return Ok(Clip::Failed),
    }
    let base = user::enter()?.clipboard_folder()?;
    let got = clip::receive(&mut stream, &base, watch)?;
    let set = got.is_some_and(|content| clip::arrived(link, content, seen));
    Ok(if set { Clip::Ready } else { Clip::Dropped })
}

pub enum Job {
    Send(Vec<PathBuf>),
    /// Prende i file copiati (Ctrl+C) sull'altro PC.
    Fetch,
}

/// Numeri usati da ui/viewer.slint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Sent = 3,
    Saved = 4,
    Failed = 5,
    NothingCopied = 6,
    NobodyLoggedIn = 7,
    Cancelled = 0,
}

/// I file viaggiano su una connessione propria. Mettere a vero il valore restituito li annulla.
pub fn transfer(
    ip: IpAddr,
    job: Job,
    progress: impl Fn(f32) + Send + 'static,
    done: impl FnOnce(Outcome) + Send + 'static,
) -> Arc<AtomicBool> {
    let cancel = Arc::new(AtomicBool::new(false));
    let stop = cancel.clone();
    thread::spawn(move || {
        let outcome = run_job(SocketAddr::new(ip, PORT), &job, &stop, &progress);
        done(if stop.load(SeqCst) { Outcome::Cancelled } else { outcome.unwrap_or(Outcome::Failed) });
    });
    cancel
}

fn run_job(to: SocketAddr, job: &Job, stop: &AtomicBool, progress: &impl Fn(f32)) -> io::Result<Outcome> {
    let mut stream = TcpStream::connect_timeout(&to, Duration::from_secs(8))?;
    transfer::prepare(&stream)?;
    greet(&mut stream, if matches!(job, Job::Fetch) { PULL } else { PUSH })?;
    match Down::read(&mut stream)? {
        Down::Answer(Answer::Accepted) => {}
        Down::Answer(Answer::Nothing) => return Ok(Outcome::NothingCopied),
        Down::Answer(Answer::NoUser) => return Ok(Outcome::NobodyLoggedIn),
        _ => return Ok(Outcome::Failed),
    }
    let mut last = -1.0;
    let mut watch = |done: u64, total: u64| {
        let part = if total == 0 { 1.0 } else { (done as f64 / total as f64) as f32 };
        if part - last >= 0.005 {
            last = part;
            progress(part);
        }
        !stop.load(SeqCst)
    };
    match job {
        Job::Send(paths) => transfer::send(&mut stream, paths, &mut watch).map(|_| Outcome::Sent),
        Job::Fetch => {
            let folder = user::enter()?.downloads()?;
            transfer::receive(&mut stream, &folder, &mut watch).map(|_| Outcome::Saved)
        }
    }
}
