//! Tastiera di chi controlla: quando una finestra di PIRI è attiva, i tasti
//! (anche Win e Alt+Tab) vanno all'altro PC invece che a questo.

use super::input::TAG;
use crate::protocol::Up;
use std::{
    collections::{HashMap, HashSet},
    sync::{LazyLock, Mutex, Once, mpsc::Sender},
};
use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM},
    UI::{
        Input::{
            KeyboardAndMouse::{
                GetKeyboardLayoutNameW, MAPVK_VK_TO_VSC_EX, MapVirtualKeyW, VK_PACKET,
            },
            RAWINPUTDEVICE, RIDEV_REMOVE, RegisterRawInputDevices,
        },
        WindowsAndMessaging::*,
    },
};

#[derive(Default)]
struct State {
    windows: HashMap<isize, Sender<Up>>,
    /// Tasti inviati e non ancora rilasciati, con la finestra a cui appartengono.
    held: HashSet<(u16, bool)>,
    owner: isize,
}

static STATE: LazyLock<Mutex<State>> = LazyLock::new(Default::default);

/// La libreria delle finestre si iscrive al "raw input" della tastiera, e finché lo è
/// Windows non chiama il nostro gancio quando in primo piano c'è una finestra di PIRI.
/// I tasti li prendiamo dal gancio: l'iscrizione non serve.
fn drop_raw_keyboard() {
    // Tastiera: pagina HID 1, uso 6. Per rimuoverla la finestra deve essere nulla.
    let keyboard = RAWINPUTDEVICE {
        usUsagePage: 1,
        usUsage: 6,
        dwFlags: RIDEV_REMOVE,
        hwndTarget: HWND::default(),
    };
    // SAFETY: una sola struttura, con la dimensione corretta.
    if unsafe { RegisterRawInputDevices(&[keyboard], size_of::<RAWINPUTDEVICE>() as u32) }.is_err() {
        crate::journal::log("tastiera: raw input non rimosso");
    }
}

pub fn attach(window: isize, to: Sender<Up>) {
    static START: Once = Once::new();
    drop_raw_keyboard();
    STATE.lock().unwrap().windows.insert(window, to);
    START.call_once(|| {
        std::thread::spawn(|| {
            // SAFETY: il gancio vive quanto questo thread, che ne serve i messaggi.
            unsafe {
                if SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook), None, 0).is_err() {
                    crate::journal::log("tastiera non disponibile: SetWindowsHookEx");
                    return;
                }
                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).as_bool() {}
            }
        });
    });
}

pub fn detach(window: isize) {
    STATE.lock().unwrap().windows.remove(&window);
}

unsafe extern "system" fn hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // SAFETY: per WH_KEYBOARD_LL con code >= 0, `lparam` punta a un KBDLLHOOKSTRUCT.
    unsafe {
        if code >= 0 && handle(&*(lparam.0 as *const KBDLLHOOKSTRUCT)) {
            return LRESULT(1);
        }
        CallNextHookEx(None, code, wparam, lparam)
    }
}

/// Windows segna lo Shift destro (0x36) come tasto "esteso", ma ripetuto così l'altro PC
/// lo ignora: con quello Shift non uscirebbero né maiuscole né simboli.
fn extended(scan: u32, flag: bool) -> bool {
    flag && scan != 0x36
}

/// La disposizione di tastiera (per esempio 0x0410, italiana) della finestra che chiama.
pub fn layout() -> Option<u32> {
    let mut name = [0u16; 9];
    // SAFETY: il buffer ha i nove caratteri richiesti.
    unsafe { GetKeyboardLayoutNameW(&mut name) }.ok()?;
    u32::from_str_radix(&String::from_utf16_lossy(&name[..8]), 16).ok()
}

/// Vero se il tasto è stato inviato all'altro PC e non deve agire qui.
fn handle(k: &KBDLLHOOKSTRUCT) -> bool {
    if k.dwExtraInfo == TAG || k.vkCode == VK_PACKET.0 as u32 {
        return false;
    }
    let mut scan = k.scanCode;
    let mut ext = k.flags.contains(LLKHF_EXTENDED);
    if scan == 0 {
        // Alcuni tasti multimediali arrivano senza codice fisico.
        // SAFETY: nessun puntatore.
        let v = unsafe { MapVirtualKeyW(k.vkCode, MAPVK_VK_TO_VSC_EX) };
        scan = v & 0xff;
        ext = v & 0xff00 == 0xe000;
    }
    ext = extended(scan, ext);
    let down = !k.flags.contains(LLKHF_UP);
    // SAFETY: nessun argomento.
    let front = unsafe { GetForegroundWindow() }.0 as isize;

    let mut guard = STATE.lock().unwrap();
    let s = &mut *guard;
    if s.owner != front && !s.held.is_empty() {
        // La finestra ha perso il primo piano con dei tasti premuti.
        if let Some(to) = s.windows.get(&s.owner) {
            let _ = to.send(Up::ReleaseAll);
        }
        let ours = s.held.remove(&(scan as u16, ext));
        if !down {
            return ours;
        }
        s.held.clear();
    }
    let Some(to) = s.windows.get(&front) else {
        return !down && s.held.remove(&(scan as u16, ext));
    };
    // AltGr produce un Ctrl fittizio (0x21D): lo ricrea da sé l'altro PC.
    if scan & 0x200 != 0 {
        return true;
    }
    let id = (scan as u16, ext);
    if scan == 0 || (!down && !s.held.contains(&id)) {
        // Tasto premuto prima di entrare nella finestra: va rilasciato qui.
        return false;
    }
    if to.send(Up::Key { scan: id.0, ext, down }).is_err() {
        return false;
    }
    if down { s.held.insert(id) } else { s.held.remove(&id) };
    s.owner = front;
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn right_shift_is_not_an_extended_key() {
        assert!(!extended(0x36, true) && !extended(0x2a, false));
        // Ctrl e Alt destri e le frecce restano estesi.
        assert!(extended(0x1d, true) && extended(0x38, true) && extended(0x48, true));
    }

    #[test]
    fn the_layout_of_this_pc_is_read() {
        assert!(layout().is_some());
    }
}
