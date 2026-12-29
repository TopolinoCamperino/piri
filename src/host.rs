//! Lato controllato: ascolta solo sull'indirizzo Tailscale e serve una sessione alla volta.

use crate::{
    codec::{Picture, VideoEncoder},
    journal::log,
    pace::{Pace, START_BPS},
    clip::{self, Content},
    protocol::{Answer, CLIP_PULL, CLIP_PUSH, Down, HELLO, PORT, PULL, PUSH, SESSION, Up},
    sys::{Cursors, Rect, capture::Screen, clipboard, desktop, input::Injector, notice, screens, service, user},
    tailnet::{self, Network, Problem},
    transfer,
};
use std::{
    io::{self, Read},
    net::{Shutdown, SocketAddr, TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering::SeqCst},
        mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    },
    thread,
    time::{Duration, Instant},
};

const FRAME: Duration = Duration::from_millis(15);
const SILENCE: Duration = Duration::from_secs(6);

pub enum Event {
    Network(Result<Network, Problem>),
    /// Questo PC sta ascoltando, oppure no (porta occupata).
    Listening(bool),
    Service(service::State),
}

/// La sessione in corso, che chi è davanti al PC può interrompere.
#[derive(Clone, Default)]
pub struct Current(Arc<Mutex<Option<Active>>>, Arc<AtomicU64>);

struct Active {
    stream: Option<TcpStream>,
    stop: Stop,
    /// Il dispositivo che controlla: l'unico che può anche scambiare file.
    device: String,
}

/// Diventa vero quando la sessione va chiusa: da quel momento nessun evento ha più effetto.
type Stop = Arc<AtomicBool>;

