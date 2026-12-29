//! Mouse e tastiera ricevuti, riprodotti su questo PC.

use super::{Rect, desktop};
use crate::protocol::Up;
use std::{
    collections::HashSet,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{LPARAM, WPARAM},
        UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    },
    core::PCWSTR,
};

/// Marca gli eventi generati da PIRI, per non rispedirli indietro all'infinito
/// se due PC si controllano a vicenda.
pub const TAG: usize = 0x5049_5249;

#[derive(Default)]
pub struct Injector {
    keys: HashSet<(u16, bool)>,
    buttons: HashSet<u8>,
    checked: Option<Instant>,
    /// La disposizione di tastiera di chi controlla.
    layout: Option<HKL>,
    /// Quella che c'era qui prima, da rimettere alla fine.
    previous: Option<HKL>,
}

impl Injector {
    pub fn apply(&mut self, event: Up, screen: Rect) {
        // Si controlla di rado: aprire il desktop attivo a ogni movimento sarebbe uno spreco.
        if self.checked.is_none_or(|t| t.elapsed() > Duration::from_millis(100)) {
            desktop::follow();
            self.checked = Some(Instant::now());
        }
        match event {
            Up::Move { x, y } => {
                let (dx, dy) = to_virtual(x, y, screen, virtual_desktop());
                mouse(MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK, dx, dy, 0);
            }
            Up::Button { id, down } => {
                if down { self.buttons.insert(id) } else { self.buttons.remove(&id) };
                button(id, down);
            }
            Up::Wheel { x, y } => {
                if y != 0 {
                    mouse(MOUSEEVENTF_WHEEL, 0, 0, y as i32);
                }
                if x != 0 {
                    mouse(MOUSEEVENTF_HWHEEL, 0, 0, x as i32);
                }
            }
            Up::Key { scan, ext, down } => {
                // La finestra in primo piano può essere cambiata dall'ultima volta.
                if down && let Some(wanted) = self.layout {
                    switch_layout(wanted);
                }
                if down { self.keys.insert((scan, ext)) } else { self.keys.remove(&(scan, ext)) };
                key(scan, ext, down);
            }
            Up::ReleaseAll => self.release(),
            Up::Layout(id) => self.impose(id),
            Up::Ack { .. } | Up::Screen { .. } | Up::Ping | Up::Clipboard(_) => {}
        }
    }

    fn impose(&mut self, id: u32) {
        let name: Vec<u16> = format!("{id:08x}").encode_utf16().chain([0]).collect();
        // SAFETY: stringa terminata da zero, viva per tutta la chiamata.
        match unsafe { LoadKeyboardLayoutW(PCWSTR(name.as_ptr()), KLF_ACTIVATE) } {
            Ok(wanted) => {
                self.layout = Some(wanted);
                if let Some(before) = switch_layout(wanted) {
                    self.previous.get_or_insert(before);
                }
            }
            Err(e) => crate::journal::log(&format!("disposizione tastiera {id:08x} non disponibile: {e}")),
        }
    }

    fn release(&mut self) {
        self.keys.drain().for_each(|(scan, ext)| key(scan, ext, false));
        self.buttons.drain().for_each(|id| button(id, false));
    }
}

/// Se il collegamento cade a metà di un gesto, niente resta premuto.
impl Drop for Injector {
    fn drop(&mut self) {
        self.release();
        if let Some(before) = self.previous {
            switch_layout(before);
        }
    }
}

/// Chiede alla finestra che riceve i tasti di usare la disposizione voluta.
/// Restituisce quella che aveva, se era diversa.
fn switch_layout(wanted: HKL) -> Option<HKL> {
    let mut info = GUITHREADINFO { cbSize: size_of::<GUITHREADINFO>() as u32, ..Default::default() };
    // SAFETY: struttura inizializzata con la propria dimensione; le finestre possono sparire
    // nel frattempo, e allora le chiamate falliscono senza conseguenze.
    unsafe {
        let focused = GetGUIThreadInfo(0, &mut info).is_ok() && !info.hwndFocus.is_invalid();
        let window = if focused { info.hwndFocus } else { GetForegroundWindow() };
        let now = GetKeyboardLayout(GetWindowThreadProcessId(window, None));
        if now == wanted {
            return None;
        }
        // Messaggio "posted": viene letto prima dei tasti che seguono.
        let _ = PostMessageW(Some(window), WM_INPUTLANGCHANGEREQUEST, WPARAM(0), LPARAM(wanted.0 as isize));
        (!now.is_invalid()).then_some(now)
    }
}

