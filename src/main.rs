#![cfg_attr(windows, windows_subsystem = "windows")]

mod client;
mod codec;
mod host;
mod journal;
mod pace;
mod protocol;
mod tailnet;

#[cfg(not(windows))]
#[path = "other.rs"]
mod sys;
#[cfg(windows)]
#[path = "win/mod.rs"]
mod sys;

use protocol::Up;
use slint::{CloseRequestResponse, ComponentHandle, Image, ModelRc, PhysicalPosition, VecModel};
use std::{cell::RefCell, collections::HashMap, net::IpAddr, rc::Rc};

slint::include_modules!();

struct Viewer {
    window: ViewerWindow,
    link: client::Link,
    handle: isize,
}

/// Tutto ciò che appartiene al thread dell'interfaccia.
#[derive(Default)]
struct App {
    main: Option<MainWindow>,
    notice: Option<NoticeWindow>,
    viewers: HashMap<String, Viewer>,
    current: host::Current,
}

thread_local!(static APP: RefCell<App> = RefCell::default());

fn main() -> Result<(), slint::PlatformError> {
    sys::prepare();
    let main = MainWindow::new()?;
    main.global::<Lang>().set_en(!sys::italian());
    main.on_open(|id, name, ip| {
        if let Ok(ip) = ip.parse() {
            open_viewer(id.into(), name.into(), ip);
        }
    });
    let current = host::Current::default();
    APP.with_borrow_mut(|a| {
        a.main = Some(main.clone_strong());
        a.current = current.clone();
    });
    std::thread::spawn(move || {
        host::run(current, |e| {
            let _ = slint::invoke_from_event_loop(move || on_host(e));
        });
    });
    main.show()?;
    // Termina quando sono chiuse tutte le finestre.
    slint::run_event_loop()
}

fn on_host(event: host::Event) {
    let Some(main) = APP.with_borrow(|a| a.main.as_ref().map(|m| m.clone_strong())) else { return };
    match event {
        host::Event::Network(Ok(net)) => {
            main.set_problem(0);
            main.set_me(net.me.name.into());
            let rows = net.mine.into_iter().filter(|d| d.windows).map(|d| Pc {
                id: d.id.into(),
                name: d.name.into(),
                ip: d.ip.to_string().into(),
                online: d.online,
            });
            main.set_pcs(ModelRc::new(VecModel::from_iter(rows)));
        }
        host::Event::Network(Err(p)) => main.set_problem(match p {
            tailnet::Problem::NotInstalled => 1,
            tailnet::Problem::NotConnected => 2,
        }),
        host::Event::Listening(ok) => main.set_listening(ok),
        host::Event::Started(device) => {
            if show_notice(&device.name).is_err() {
                // Senza avviso visibile la sessione non deve proseguire.
                APP.with_borrow(|a| a.current.interrupt());
            }
        }
        host::Event::Ended => {
            if let Some(n) = APP.with_borrow_mut(|a| a.notice.take()) {
                let _ = n.hide();
            }
        }
    }
}

fn show_notice(who: &str) -> Result<(), slint::PlatformError> {
    let notice = NoticeWindow::new()?;
    notice.global::<Lang>().set_en(!sys::italian());
    notice.set_who(who.into());
    notice.on_stop(|| APP.with_borrow(|a| a.current.interrupt()));
    notice.window().on_close_requested(|| {
        APP.with_borrow(|a| a.current.interrupt());
        CloseRequestResponse::KeepWindowShown
    });
    notice.show()?;
    if let Some(s) = sys::screens().first() {
        let scale = notice.window().scale_factor();
        let (w, h) = (300.0 * scale, 44.0 * scale);
        let x = s.right - (w + 16.0 * scale) as i32;
        let y = s.bottom - (h + 64.0 * scale) as i32;
        notice.window().set_position(PhysicalPosition::new(x, y));
    }
    APP.with_borrow_mut(|a| a.notice = Some(notice));
    Ok(())
}