impl Current {
    pub fn interrupt(&self) {
        if let Some(a) = &*self.0.lock().unwrap() {
            a.stop.store(true, SeqCst);
            if let Some(s) = &a.stream {
                let _ = s.shutdown(Shutdown::Both);
            }
        }
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    /// Occupa il posto per un aggiornamento, se nessuno sta controllando il PC.
    pub fn reserve(&self) -> bool {
        let mut slot = self.0.lock().unwrap();
        if slot.is_some() {
            return false;
        }
        *slot = Some(Active { stream: None, stop: Stop::default(), device: String::new() });
        true
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn release(&self) {
        self.0.lock().unwrap().take();
    }

    fn take_place(&self, s: &TcpStream, device: &str) -> Option<Stop> {
        let mut slot = self.0.lock().unwrap();
        if slot.is_some() {
            return None;
        }
        let stop = Stop::default();
        *slot = Some(Active { stream: Some(s.try_clone().ok()?), stop: stop.clone(), device: device.into() });
        Some(stop)
    }

    fn session_of(&self, device: &str) -> Option<Stop> {
        self.0.lock().unwrap().as_ref().filter(|a| a.device == device).map(|a| a.stop.clone())
    }
}

pub fn run(agent: bool, current: Current, notify: impl Fn(Event)) {
    let mut listener: Option<TcpListener> = None;
    let mut bound = None;
    loop {
        let net = tailnet::read();
        // Con il servizio installato è lui ad ascoltare, non la finestra principale,
        // che però prima porta a termine la sessione eventualmente in corso.
        let state = if agent { service::State::Off } else { service::state() };
        let mine = agent || state == service::State::Off || current.0.lock().unwrap().is_some();
        let want = net.as_ref().ok().filter(|_| mine).map(|n| SocketAddr::new(n.me.ip, PORT));
        notify(Event::Service(state));
        if want != bound || listener.is_none() {
            // Mai 0.0.0.0: senza Tailscale non si ascolta affatto.
            listener = want.and_then(|a| TcpListener::bind(a).ok());
            bound = want;
            if let Some(l) = &listener
                && l.set_nonblocking(true).is_err()
            {
                listener = None;
            }
            if want.is_some() {
                notify(Event::Listening(listener.is_some()));
            }
        }
        notify(Event::Network(net));
        let pause = if mine && listener.is_none() { 1 } else { 5 };
        let until = Instant::now() + Duration::from_secs(pause);
        while Instant::now() < until {
            if let Some(Ok((stream, from))) = listener.as_ref().map(|l| l.accept()) {
                let current = current.clone();
                thread::spawn(move || welcome(stream, from, &current));
            } else {
                thread::sleep(Duration::from_millis(50));
            }
        }
    }
}

fn welcome(mut stream: TcpStream, from: SocketAddr, current: &Current) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(SILENCE));
    let _ = stream.set_write_timeout(Some(SILENCE));
    // Stato riletto adesso: un dispositivo appena rimosso dalla rete non passa.
    let caller = tailnet::read().ok().and_then(|n| n.by_ip(from.ip()).cloned());
    let Some(caller) = caller else {
        log(&format!("rifiutato {}: non è un tuo dispositivo", from.ip()));
        let _ = Down::Answer(Answer::Refused).write(&mut stream);
        return;
    };
    let mut hello = [0; HELLO.len()];
    if stream.read_exact(&mut hello).is_err() {
        return;
    }
    if hello != HELLO {
        let _ = Down::Answer(Answer::Version).write(&mut stream);
        return;
    }
    let mut purpose = [0];
    if stream.read_exact(&mut purpose).is_err() {
        return;
    }
    if purpose[0] != SESSION {
        // Solo chi sta già controllando questo PC, quindi con l'avviso visibile.
        let Some(stop) = current.session_of(&caller.id) else {
            let _ = Down::Answer(Answer::Refused).write(&mut stream);
            return;
        };
        let what = if matches!(purpose[0], PUSH | CLIP_PUSH) { "ricezione" } else { "invio" };
        let done = match purpose[0] {
            CLIP_PUSH | CLIP_PULL => exchange_clipboard(&mut stream, purpose[0], &stop, &current.1).map(|_| 1),
            _ => exchange(&mut stream, purpose[0], &stop),
        };
        match done {
            Ok(n) => log(&format!("{what} file con {}: {n}", caller.name)),
            Err(e) => log(&format!("{what} file con {} non riuscito: {e}", caller.name)),
        }
        return;
    }
    let Some(stop) = current.take_place(&stream, &caller.id) else {
        let _ = Down::Answer(Answer::Busy).write(&mut stream);
        return;
    };
    log(&format!("inizio sessione da {} ({})", caller.name, caller.ip));
    let name = caller.name;
    let button = current.clone();
    // Senza avviso a schermo la sessione non comincia nemmeno.
    let end = notice::show(&name, move || button.interrupt())
        .map_err(|e| format!("avviso non mostrabile: {e}"))
        .and_then(|_visible| serve(stream, stop.clone(), &current.1));
    current.0.lock().unwrap().take();
    let interrupted = stop.swap(true, SeqCst); // ferma anche i file in viaggio
    let why = if interrupted { "interrotta da questo PC".into() } else { end.err().unwrap_or("chiusa".into()) };
    log(&format!("fine sessione da {name}: {why}"));
}

fn exchange(stream: &mut TcpStream, purpose: u8, stop: &AtomicBool) -> io::Result<usize> {
    transfer::prepare(stream)?;
    let mut going = |_, _| !stop.load(SeqCst);
    // Da qui in poi si agisce con i permessi di chi usa il PC, non con quelli del servizio.
    let Ok(user) = user::enter() else {
        Down::Answer(Answer::NoUser).write(stream)?;
        return Err(io::Error::other("nessun utente collegato a Windows"));
    };
    match purpose {
        PUSH => {
            let folder = user.downloads()?;
            Down::Answer(Answer::Accepted).write(stream)?;
            transfer::receive(stream, &folder, &mut going)
        }
        PULL => {
            let files = clipboard::files();
            if files.is_empty() {
                Down::Answer(Answer::Nothing).write(stream)?;
                return Ok(0);
            }
            Down::Answer(Answer::Accepted).write(stream)?;
            transfer::send(stream, &files, &mut going)
        }
        _ => Err(io::ErrorKind::InvalidData.into()),
    }
}

