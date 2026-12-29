//! Appunti condivisi: il testo copiato su un PC arriva a tutti quelli collegati.

use crate::{protocol::MAX_TEXT, sys::clipboard};
use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex, Once},
    thread,
    time::Duration,
};

type Sink = Box<dyn Fn(String) + Send>;

#[derive(Default)]
struct Hub {
    sinks: HashMap<u64, Sink>,
    next: u64,
    /// L'ultimo testo in comune, per non rimandarlo a chi lo ha appena inviato.
    last: Option<String>,
}

impl Hub {
    fn add(&mut self, sink: Sink) -> u64 {
        self.next += 1;
        self.sinks.insert(self.next, sink);
        self.next
    }

    /// Lo inoltra a tutti tranne `from`. Falso se era già quello in comune.
    fn spread(&mut self, from: Option<u64>, text: &str) -> bool {
        if text.is_empty() || text.len() > MAX_TEXT || self.last.as_deref() == Some(text) {
            return false;
        }
        self.last = Some(text.into());
        self.sinks.iter().filter(|(id, _)| Some(**id) != from).for_each(|(_, s)| s(text.into()));
        true
    }
}

static HUB: LazyLock<Mutex<Hub>> = LazyLock::new(Default::default);

/// Un collegamento agli appunti; si stacca quando viene lasciato.
pub struct Link(u64);

impl Link {
    pub fn received(&self, text: String) {
        if HUB.lock().unwrap().spread(Some(self.0), &text) {
            clipboard::set_text(&text);
        }
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        HUB.lock().unwrap().sinks.remove(&self.0);
    }
}

/// Con `greet` invia subito ciò che è già copiato su questo PC.
pub fn attach(greet: bool, send: impl Fn(String) + Send + 'static) -> Link {
    static START: Once = Once::new();
    START.call_once(|| {
        thread::spawn(watch);
    });
    if greet && let Some(text) = clipboard::text().filter(|t| !t.is_empty() && t.len() <= MAX_TEXT) {
        send(text);
    }
    Link(HUB.lock().unwrap().add(Box::new(send)))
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
        if HUB.lock().unwrap().sinks.is_empty() {
            continue;
        }
        if let Some(text) = clipboard::text() {
            HUB.lock().unwrap().spread(None, &text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;

    #[test]
    fn text_reaches_everyone_once_and_never_bounces() {
        let mut hub = Hub::default();
        let (ta, a) = channel();
        let (tb, b) = channel();
        let ida = hub.add(Box::new(move |t| ta.send(t).unwrap()));
        hub.add(Box::new(move |t| tb.send(t).unwrap()));
        assert!(hub.spread(Some(ida), "uno"));
        assert_eq!((a.try_iter().count(), b.try_iter().count()), (0, 1));
        assert!(!hub.spread(None, "uno"), "è il testo appena ricevuto, non uno nuovo");
        assert!(hub.spread(None, "due"));
        assert_eq!((a.try_iter().count(), b.try_iter().count()), (1, 1));
        assert!(hub.spread(None, "uno"), "di nuovo valido dopo un altro testo");
        assert!(!hub.spread(None, &"x".repeat(MAX_TEXT + 1)));
    }
}
