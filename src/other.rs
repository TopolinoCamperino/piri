//! Sostituti per sviluppare e provare la sessione fuori da Windows:
//! uno schermo disegnato e nessun evento reale.

use crate::{codec::Picture, protocol::Up};
use std::{
    sync::{Mutex, mpsc::Sender},
    time::Duration,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

pub static RECEIVED: Mutex<Vec<Up>> = Mutex::new(Vec::new());

pub fn prepare() {}

pub fn italian() -> bool {
    std::env::var("LANG").is_ok_and(|l| l.starts_with("it"))
}

pub fn screens() -> Vec<Rect> {
    [(0, 1280, 720), (1280, 2080, 600)]
        .map(|(left, right, bottom)| Rect { left, top: 0, right, bottom })
        .to_vec()
}

pub struct Cursors;
impl Cursors {
    pub fn new() -> Self {
        Self
    }
    pub fn current(&self) -> u8 {
        0
    }
}

pub mod capture {
    use super::*;

    pub struct Screen(Rect, usize);

    impl Screen {
        pub fn open(index: u8) -> Result<(Self, u8), String> {
            Ok((Self(screens()[index as usize % 2], 0), index % 2))
        }
        pub fn rect(&self) -> Rect {
            self.0
        }
        pub fn grab(&mut self, pic: &mut Picture, wait: Duration) -> Result<bool, String> {
            std::thread::sleep(wait);
            self.1 += 1;
            let (w, h) = ((self.0.right - self.0.left) as usize, self.0.bottom as usize);
            *pic = Picture { width: w, height: h, data: vec![230; w * h * 4] };
            let x = self.1 * 6 % (w - 200);
            for y in 200..400 {
                pic.data[(y * w + x) * 4..][..800].fill(60);
            }
            Ok(true)
        }
    }
}

pub mod input {
    use super::*;

    #[derive(Default)]
    pub struct Injector;
    impl Injector {
        pub fn apply(&mut self, event: Up, _: Rect) {
            RECEIVED.lock().unwrap().push(event);
        }
    }
}

pub mod keys {
    use super::*;
    pub fn attach(_: isize, _: Sender<Up>) {}
    pub fn detach(_: isize) {}
}

pub mod clipboard {
    use std::path::PathBuf;
    pub fn sequence() -> u32 {
        0
    }
    pub fn content() -> Option<crate::clip::Content> {
        None
    }
    pub fn set(_: &crate::clip::Content) -> bool {
        false
    }
    pub fn files() -> Vec<PathBuf> {
        Vec::new()
    }
    pub fn choose_files(_: isize) -> Vec<PathBuf> {
        Vec::new()
    }
}

pub mod desktop {
    pub fn follow() -> bool {
        false
    }
}

pub mod user {
    use std::{io, path::PathBuf};
    pub struct AsUser;
    pub fn enter() -> io::Result<AsUser> {
        Ok(AsUser)
    }
    impl AsUser {
        pub fn downloads(&self) -> io::Result<PathBuf> {
            std::env::home_dir().ok_or(io::ErrorKind::NotFound.into())
        }
        pub fn clipboard_folder(&self) -> io::Result<PathBuf> {
            Ok(std::env::temp_dir().join("piri-clipboard"))
        }
    }
}

pub mod service {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    #[allow(dead_code)]
    pub enum State {
        Off = 0,
        On = 1,
        Outdated = 2,
    }
    pub fn journal_folder() -> Option<std::path::PathBuf> {
        None
    }
    pub fn is_agent() -> bool {
        false
    }
    pub fn state() -> State {
        State::Off
    }
    pub fn healthy() {}
    pub fn keep_updated(_: crate::host::Current) {}
    pub fn replace_self(_: &[u8]) -> std::io::Result<()> {
        Err(std::io::ErrorKind::Unsupported.into())
    }
    pub fn command(_: &str) -> Option<i32> {
        None
    }
    pub fn elevated(_: &str) -> bool {
        false
    }
}

pub mod notice {
    pub struct Notice;
    pub fn show(_: &str, _: impl Fn() + Send + 'static) -> std::io::Result<Notice> {
        Ok(Notice)
    }
}

pub mod http {
    pub fn get(_: &str, _: &str, _: usize, _: impl Fn(f32)) -> Result<Vec<u8>, String> {
        Err("disponibile solo in Windows".into())
    }
}
