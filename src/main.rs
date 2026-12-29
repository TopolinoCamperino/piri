#![cfg_attr(windows, windows_subsystem = "windows")]

mod client;
mod clip;
mod codec;
mod host;
mod journal;
mod pace;
mod protocol;
mod tailnet;
mod transfer;
mod update;

#[cfg(not(windows))]
#[path = "other.rs"]
mod sys;
#[cfg(windows)]
#[path = "win/mod.rs"]
mod sys;

use client::{Job, Outcome};
use protocol::Up;
use slint::{
    CloseRequestResponse, ComponentHandle, Image, ModelRc, Timer, VecModel,
    winit_030::{EventResult, WinitWindowAccessor, winit::event::WindowEvent},
};
use std::{
    cell::RefCell,
    collections::HashMap,
    net::IpAddr,
    path::PathBuf,
    rc::Rc,
    sync::{Arc, Mutex, atomic::AtomicBool, atomic::Ordering::SeqCst},
    time::Duration,
};

slint::include_modules!();

struct Viewer {
    window: ViewerWindow,
    link: client::Link,
    handle: isize,
    ip: IpAddr,
    /// Trasferimento in corso: metterlo a vero lo annulla.
    transfer: Option<Arc<AtomicBool>>,
    /// File in attesa del proprio turno.
    queue: Vec<PathBuf>,
    /// Controlla se qui è cambiata la disposizione della tastiera.
    layout: Timer,
}

/// Tutto ciò che appartiene al thread dell'interfaccia.
#[derive(Default)]
struct App {
    main: Option<MainWindow>,
    viewers: HashMap<String, Viewer>,
}

thread_local!(static APP: RefCell<App> = RefCell::default());

fn main() -> Result<(), slint::PlatformError> {
    sys::prepare();
    let argument = std::env::args().nth(1).unwrap_or_default();
    if let Some(code) = sys::service::command(&argument) {
        std::process::exit(code);
    }
    if sys::service::is_agent() {
        // Il servizio non ha interfaccia: solo l'ascolto.
        let current = host::Current::default();
        let c = current.clone();
        std::thread::spawn(move || sys::service::keep_updated(c));
        host::run(true, current, |_| sys::service::healthy());
        return Ok(());
    }
    let main = MainWindow::new()?;
    main.global::<Lang>().set_en(!sys::italian());
    main.on_open(|id, name, ip| {
        if let Ok(ip) = ip.parse() {
            open_viewer(id.into(), name.into(), ip);
        }
    });
    main.on_set_always(|on| {
        let Some(main) = APP.with_borrow(|a| a.main.as_ref().map(|m| m.clone_strong())) else { return };
        main.set_busy(true);
        std::thread::spawn(move || {
            sys::service::elevated(if on { "--install" } else { "--detach" });
            let state = sys::service::state();
            let _ = slint::invoke_from_event_loop(move || {
                on_host(host::Event::Service(state));
                if let Some(m) = APP.with_borrow(|a| a.main.as_ref().map(|m| m.clone_strong())) {
                    m.set_busy(false);
                }
            });
        });
    });
    APP.with_borrow_mut(|a| a.main = Some(main.clone_strong()));
    offer_updates(&main);
    std::thread::spawn(|| {
        host::run(false, host::Current::default(), |e| {
            let _ = slint::invoke_from_event_loop(move || on_host(e));
        });
    });
    main.show()?;
    // Termina quando sono chiuse tutte le finestre.
    slint::run_event_loop()
}