enum Inner {
    Clipboard(String),
    ClipboardOffer,
    Ack(u32, Instant),
    Screen(u8),
}

/// Immagini e file degli appunti della sessione in corso, il cui collegamento è `link`.
fn exchange_clipboard(stream: &mut TcpStream, purpose: u8, stop: &AtomicBool, link: &AtomicU64) -> io::Result<()> {
    transfer::prepare(stream)?;
    let seen = clipboard::sequence();
    let content = if purpose == CLIP_PULL { clipboard::content() } else { None };
    // Come per i file inviati a mano: si agisce con i permessi di chi usa il PC.
    let Ok(user) = user::enter() else {
        Down::Answer(Answer::NoUser).write(stream)?;
        return Err(io::Error::other("nessun utente collegato a Windows"));
    };
    if purpose == CLIP_PULL {
        if let Some(Content::Files(files)) = &content
            && transfer::size(files)? > clip::MAX_FILES
        {
            return Down::Answer(Answer::TooBig).write(stream);
        }
        Down::Answer(Answer::Accepted).write(stream)?;
        return clip::send(stream, content.as_ref(), &mut |_, _| !stop.load(SeqCst));
    }
    let base = user.clipboard_folder()?;
    Down::Answer(Answer::Accepted).write(stream)?;
    let got = clip::receive(stream, &base, &mut |_, _| !stop.load(SeqCst))?;
    drop(user);
    if let Some(content) = got {
        clip::arrived(link.load(SeqCst), content, seen);
    }
    Ok(())
}

fn serve(mut stream: TcpStream, interrupted: Stop, linked: &AtomicU64) -> Result<(), String> {
    let text = |e: io::Error| e.to_string();
    Down::Answer(Answer::Accepted).write(&mut stream).map_err(text)?;
    let (mut screen, index) = Screen::open(0)?;
    let area = Arc::new(Mutex::new(screen.rect()));
    let (tx, rx) = channel();
    let input = stream.try_clone().map_err(text)?;
    let over = Stop::default();
    let text_tx = tx.clone();
    let shared_text = clip::attach(false, move |content, _| {
        let _ = text_tx.send(match content {
            Content::Text(text) => Inner::Clipboard(text.clone()),
            _ => Inner::ClipboardOffer,
        });
    });
    linked.store(shared_text.id(), SeqCst);
    let reader = {
        let (area, over, interrupted) = (area.clone(), over.clone(), interrupted.clone());
        thread::spawn(move || {
            let stop = || over.load(SeqCst) || interrupted.load(SeqCst);
            receive(input, &area, &tx, &shared_text, stop);
            over.store(true, SeqCst);
        })
    };
    let result = stream_video(&over, &mut stream, &mut screen, index, &area, &rx);
    // Chiude anche la lettura, che rilascia i tasti rimasti premuti.
    over.store(true, SeqCst);
    let _ = stream.shutdown(Shutdown::Both);
    let _ = reader.join();
    result
}

/// Aspetta dati a piccoli passi: in Windows chiudere un socket non sveglia sempre chi lo legge.
fn data_ready(stream: &TcpStream, stop: &impl Fn() -> bool) -> bool {
    let since = Instant::now();
    while !stop() && since.elapsed() < SILENCE {
        let _ = stream.set_read_timeout(Some(Duration::from_millis(100)));
        let seen = stream.peek(&mut [0]);
        let _ = stream.set_read_timeout(Some(SILENCE));
        match seen {
            Ok(n) => return n > 0,
            Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {}
            Err(_) => return false,
        }
    }
    false
}

