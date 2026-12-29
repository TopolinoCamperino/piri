//! Cattura dello schermo: Desktop Duplication (dalla GPU), con GDI come riserva.

use super::{Rect, screens};
use crate::codec::Picture;
use std::time::{Duration, Instant};
use windows::{
    Win32::{
        Foundation::HMODULE,
        Graphics::{
            Direct3D::D3D_DRIVER_TYPE_UNKNOWN,
            Direct3D11::*,
            Dxgi::{Common::*, *},
            Gdi::*,
        },
    },
    core::Interface,
};

type Result<T> = std::result::Result<T, String>;

pub struct Screen {
    rect: Rect,
    gpu: Option<Duplication>,
    /// Quando ritentare con la GPU dopo un errore.
    retry: Instant,
    first: bool,
    scratch: Vec<u8>,
}

impl Screen {
    /// Restituisce anche il numero dello schermo davvero aperto.
    pub fn open(index: u8) -> Result<(Self, u8)> {
        let all = screens();
        let index = if (index as usize) < all.len() { index } else { 0 };
        let rect = *all.get(index as usize).ok_or("nessuno schermo collegato")?;
        let gpu = Duplication::new(rect).ok();
        let retry = Instant::now() + Duration::from_secs(1);
        Ok((Self { rect, gpu, retry, first: true, scratch: Vec::new() }, index))
    }

    pub fn rect(&self) -> Rect {
        self.rect
    }

    /// Aspetta al massimo `wait` e dice se `pic` contiene un'immagine nuova.
    pub fn grab(&mut self, pic: &mut Picture, wait: Duration) -> Result<bool> {
        if self.first {
            // Subito un'immagine completa, anche se sullo schermo non cambia nulla.
            grab_gdi(self.rect, pic)?;
            self.first = false;
            return Ok(true);
        }
        if let Some(gpu) = &mut self.gpu {
            match gpu.grab(pic, wait) {
                Ok(new) => return Ok(new),
                Err(_) => self.gpu = None,
            }
        }
        if Instant::now() >= self.retry {
            self.retry = Instant::now() + Duration::from_secs(1);
            // Risoluzione o disposizione degli schermi cambiate: si riapre da capo.
            if !screens().contains(&self.rect) {
                return Err("schermo cambiato".into());
            }
            self.gpu = Duplication::new(self.rect).ok();
        }
        std::thread::sleep(wait.max(Duration::from_millis(15)));
        std::mem::swap(&mut self.scratch, &mut pic.data);
        let done = grab_gdi(self.rect, pic);
        if done.is_err() {
            // Desktop protetto (UAC, blocco): resta l'ultima immagine.
            std::mem::swap(&mut self.scratch, &mut pic.data);
            return Ok(false);
        }
        Ok(self.scratch != pic.data)
    }
}

struct Duplication {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    output: IDXGIOutputDuplication,
    staging: Option<(ID3D11Texture2D, u32, u32)>,
}