fn virtual_desktop() -> Rect {
    // SAFETY: nessun puntatore.
    unsafe {
        let (left, top) = (GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_YVIRTUALSCREEN));
        Rect {
            left,
            top,
            right: left + GetSystemMetrics(SM_CXVIRTUALSCREEN),
            bottom: top + GetSystemMetrics(SM_CYVIRTUALSCREEN),
        }
    }
}

/// Dalla posizione in uno schermo a quella (0..65535) nell'insieme degli schermi.
fn to_virtual(x: u16, y: u16, s: Rect, v: Rect) -> (i32, i32) {
    let axis = |p: u16, s0: i32, s1: i32, v0: i32, v1: i32| {
        let pixel = s0 as i64 + p as i64 * (s1 - s0 - 1).max(0) as i64 / 65535;
        let span = (v1 - v0).max(1) as i64;
        // Al centro del pixel, così l'arrotondamento di Windows non lo sposta.
        (((pixel - v0 as i64) * 65536 + 32768) / span) as i32
    };
    (axis(x, s.left, s.right, v.left, v.right), axis(y, s.top, s.bottom, v.top, v.bottom))
}

fn button(id: u8, down: bool) {
    let (flags, data) = match (id, down) {
        (0, true) => (MOUSEEVENTF_LEFTDOWN, 0),
        (0, false) => (MOUSEEVENTF_LEFTUP, 0),
        (1, true) => (MOUSEEVENTF_RIGHTDOWN, 0),
        (1, false) => (MOUSEEVENTF_RIGHTUP, 0),
        (2, true) => (MOUSEEVENTF_MIDDLEDOWN, 0),
        (2, false) => (MOUSEEVENTF_MIDDLEUP, 0),
        (n, down) => (
            if down { MOUSEEVENTF_XDOWN } else { MOUSEEVENTF_XUP },
            if n == 3 { XBUTTON1 } else { XBUTTON2 } as i32,
        ),
    };
    mouse(flags, 0, 0, data);
}

fn mouse(flags: MOUSE_EVENT_FLAGS, dx: i32, dy: i32, data: i32) {
    send(INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT { dx, dy, mouseData: data as _, dwFlags: flags, time: 0, dwExtraInfo: TAG },
        },
    });
}

fn key(scan: u16, ext: bool, down: bool) {
    let mut flags = KEYEVENTF_SCANCODE;
    if ext {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    if !down {
        flags |= KEYEVENTF_KEYUP;
    }
    send(INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT { wVk: VIRTUAL_KEY(0), wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: TAG },
        },
    });
}

fn send(input: INPUT) {
    // SAFETY: una sola struttura, con la dimensione corretta.
    unsafe {
        if SendInput(&[input], size_of::<INPUT>() as i32) == 0 && desktop::follow() {
            SendInput(&[input], size_of::<INPUT>() as i32);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corners_land_on_the_right_pixel() {
        let all = Rect { left: -1920, top: 0, right: 2560, bottom: 1440 };
        let main = Rect { left: 0, top: 0, right: 2560, bottom: 1440 };
        let side = Rect { left: -1920, top: 0, right: 0, bottom: 1080 };
        let pixel = |v: i32, span: i32, from: i32| (v as i64 * span as i64 / 65536) as i32 + from;
        for (s, x, y, want) in [
            (main, 0, 0, (0, 0)),
            (main, 65535, 65535, (2559, 1439)),
            (side, 0, 0, (-1920, 0)),
            (side, 65535, 65535, (-1, 1079)),
        ] {
            let (dx, dy) = to_virtual(x, y, s, all);
            assert_eq!((pixel(dx, 4480, -1920), pixel(dy, 1440, 0)), want);
        }
    }
}