fn receive(mut stream: TcpStream, area: &Mutex<Rect>, tx: &Sender<Inner>, shared_text: &clip::Link, stop: impl Fn() -> bool) {
    let mut injector = Injector::default();
    while data_ready(&stream, &stop) {
        let Ok(event) = Up::read(&mut stream) else { break };
        if stop() {
            break;
        }
        let sent = match event {
            Up::Ack { seq } => tx.send(Inner::Ack(seq, Instant::now())),
            Up::Screen { index } => tx.send(Inner::Screen(index)),
            Up::Clipboard(text) => {
                shared_text.received(text);
                Ok(())
            }
            other => {
                let rect = *area.lock().unwrap();
                injector.apply(other, rect);
                Ok(())
            }
        };
        if sent.is_err() {
            break;
        }
    }
}

fn stream_video(
    over: &AtomicBool,
    stream: &mut TcpStream,
    screen: &mut Screen,
    mut index: u8,
    area: &Mutex<Rect>,
    rx: &Receiver<Inner>,
) -> Result<(), String> {
    let start = Instant::now();
    let mut pace = Pace::new(start);
    let mut encoder = VideoEncoder::new(START_BPS)?;
    let mut pic = Picture::default();
    let cursors = Cursors::new();
    let (mut seq, mut cursor, mut pending) = (0u32, 0u8, false);
    let (mut last_frame, mut last_stat) = (start, start);
    // A schermo fermo si rimanda qualche volta la stessa immagine, sempre più nitida.
    let mut refine = 0u8;
    let send = |stream: &mut TcpStream, m: Down| m.write(stream).map_err(|e| e.to_string());
    let count = |n: usize| n.min(255) as u8;
    let mut shown = count(screens().len());
    send(stream, Down::Screens { count: shown, current: index })?;

    let mut followed = start;
    while !over.load(SeqCst) {
        // Blocco e UAC vivono su un altro desktop: se siamo il servizio, lo seguiamo.
        if followed.elapsed() > Duration::from_millis(200) {
            followed = Instant::now();
            if desktop::follow()
                && let Ok((new, i)) = Screen::open(index)
            {
                (*screen, index) = (new, i);
            }
        }
        // Attende conferme e richieste solo per il tempo che avanza prima del prossimo fotogramma.
        let idle = if pace.may_send() {
            FRAME.saturating_sub(last_frame.elapsed())
        } else {
            Duration::from_millis(5)
        };
        let mut message = match rx.recv_timeout(idle) {
            Ok(m) => Some(m),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
        };
        while let Some(m) = message {
            match m {
                Inner::Ack(seq, at) => pace.acked(seq, at),
                Inner::Clipboard(text) => send(stream, Down::Clipboard(text))?,
                Inner::ClipboardOffer => send(stream, Down::ClipboardOffer)?,
                Inner::Screen(wanted) => {
                    (*screen, index) = Screen::open(wanted)?;
                    *area.lock().unwrap() = screen.rect();
                    send(stream, Down::Screens { count: shown, current: index })?;
                }
            }
            message = rx.try_recv().ok();
        }

        if last_stat.elapsed() > Duration::from_millis(500) {
            last_stat = Instant::now();
            let ms = pace.latency().as_millis().min(u16::MAX as u128) as u16;
            send(stream, if ms > 0 { Down::Latency(ms) } else { Down::Ping })?;
            let now = count(screens().len());
            if now != shown {
                shown = now;
                send(stream, Down::Screens { count: shown, current: index })?;
            }
        }
        let c = cursors.current();
        if c != cursor {
            cursor = c;
            send(stream, Down::Cursor(c))?;
        }
        if !pace.may_send() || last_frame.elapsed() < FRAME {
            continue;
        }

        match screen.grab(&mut pic, Duration::from_millis(8)) {
            Ok(true) => (pending, refine) = (true, 0),
            Ok(false) => {}
            Err(_) => {
                thread::sleep(Duration::from_millis(100));
                (*screen, index) = Screen::open(index)?;
                *area.lock().unwrap() = screen.rect();
                send(stream, Down::Screens { count: shown, current: index })?;
                continue;
            }
        }
        if !pending && refine < 8 && last_frame.elapsed() > Duration::from_millis(80) {
            refine += 1;
            pending = true;
        }
        if !pending {
            continue;
        }
        pending = false;
        last_frame = Instant::now();
        if let Some(bps) = pace.adjust(last_frame) {
            encoder.set_bitrate(bps);
        }
        let data = encoder.encode(&pic)?;
        if data.is_empty() {
            continue;
        }
        seq = seq.wrapping_add(1);
        pace.sent(seq, last_frame);
        send(stream, Down::Video { seq, data })?;
    }
    Ok(())
}