/// Per la versione portatile: segnala le nuove versioni e le installa su richiesta.
/// Con il servizio attivo ci pensa lui.
fn offer_updates(main: &MainWindow) {
    let found: Arc<Mutex<Option<update::Update>>> = Arc::default();
    let (weak, slot) = (main.as_weak(), found.clone());
    std::thread::spawn(move || {
        loop {
            let result = update::check();
            let wait = if result.is_ok() { 24 } else { 1 };
            if let Ok(Some(u)) = result {
                let version = u.version.clone();
                *slot.lock().unwrap() = Some(u);
                let _ = weak.upgrade_in_event_loop(move |m| m.set_newer(version.into()));
            }
            std::thread::sleep(Duration::from_secs(wait * 3600));
        }
    });
    let weak = main.as_weak();
    main.on_update(move || {
        let (Some(u), Some(m)) = (found.lock().unwrap().clone(), weak.upgrade()) else { return };
        m.set_updating(1);
        let weak = weak.clone();
        std::thread::spawn(move || {
            let done = update::download(&u, |_| {})
                .and_then(|p| sys::service::replace_self(&p).map_err(|e| e.to_string()));
            if let Err(e) = done {
                journal::log(&format!("aggiornamento a {} non riuscito: {e}", u.version));
                let _ = weak.upgrade_in_event_loop(|m| m.set_updating(2));
            }
        });
    });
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
        host::Event::Service(state) => main.set_always(state as i32),
    }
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
    window.on_send_files(move || {
        let owner = APP.with_borrow(|a| a.viewers.get(&key).map_or(0, |v| v.handle));
        let key = key.clone();
        std::thread::spawn(move || {
            let files = sys::clipboard::choose_files(owner);
            let _ = slint::invoke_from_event_loop(move || queue_files(&key, files));
        });
    });
    let key = id.clone();
    window.on_fetch_files(move || start_transfer(&key, Job::Fetch));
    let key = id.clone();
    window.on_cancel_transfer(move || {
        APP.with_borrow_mut(|a| {
            if let Some(v) = a.viewers.get_mut(&key) {
                v.queue.clear();
                if let Some(t) = &v.transfer {
                    t.store(true, SeqCst);
                }
            }
        });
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
    accept_drops(&window, &id);
    APP.with_borrow_mut(|a| a.viewers.insert(id, Viewer { window, link, handle: 0, ip, transfer: None, queue: Vec::new(), layout: Timer::default() }));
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
                    follow_layout(&v.layout, v.link.events.clone());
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
        Clipboard(state) => {
            // I trasferimenti avviati a mano hanno la precedenza nel riquadro.
            let busy = APP.with_borrow(|a| a.viewers.get(id).is_some_and(|v| v.transfer.is_some()));
            if !busy {
                use client::Clip;
                window.set_transfer(match state {
                    Clip::Copying(part) => {
                        window.set_progress(part);
                        8
                    }
                    Clip::Ready => 9,
                    Clip::TooBig => 10,
                    Clip::Failed => Outcome::Failed as i32,
                    Clip::Dropped => 0,
                });
            }
        }
        Ended(end) => {
            // La tastiera torna subito a questo PC.
            APP.with_borrow(|a| a.viewers.get(id).map(|v| sys::keys::detach(v.handle)));
            window.set_live(false);
            window.set_end(end as i32);
        }
    }
}

/// L'altro PC deve leggere i tasti con la stessa disposizione di questo.
fn follow_layout(timer: &Timer, to: std::sync::mpsc::Sender<Up>) {
    let mut sent = None;
    let mut check = move || {
        let now = sys::keys::layout();
        if now != sent
            && let Some(id) = now
        {
            sent = now;
            let _ = to.send(Up::Layout(id));
        }
    };
    check();
    timer.start(slint::TimerMode::Repeated, Duration::from_millis(500), check);
}

/// File trascinati nella finestra. Windows li annuncia uno per volta: si aspetta che ci siano tutti.
fn accept_drops(window: &ViewerWindow, id: &str) {
    let (weak, id, timer) = (window.as_weak(), id.to_owned(), Timer::default());
    let dropped: Rc<RefCell<Vec<PathBuf>>> = Rc::default();
    window.window().on_winit_window_event(move |_, event| {
        let Some(w) = weak.upgrade() else { return EventResult::Propagate };
        match event {
            WindowEvent::HoveredFile(_) => w.set_dropping(w.get_live()),
            WindowEvent::HoveredFileCancelled => w.set_dropping(false),
            WindowEvent::DroppedFile(path) => {
                w.set_dropping(false);
                dropped.borrow_mut().push(path.clone());
                let (dropped, id) = (dropped.clone(), id.clone());
                timer.start(slint::TimerMode::SingleShot, Duration::from_millis(100), move || {
                    queue_files(&id, dropped.take());
                });
            }
            _ => {}
        }
        EventResult::Propagate
    });
}

fn queue_files(id: &str, files: Vec<PathBuf>) {
    let ready = APP.with_borrow_mut(|a| {
        let v = a.viewers.get_mut(id).filter(|v| v.window.get_live())?;
        v.queue.extend(files);
        (v.transfer.is_none() && !v.queue.is_empty()).then(|| std::mem::take(&mut v.queue))
    });
    if let Some(files) = ready {
        start_transfer(id, Job::Send(files));
    }
}

fn start_transfer(id: &str, job: Job) {
    APP.with_borrow_mut(|a| {
        let Some(v) = a.viewers.get_mut(id).filter(|v| v.transfer.is_none()) else { return };
        v.window.set_transfer(if matches!(job, Job::Fetch) { 2 } else { 1 });
        v.window.set_progress(0.0);
        let (weak, key) = (v.window.as_weak(), id.to_owned());
        let w = weak.clone();
        v.transfer = Some(client::transfer(
            v.ip,
            job,
            move |part| {
                let _ = w.upgrade_in_event_loop(move |w| w.set_progress(part));
            },
            move |outcome| {
                let _ = weak.upgrade_in_event_loop(move |w| end_transfer(&w, &key, outcome));
            },
        ));
    });
}

fn end_transfer(window: &ViewerWindow, id: &str, outcome: Outcome) {
    window.set_transfer(outcome as i32);
    APP.with_borrow_mut(|a| {
        if let Some(v) = a.viewers.get_mut(id) {
            v.transfer = None;
        }
    });
    queue_files(id, Vec::new());
}

fn close_viewer(id: &str) {
    if let Some(v) = APP.with_borrow_mut(|a| a.viewers.remove(id)) {
        if let Some(t) = &v.transfer {
            t.store(true, SeqCst);
        }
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
