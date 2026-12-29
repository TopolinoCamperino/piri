//! Lato che controlla: riceve e decodifica il video, invia gli eventi.

use crate::{
    codec::VideoDecoder,
    protocol::{Answer, Down, HELLO, PORT, Up},
};
use slint::{Rgba8Pixel, SharedPixelBuffer};
use std::{
    io::Write,
    net::{IpAddr, Shutdown, SocketAddr, TcpStream},
    sync::{
        Arc, Mutex,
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
    Ended(End),
}

#[derive(Default)]
struct Shared {
    /// Solo il più recente: se l'interfaccia è in ritardo, i vecchi si saltano.
    frame: Mutex<Option<(Pixels, u32)>>,
    stream: Mutex<Option<TcpStream>>,
    closed: std::sync::atomic::AtomicBool,
}

pub struct Link {
    shared: Arc<Shared>,
    pub events: Sender<Up>,
}

impl Link {
    pub fn open(ip: IpAddr, notify: impl Fn(Event) + Send + 'static) -> Self {
        let shared = Arc::new(Shared::default());
        let (events, rx) = channel();
        let s = shared.clone();
        thread::spawn(move || {
            let end = session(SocketAddr::new(ip, PORT), &s, rx, &notify);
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
        self.shared.closed.store(true, std::sync::atomic::Ordering::SeqCst);
        if let Some(s) = &*self.shared.stream.lock().unwrap() {
            let _ = s.shutdown(Shutdown::Both);
        }
    }
}

fn session(to: SocketAddr, shared: &Shared, rx: Receiver<Up>, notify: &impl Fn(Event)) -> End {
    let Ok(mut stream) = TcpStream::connect_timeout(&to, Duration::from_secs(8)) else {
        return End::Unreachable;
    };
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(6)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(6)));
    let Ok(writer) = stream.try_clone() else { return End::Closed };
    *shared.stream.lock().unwrap() = stream.try_clone().ok();
    if shared.closed.load(std::sync::atomic::Ordering::SeqCst) || stream.write_all(&HELLO).is_err() {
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
            Down::Ping => {}
            Down::Answer(_) => break,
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
            if matches!((event, next), (Up::Move { .. }, Some(Up::Move { .. }))) {
                continue;
            }
            let _ = event.write(&mut batch);
        }
        if stream.write_all(&batch).is_err() {
            return;
        }
    }
}
