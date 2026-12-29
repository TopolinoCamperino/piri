//! L'avviso sempre in primo piano durante una sessione, con il pulsante per interromperla.
//! Finestra nativa: funziona anche nel servizio, senza GPU e senza caricare l'interfaccia.

use super::italian;
use std::{io, sync::mpsc::channel, thread::JoinHandle};
use windows::{
    Win32::{
        Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::Gdi::*,
        UI::{HiDpi::GetDpiForSystem, WindowsAndMessaging::*},
    },
    core::{PCWSTR, w},
};

/// Richiesta di chiusura che arriva da PIRI e non da chi usa il PC.
const FINISHED: u32 = WM_APP + 1;

pub struct Notice {
    window: isize,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Notice {
    fn drop(&mut self) {
        // SAFETY: la finestra vive finché il suo thread non riceve questo messaggio.
        unsafe {
            let _ = PostMessageW(Some(HWND(self.window as _)), FINISHED, WPARAM(0), LPARAM(0));
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

struct State {
    text: Vec<u16>,
    scale: f32,
    stop: Box<dyn Fn()>,
}

impl State {
    fn px(&self, v: i32) -> i32 {
        (v as f32 * self.scale) as i32
    }

    fn button(&self) -> RECT {
        RECT { left: self.px(196), top: self.px(6), right: self.px(294), bottom: self.px(38) }
    }
}

/// Ritorna quando l'avviso è a schermo.
pub fn show(who: &str, stop: impl Fn() + Send + 'static) -> io::Result<Notice> {
    let text = format!("{who} {}", if italian() { "è collegato" } else { "is connected" });
    let (tx, rx) = channel();
    let thread = std::thread::spawn(move || {
        // SAFETY: finestra creata, servita e distrutta in questo thread; `state` le sopravvive.
        unsafe {
            let scale = GetDpiForSystem().max(96) as f32 / 96.0;
            let state = Box::new(State { text: text.encode_utf16().collect(), scale, stop: Box::new(stop) });
            let made = create(&state);
            let ready = made.is_ok();
            let _ = tx.send(made.map(|h| h.0 as isize));
            if ready {
                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                    DispatchMessageW(&msg);
                }
            }
        }
    });
    let window = rx.recv().map_err(io::Error::other)??;
    Ok(Notice { window, thread: Some(thread) })
}

unsafe fn create(state: &State) -> windows::core::Result<HWND> {
    // SAFETY: la classe usa solo risorse di sistema; `state` vive quanto la finestra.
    unsafe {
        let class = WNDCLASSW {
            lpfnWndProc: Some(events),
            lpszClassName: w!("PIRI.avviso"),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            ..Default::default()
        };
        RegisterClassW(&class); // dalla seconda volta è già registrata
        let (w, h) = (state.px(300), state.px(44));
        let mut area = RECT::default();
        SystemParametersInfoW(SPI_GETWORKAREA, 0, Some((&raw mut area).cast()), Default::default())?;
        let window = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class.lpszClassName,
            w!("PIRI"),
            WS_POPUP,
            area.right - w - state.px(16),
            area.bottom - h - state.px(16),
            w,
            h,
            None,
            None,
            None,
            None,
        )?;
        SetWindowLongPtrW(window, GWLP_USERDATA, state as *const State as isize);
        let round = state.px(16);
        SetWindowRgn(window, Some(CreateRoundRectRgn(0, 0, w + 1, h + 1, round, round)), false);
        let _ = ShowWindow(window, SW_SHOWNOACTIVATE);
        // Torna davanti se un altro programma la copre.
        SetTimer(Some(window), 1, 1000, None);
        Ok(window)
    }
}

unsafe extern "system" fn events(window: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: il puntatore è nullo prima di `create` e poi valido finché esiste la finestra.
    unsafe {
        let Some(state) = (GetWindowLongPtrW(window, GWLP_USERDATA) as *const State).as_ref() else {
            return DefWindowProcW(window, msg, wp, lp);
        };
        match msg {
            WM_PAINT => paint(window, state),
            WM_NCHITTEST => {
                // Si trascina ovunque tranne che sul pulsante.
                let mut p = POINT { x: lp.0 as i16 as i32, y: (lp.0 >> 16) as i16 as i32 };
                let _ = ScreenToClient(window, &mut p);
                let hit = if PtInRect(&state.button(), p).as_bool() { HTCLIENT } else { HTCAPTION };
                return LRESULT(hit as isize);
            }
            WM_LBUTTONUP | WM_CLOSE => (state.stop)(),
            WM_TIMER => {
                let _ = SetWindowPos(
                    window,
                    Some(HWND_TOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
            }
            FINISHED => {
                let _ = DestroyWindow(window);
            }
            WM_DESTROY => PostQuitMessage(0),
            _ => return DefWindowProcW(window, msg, wp, lp),
        }
        LRESULT(0)
    }
}

unsafe fn paint(window: HWND, s: &State) {
    let color = |rgb: u32| COLORREF((rgb & 0xff) << 16 | rgb & 0xff00 | rgb >> 16);
    // SAFETY: ogni oggetto GDI creato viene deselezionato e liberato.
    unsafe {
        let mut p = PAINTSTRUCT::default();
        let dc = BeginPaint(window, &mut p);
        let (back, dot, soft) = (
            CreateSolidBrush(color(0x1c1e22)),
            CreateSolidBrush(color(0x2f6bff)),
            CreateSolidBrush(color(0x33363d)),
        );
        let font = CreateFontW(
            -s.px(13), 0, 0, 0, 400, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY, 0, w!("Segoe UI"),
        );
        let (old_brush, old_font) = (SelectObject(dc, dot.into()), SelectObject(dc, font.into()));
        let old_pen = SelectObject(dc, GetStockObject(NULL_PEN));
        FillRect(dc, &RECT { left: 0, top: 0, right: s.px(300), bottom: s.px(44) }, back);
        let _ = Ellipse(dc, s.px(14), s.px(18), s.px(23), s.px(27));
        SelectObject(dc, soft.into());
        let b = s.button();
        let _ = RoundRect(dc, b.left, b.top, b.right, b.bottom, s.px(12), s.px(12));
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, color(0xf1f2f4));
        let line = DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX;
        let mut area = RECT { left: s.px(34), top: 0, right: s.px(188), bottom: s.px(44) };
        DrawTextW(dc, &mut s.text.clone(), &mut area, line | DT_END_ELLIPSIS);
        let label: PCWSTR = if italian() { w!("Interrompi") } else { w!("Stop") };
        DrawTextW(dc, &mut label.as_wide().to_vec(), &mut s.button(), line | DT_CENTER);
        SelectObject(dc, old_pen);
        SelectObject(dc, old_font);
        SelectObject(dc, old_brush);
        for o in [back.into(), dot.into(), soft.into(), font.into()] {
            let _: HGDIOBJ = o;
            let _ = DeleteObject(o);
        }
        let _ = EndPaint(window, &p);
    }
}
