//! Messaggi scambiati tra i due PC: tipo (1 byte), lunghezza (4 byte), contenuto.

use std::io::{self, Read, Write};

pub const PORT: u16 = 47110;
pub const HELLO: [u8; 5] = *b"PIRI\x04";

/// Che cosa vuole chi si collega: un byte dopo HELLO.
pub const SESSION: u8 = 0;
pub const PUSH: u8 = 1;
pub const PULL: u8 = 2;
/// Immagini e file degli appunti, verso chi è controllato e da chi è controllato.
pub const CLIP_PUSH: u8 = 3;
pub const CLIP_PULL: u8 = 4;
/// L'elenco dei PC. Un telefono non può leggere lo stato di Tailscale, quindi lo chiede a un PC.
/// Le versioni che non lo conoscono rispondono `Refused`, perciò HELLO non cambia.
pub const DEVICES: u8 = 5;

/// Il più grande messaggio accettato da chi guarda (un fotogramma).
pub const MAX_DOWN: usize = 32 << 20;
/// Il più grande evento accettato da chi viene controllato, appunti esclusi.
pub const MAX_UP: usize = 16;
/// Il testo più lungo che gli appunti condividono.
pub const MAX_TEXT: usize = 1 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    Accepted = 0,
    /// Il chiamante non è un dispositivo dello stesso account Tailscale.
    Refused = 1,
    Busy = 2,
    Version = 3,
    /// Non ci sono file copiati da prendere.
    Nothing = 4,
    /// Nessuno ha fatto l'accesso a Windows: non c'è una cartella in cui salvare.
    NoUser = 5,
    /// I file copiati superano il limite per gli appunti.
    TooBig = 6,
}

impl Answer {
    fn from_byte(b: u8) -> Option<Self> {
        use Answer::*;
        [Accepted, Refused, Busy, Version, Nothing, NoUser, TooBig].into_iter().find(|a| *a as u8 == b)
    }
}

/// Da chi controlla a chi viene controllato.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Up {
    /// Posizione nello schermo mostrato, da 0 a 65535 su ogni asse.
    Move { x: u16, y: u16 },
    /// 0 sinistro, 1 destro, 2 centrale, 3 indietro, 4 avanti.
    Button { id: u8, down: bool },
    Wheel { x: i16, y: i16 },
    Key { scan: u16, ext: bool, down: bool },
    ReleaseAll,
    Ack { seq: u32 },
    Screen { index: u8 },
    Ping,
    Clipboard(String),
    /// La disposizione di tastiera di chi controlla (KLID di Windows).
    Layout(u32),
}

/// Da chi viene controllato a chi controlla.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Down {
    Answer(Answer),
    Screens { count: u8, current: u8 },
    Video { seq: u32, data: Vec<u8> },
    Cursor(u8),
    Latency(u16),
    Ping,
    Clipboard(String),
    /// Sono stati copiati un'immagine o dei file: si prendono con `CLIP_PULL`.
    ClipboardOffer,
    /// Risposta a `DEVICES`, in JSON: per ogni PC id, name, ip, online. Il primo è chi risponde.
    Devices(String),
}

pub fn bad(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what)
}

fn text(b: Vec<u8>) -> io::Result<String> {
    String::from_utf8(b).map_err(|_| bad("testo non valido"))
}

fn write_frame(w: &mut impl Write, kind: u8, parts: &[&[u8]]) -> io::Result<()> {
    let len: usize = parts.iter().map(|p| p.len()).sum();
    let mut out = Vec::with_capacity(5 + len);
    out.push(kind);
    out.extend_from_slice(&(len as u32).to_le_bytes());
    for p in parts {
        out.extend_from_slice(p);
    }
    w.write_all(&out)
}

fn read_frame(r: &mut impl Read, max: impl Fn(u8) -> usize) -> io::Result<(u8, Vec<u8>)> {
    let mut head = [0; 5];
    r.read_exact(&mut head)?;
    let len = u32::from_le_bytes(head[1..].try_into().unwrap()) as usize;
    if len > max(head[0]) {
        return Err(bad("messaggio troppo grande"));
    }
    let mut body = vec![0; len];
    r.read_exact(&mut body)?;
    Ok((head[0], body))
}

impl Up {
    pub fn write(&self, w: &mut impl Write) -> io::Result<()> {
        let pair = |a: [u8; 2], b: [u8; 2]| [a[0], a[1], b[0], b[1]];
        match *self {
            Up::Move { x, y } => write_frame(w, 1, &[&pair(x.to_le_bytes(), y.to_le_bytes())]),
            Up::Button { id, down } => write_frame(w, 2, &[&[id, down as u8]]),
            Up::Wheel { x, y } => write_frame(w, 3, &[&pair(x.to_le_bytes(), y.to_le_bytes())]),
            Up::Key { scan, ext, down } => {
                write_frame(w, 4, &[&scan.to_le_bytes(), &[ext as u8, down as u8]])
            }
            Up::ReleaseAll => write_frame(w, 5, &[]),
            Up::Ack { seq } => write_frame(w, 6, &[&seq.to_le_bytes()]),
            Up::Screen { index } => write_frame(w, 7, &[&[index]]),
            Up::Ping => write_frame(w, 8, &[]),
            Up::Clipboard(ref text) => write_frame(w, 9, &[text.as_bytes()]),
            Up::Layout(id) => write_frame(w, 10, &[&id.to_le_bytes()]),
        }
    }