#[cfg(all(test, not(windows)))]
mod tests {
    use super::*;
    use crate::codec::VideoDecoder;
    use std::io::Write;

    #[test]
    fn a_whole_session_over_tcp() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut c = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let (s, _) = listener.accept().unwrap();
        s.set_nodelay(true).unwrap();
        let server = thread::spawn(move || serve(s, Stop::default(), &AtomicU64::new(0)));
        assert_eq!(Down::read(&mut c).unwrap(), Down::Answer(Answer::Accepted));
        let mut dec = VideoDecoder::new().unwrap();
        let (mut sizes, mut frames, mut latency) = (Vec::new(), 0, None);
        Up::Move { x: 5, y: 6 }.write(&mut c).unwrap();
        while frames < 80 {
            match Down::read(&mut c).unwrap() {
                Down::Video { seq, data } => {
                    dec.decode(&data, |w, h| {
                        sizes.push((w, h));
                        vec![0u8; (w * h * 4) as usize]
                    })
                    .unwrap()
                    .unwrap();
                    Up::Ack { seq }.write(&mut c).unwrap();
                    frames += 1;
                    if frames == 40 {
                        Up::Screen { index: 1 }.write(&mut c).unwrap();
                    }
                }
                Down::Latency(ms) => latency = Some(ms),
                _ => {}
            }
        }
        assert_eq!((sizes[0], *sizes.last().unwrap()), ((1280, 720), (800, 600)));
        assert!(latency.is_some());
        assert!(crate::sys::RECEIVED.lock().unwrap().contains(&Up::Move { x: 5, y: 6 }));
        c.write_all(&[250, 0, 0, 0, 0]).unwrap(); // evento non valido: la sessione si chiude
        while Down::read(&mut c).is_ok() {}
        server.join().unwrap().ok();
    }

    #[test]
    fn interrupting_closes_quickly_and_ignores_later_events() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut c = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (s, _) = listener.accept().unwrap();
        let current = Current::default();
        let stop = current.take_place(&s, "a").unwrap();
        assert!(current.take_place(&s, "b").is_none(), "una sessione alla volta");
        assert!(current.session_of("a").is_some() && current.session_of("b").is_none());
        let server = thread::spawn(move || serve(s, stop, &AtomicU64::new(0)));
        for _ in 0..5 {
            Down::read(&mut c).unwrap();
        }
        let t = Instant::now();
        current.interrupt();
        let _ = Up::Wheel { x: 77, y: 77 }.write(&mut c);
        let _ = server.join().unwrap();
        assert!(t.elapsed() < Duration::from_millis(700), "{:?}", t.elapsed());
        assert!(!crate::sys::RECEIVED.lock().unwrap().contains(&Up::Wheel { x: 77, y: 77 }));
    }

    #[test]
    fn frames_stop_without_acknowledgements() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut c = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (s, _) = listener.accept().unwrap();
        thread::spawn(move || serve(s, Stop::default(), &AtomicU64::new(0)));
        let until = Instant::now() + Duration::from_secs(2);
        c.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
        let mut frames = 0;
        while Instant::now() < until {
            if let Ok(Down::Video { .. }) = Down::read(&mut c) {
                frames += 1;
            }
        }
        assert!((1..=12).contains(&frames), "{frames} fotogrammi senza conferma");
    }
}