impl Duplication {
    fn new(rect: Rect) -> windows::core::Result<Self> {
        // SAFETY: chiamate COM con puntatori a variabili locali valide.
        unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
            let mut a = 0;
            while let Ok(adapter) = factory.EnumAdapters(a) {
                a += 1;
                let mut o = 0;
                while let Ok(output) = adapter.EnumOutputs(o) {
                    o += 1;
                    let desc = output.GetDesc()?;
                    let c = desc.DesktopCoordinates;
                    let here = Rect { left: c.left, top: c.top, right: c.right, bottom: c.bottom };
                    let upright = matches!(
                        desc.Rotation,
                        DXGI_MODE_ROTATION_IDENTITY | DXGI_MODE_ROTATION_UNSPECIFIED
                    );
                    if here != rect || !upright {
                        continue;
                    }
                    let (mut device, mut context) = (None, None);
                    D3D11CreateDevice(
                        &adapter,
                        D3D_DRIVER_TYPE_UNKNOWN,
                        HMODULE::default(),
                        D3D11_CREATE_DEVICE_FLAG(0),
                        None,
                        D3D11_SDK_VERSION,
                        Some(&mut device),
                        None,
                        Some(&mut context),
                    )?;
                    let (Some(device), Some(context)) = (device, context) else { continue };
                    let output = output.cast::<IDXGIOutput1>()?.DuplicateOutput(&device)?;
                    return Ok(Self { device, context, output, staging: None });
                }
            }
            Err(DXGI_ERROR_NOT_FOUND.into())
        }
    }

    fn grab(&mut self, pic: &mut Picture, wait: Duration) -> windows::core::Result<bool> {
        // SAFETY: ogni fotogramma acquisito viene rilasciato prima di uscire.
        unsafe {
            let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
            let mut frame = None;
            match self.output.AcquireNextFrame(wait.as_millis() as u32, &mut info, &mut frame) {
                Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(false),
                other => other?,
            }
            // Senza una nuova presentazione si è mosso solo il puntatore.
            let copied = match frame {
                Some(f) if info.LastPresentTime != 0 => self.copy(&f, pic).map(|_| true),
                _ => Ok(false),
            };
            self.output.ReleaseFrame()?;
            copied
        }
    }

    unsafe fn copy(&mut self, frame: &IDXGIResource, pic: &mut Picture) -> windows::core::Result<()> {
        // SAFETY: la texture di appoggio ha formato e dimensioni di quella acquisita,
        // e le righe lette stanno dentro la memoria mappata.
        unsafe {
            let source: ID3D11Texture2D = frame.cast()?;
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            source.GetDesc(&mut desc);
            if desc.Format != DXGI_FORMAT_B8G8R8A8_UNORM {
                return Err(DXGI_ERROR_UNSUPPORTED.into());
            }
            let (w, h) = (desc.Width, desc.Height);
            if !matches!(self.staging, Some((_, sw, sh)) if (sw, sh) == (w, h)) {
                desc.Usage = D3D11_USAGE_STAGING;
                desc.BindFlags = 0;
                desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
                desc.MiscFlags = 0;
                let mut texture = None;
                self.device.CreateTexture2D(&desc, None, Some(&mut texture))?;
                self.staging = texture.map(|t| (t, w, h));
            }
            let Some((staging, ..)) = &self.staging else { return Err(DXGI_ERROR_INVALID_CALL.into()) };
            self.context.CopyResource(staging, &source);
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            self.context.Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
            let row = w as usize * 4;
            pic.width = w as usize;
            pic.height = h as usize;
            pic.data.clear();
            for y in 0..h as usize {
                let line = (map.pData as *const u8).add(y * map.RowPitch as usize);
                pic.data.extend_from_slice(std::slice::from_raw_parts(line, row));
            }
            self.context.Unmap(staging, 0);
            Ok(())
        }
    }
}

fn grab_gdi(rect: Rect, pic: &mut Picture) -> Result<()> {
    let (w, h) = (rect.right - rect.left, rect.bottom - rect.top);
    let size = w as usize * h as usize * 4;
    let mut data = std::mem::take(&mut pic.data);
    data.resize(size, 0);
    // SAFETY: `data` contiene esattamente h righe da w pixel a 32 bit; ogni oggetto GDI creato è liberato.
    let ok = unsafe {
        let screen = GetDC(None);
        let mem = CreateCompatibleDC(Some(screen));
        let bitmap = CreateCompatibleBitmap(screen, w, h);
        let old = SelectObject(mem, bitmap.into());
        let drawn = BitBlt(mem, 0, 0, w, h, Some(screen), rect.left, rect.top, SRCCOPY).is_ok();
        SelectObject(mem, old);
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h, // dall'alto verso il basso
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let lines = GetDIBits(
            mem,
            bitmap,
            0,
            h as u32,
            Some(data.as_mut_ptr().cast()),
            &mut info,
            DIB_RGB_COLORS,
        );
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);
        drawn && lines == h
    };
    *pic = Picture { width: w as usize, height: h as usize, data };
    if ok { Ok(()) } else { Err("schermo non leggibile".into()) }
}