fn open_viewer(id: String, name: String, ip: IpAddr) {
    let existing = APP.with_borrow(|a| a.viewers.get(&id).map(|v| v.window.clone_strong()));
    if let Some(window) = existing {
        if window.get_end() == 0 {
            window.window().set_minimized(false);
            let _ = window.show();
            return;
        }
        close_viewer(&id);
    }
    let Ok(window) = ViewerWindow::new() else { return };
    window.global::<Lang>().set_en(!sys::italian());
    window.set_name(name.clone().into());
    let link = connect(&window, &id, ip);
    let events = link.events.clone();

    let send = Rc::new(move |e: Up| {
        let _ = events.send(e);
    });
    let unit = |v: f32| (v.clamp(0.0, 1.0) * 65535.0).round() as u16;
    let s = send.clone();
    window.on_pointer_moved(move |x, y| s(Up::Move { x: unit(x), y: unit(y) }));
    let s = send.clone();
    window.on_pointer_button(move |id, down| s(Up::Button { id: id as u8, down }));
    let s = send.clone();
    let rest = RefCell::new((0.0f32, 0.0f32));
    window.on_wheel(move |dx, dy| {
        // Uno scatto di rotella vale 60 punti qui e 120 in Windows; i resti si accumulano.
        let (mut x, mut y) = *rest.borrow();
        (x, y) = (x - dx * 2.0, y + dy * 2.0);
        s(Up::Wheel { x: x.trunc() as i16, y: y.trunc() as i16 });
        *rest.borrow_mut() = (x.fract(), y.fract());
    });
    let s = send;
    window.on_pick_screen(move |index| s(Up::Screen { index: index as u8 }));
    let weak = window.as_weak();
    window.on_toggle_fullscreen(move || {
        if let Some(w) = weak.upgrade() {
            w.window().set_fullscreen(!w.window().is_fullscreen());
        }
    });
    let key = id.clone();
    window.on_quit(move || close_viewer(&key));
    let (key, n) = (id.clone(), name);
    window.on_again(move || {
        close_viewer(&key);
        open_viewer(key.clone(), n.clone(), ip);
    });
    let key = id.clone();
    window.window().on_close_requested(move || {
        close_viewer(&key);
        CloseRequestResponse::HideWindow
    });
    if window.show().is_err() {
        return;
    }
    APP.with_borrow_mut(|a| a.viewers.insert(id, Viewer { window, link, handle: 0 }));
}

fn connect(window: &ViewerWindow, id: &str, ip: IpAddr) -> client::Link {
    let (weak, id) = (window.as_weak(), id.to_owned());
    client::Link::open(ip, move |event| {
        let id = id.clone();
        // La finestra debole evita che eventi di una sessione chiusa finiscano in quella nuova.
        let _ = weak.upgrade_in_event_loop(move |w| on_client(&w, &id, event));
    })
}

fn on_client(window: &ViewerWindow, id: &str, event: client::Event) {
    use client::Event::*;
    match event {
        Connected => {
            window.set_live(true);
            // Solo ora la finestra di sistema esiste di sicuro.
            APP.with_borrow_mut(|a| {
                if let Some(v) = a.viewers.get_mut(id)
                    && let Some(h) = window_handle(window)
                {
                    v.handle = h;
                    sys::keys::attach(h, v.link.events.clone());
                }
            });
        }
        Frame => {
            let pixels = APP.with_borrow(|a| a.viewers.get(id).and_then(|v| v.link.frame()));
            if let Some(p) = pixels {
                window.set_picture(Image::from_rgba8(p));
            }
        }
        Screens { count, current } => {
            window.set_screens(count.into());
            window.set_screen(current.into());
        }
        Cursor(c) => window.set_pointer(c.into()),
        Latency(ms) => window.set_latency(ms.into()),
        Ended(end) => {
            // La tastiera torna subito a questo PC.
            APP.with_borrow(|a| a.viewers.get(id).map(|v| sys::keys::detach(v.handle)));
            window.set_live(false);
            window.set_end(end as i32);
        }
    }
}

fn close_viewer(id: &str) {
    if let Some(v) = APP.with_borrow_mut(|a| a.viewers.remove(id)) {
        sys::keys::detach(v.handle);
        let _ = v.window.hide();
    }
}

#[cfg(windows)]
fn window_handle(window: &ViewerWindow) -> Option<isize> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match window.window().window_handle().window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(h) => Some(h.hwnd.get()),
        _ => None,
    }
}

#[cfg(not(windows))]
fn window_handle(_: &ViewerWindow) -> Option<isize> {
    None
}