    pub fn read(r: &mut impl Read) -> io::Result<Self> {
        let (kind, b) = read_frame(r, |kind| if kind == 9 { MAX_TEXT } else { MAX_UP })?;
        Ok(match (kind, b.as_slice()) {
            (1, &[a, b, c, d]) => {
                Up::Move { x: u16::from_le_bytes([a, b]), y: u16::from_le_bytes([c, d]) }
            }
            (2, &[id @ 0..=4, down]) => Up::Button { id, down: down != 0 },
            (3, &[a, b, c, d]) => {
                Up::Wheel { x: i16::from_le_bytes([a, b]), y: i16::from_le_bytes([c, d]) }
            }
            (4, &[a, b, ext, down]) => {
                Up::Key { scan: u16::from_le_bytes([a, b]), ext: ext != 0, down: down != 0 }
            }
            (5, []) => Up::ReleaseAll,
            (6, &[a, b, c, d]) => Up::Ack { seq: u32::from_le_bytes([a, b, c, d]) },
            (7, &[index]) => Up::Screen { index },
            (8, []) => Up::Ping,
            (9, _) => Up::Clipboard(text(b)?),
            (10, &[a, b, c, d]) => Up::Layout(u32::from_le_bytes([a, b, c, d])),
            _ => return Err(bad("evento sconosciuto")),
        })
    }
}

impl Down {
    pub fn write(&self, w: &mut impl Write) -> io::Result<()> {
        match self {
            Down::Answer(a) => write_frame(w, 1, &[&[*a as u8]]),
            Down::Screens { count, current } => write_frame(w, 2, &[&[*count, *current]]),
            Down::Video { seq, data } => write_frame(w, 3, &[&seq.to_le_bytes(), data]),
            Down::Cursor(c) => write_frame(w, 4, &[&[*c]]),
            Down::Latency(ms) => write_frame(w, 5, &[&ms.to_le_bytes()]),
            Down::Ping => write_frame(w, 6, &[]),
            Down::Clipboard(text) => write_frame(w, 7, &[text.as_bytes()]),
            Down::ClipboardOffer => write_frame(w, 8, &[]),
            Down::Devices(json) => write_frame(w, 9, &[json.as_bytes()]),
        }
    }

    pub fn read(r: &mut impl Read) -> io::Result<Self> {
        let (kind, mut b) = read_frame(r, |kind| if kind == 7 { MAX_TEXT } else { MAX_DOWN })?;
        Ok(match (kind, b.as_slice()) {
            (1, &[a]) => Down::Answer(Answer::from_byte(a).ok_or_else(|| bad("risposta sconosciuta"))?),
            (2, &[count, current]) => Down::Screens { count, current },
            (3, &[s0, s1, s2, s3, ..]) => {
                b.drain(..4);
                Down::Video { seq: u32::from_le_bytes([s0, s1, s2, s3]), data: b }
            }
            (4, &[c]) => Down::Cursor(c),
            (5, &[a, b]) => Down::Latency(u16::from_le_bytes([a, b])),
            (6, []) => Down::Ping,
            (7, _) => Down::Clipboard(text(b)?),
            (8, []) => Down::ClipboardOffer,
            (9, _) => Down::Devices(text(b)?),
            _ => return Err(bad("messaggio sconosciuto")),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_survive_the_trip() {
        let all = [
            Up::Move { x: 1, y: 65535 },
            Up::Button { id: 4, down: true },
            Up::Wheel { x: -120, y: 240 },
            Up::Key { scan: 0x1d, ext: true, down: false },
            Up::ReleaseAll,
            Up::Ack { seq: u32::MAX },
            Up::Screen { index: 2 },
            Up::Ping,
            Up::Clipboard("perché 🙂".into()),
            Up::Layout(0x0001_0409),
        ];
        let mut buf = Vec::new();
        all.iter().for_each(|m| m.write(&mut buf).unwrap());
        let mut r = buf.as_slice();
        for m in all {
            assert_eq!(Up::read(&mut r).unwrap(), m);
        }
        assert!(r.is_empty());
    }

    #[test]
    fn frames_survive_the_trip() {
        let all = [
            Down::Answer(Answer::Busy),
            Down::Screens { count: 3, current: 1 },
            Down::Video { seq: 7, data: vec![9; 1000] },
            Down::Cursor(5),
            Down::Latency(321),
            Down::Ping,
            Down::Clipboard("così\r\n".into()),
            Down::ClipboardOffer,
            Down::Devices("[]".into()),
        ];
        let mut buf = Vec::new();
        all.iter().for_each(|m| m.write(&mut buf).unwrap());
        let mut r = buf.as_slice();
        for m in &all {
            assert_eq!(&Down::read(&mut r).unwrap(), m);
        }
    }

    #[test]
    fn hostile_input_is_rejected() {
        assert!(Up::read(&mut [1u8, 255, 255, 255, 255].as_slice()).is_err());
        assert!(Up::read(&mut [2u8, 2, 0, 0, 0, 9, 1].as_slice()).is_err());
        assert!(Up::read(&mut [1u8, 1, 0, 0, 0, 0].as_slice()).is_err());
        assert!(Down::read(&mut [3u8, 2, 0, 0, 0, 0, 0].as_slice()).is_err());
        assert!(Up::read(&mut [9u8, 1, 0, 0, 0, 0xff].as_slice()).is_err(), "UTF-8 non valido");
        assert!(Up::read(&mut [9u8, 1, 0, 16, 0, 0].as_slice()).is_err(), "appunti troppo lunghi");
        assert!(Down::read(&mut [1u8, 1, 0, 0, 0, 99].as_slice()).is_err());
    }
}
