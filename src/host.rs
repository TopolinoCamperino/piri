//! Lato controllato: ascolta solo sull'indirizzo Tailscale e serve una sessione alla volta.

use crate::{
    codec::{Picture, VideoEncoder},
    journal::log,
    pace::{Pace, START_BPS},
    protocol::{Answer, Down, HELLO, PORT, Up},
    sys::{Cursors, Rect, capture::Screen, input::Injector, screens},
    tailnet::{self, Device, Network, Problem},
};
use std::{
    io::{self, Read},
    net::{Shutdown, SocketAddr, TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering::SeqCst},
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
    Started(Device),
    Ended,
}

/// La sessione in corso, che chi è davanti al PC può interrompere.
#[derive(Clone, Default)]
pub struct Current(Arc<Mutex<Option<(TcpStream, Stop)>>>);

/// Diventa vero quando la sessione va chiusa: da quel momento nessun evento ha più effetto.
type Stop = Arc<AtomicBool>;

impl Current {
    pub fn interrupt(&self) {
        if let Some((s, stop)) = &*self.0.lock().unwrap() {
            stop.store(true, SeqCst);
            let _ = s.shutdown(Shutdown::Both);
        }
    }

    fn take_place(&self, s: &TcpStream) -> Option<Stop> {
        let mut slot = self.0.lock().unwrap();
        if slot.is_some() {
            return None;
        }
        let stop = Stop::default();
        *slot = Some((s.try_clone().ok()?, stop.clone()));
        Some(stop)
    }
}

pub fn run(current: Current, notify: impl Fn(Event) + Clone + Send + 'static) {
    let mut listener: Option<TcpListener> = None;
    let mut bound = None;
    loop {
        let net = tailnet::read();
        let want = net.as_ref().ok().map(|n| SocketAddr::new(n.me.ip, PORT));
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
        let until = Instant::now() + Duration::from_secs(5);
        while Instant::now() < until {
            if let Some(Ok((stream, from))) = listener.as_ref().map(|l| l.accept()) {
                let (current, notify) = (current.clone(), notify.clone());
                thread::spawn(move || welcome(stream, from, &current, notify));
            } else {
                thread::sleep(Duration::from_millis(50));
            }
        }
    }
}

fn welcome(mut stream: TcpStream, from: SocketAddr, current: &Current, notify: impl Fn(Event)) {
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
    let Some(stop) = current.take_place(&stream) else {
        let _ = Down::Answer(Answer::Busy).write(&mut stream);
        return;
    };
    log(&format!("inizio sessione da {} ({})", caller.name, caller.ip));
    let name = caller.name.clone();
    notify(Event::Started(caller));
    let end = serve(stream, stop.clone());
    current.0.lock().unwrap().take();
    notify(Event::Ended);
    let why = if stop.load(SeqCst) { "interrotta da questo PC".into() } else { end.err().unwrap_or("chiusa".into()) };
    log(&format!("fine sessione da {name}: {why}"));
}

enum Inner {
    Ack(u32, Instant),
    Screen(u8),
}

fn serve(mut stream: TcpStream, interrupted: Stop) -> Result<(), String> {
    let text = |e: io::Error| e.to_string();
    Down::Answer(Answer::Accepted).write(&mut stream).map_err(text)?;
    let (mut screen, index) = Screen::open(0)?;
    let area = Arc::new(Mutex::new(screen.rect()));
    let (tx, rx) = channel();
    let input = stream.try_clone().map_err(text)?;
    let over = Stop::default();
    let reader = {
        let (area, over, interrupted) = (area.clone(), over.clone(), interrupted.clone());
        let stop = move || over.load(SeqCst) || interrupted.load(SeqCst);
        thread::spawn(move || receive(input, &area, &tx, stop))
    };
    let result = stream_video(&mut stream, &mut screen, index, &area, &rx);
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

fn receive(mut stream: TcpStream, area: &Mutex<Rect>, tx: &Sender<Inner>, stop: impl Fn() -> bool) {
    let mut injector = Injector::default();
    while data_ready(&stream, &stop) {
        let Ok(event) = Up::read(&mut stream) else { break };
        if stop() {
            break;
        }
        let sent = match event {
            Up::Ack { seq } => tx.send(Inner::Ack(seq, Instant::now())),
            Up::Screen { index } => tx.send(Inner::Screen(index)),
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

    loop {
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
        let server = thread::spawn(move || serve(s, Stop::default()));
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
        let stop = current.take_place(&s).unwrap();
        assert!(current.take_place(&s).is_none(), "una sessione alla volta");
        let server = thread::spawn(move || serve(s, stop));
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
        thread::spawn(move || serve(s, Stop::default()));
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
