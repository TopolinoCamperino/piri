//! H.264 con OpenH264. Il codificatore riceve BGRA, il decodificatore produce RGBA.

use openh264::{
    OpenH264API,
    decoder::{Decoder, DecoderConfig},
    encoder::{
        BitRate, Complexity, Encoder, EncoderConfig, FrameRate, RateControlMode, UsageType, VuiConfig,
    },
    formats::{YUVSlices, YUVSource},
};
use openh264_sys2::{
    ENCODER_OPTION_BITRATE, ENCODER_OPTION_SVC_ENCODE_PARAM_EXT, SBitrateInfo, SEncParamExt,
    SM_FIXEDSLCNUM_SLICE, SPATIAL_LAYER_ALL,
};
use yuv::{
    BufferStoreMut, YuvConversionMode, YuvPlanarImage, YuvPlanarImageMut, YuvRange, YuvStandardMatrix,
};

type Result<T> = std::result::Result<T, String>;

const RANGE: YuvRange = YuvRange::Limited;
const MATRIX: YuvStandardMatrix = YuvStandardMatrix::Bt709;

/// Un'immagine BGRA senza spazi tra le righe.
#[derive(Default, Clone)]
pub struct Picture {
    pub width: usize,
    pub height: usize,
    pub data: Vec<u8>,
}

impl Picture {
    /// Dimezza finché rientra nei limiti di H.264 livello 5.2.
    fn shrink(&self) -> Option<Picture> {
        let (long, short) = (self.width.max(self.height), self.width.min(self.height));
        if long <= 3840 && short <= 2160 {
            return None;
        }
        let (w, h, stride) = (self.width / 2, self.height / 2, self.width * 4);
        let mut data = Vec::with_capacity(w * h * 4);
        for rows in self.data.chunks_exact(stride * 2).take(h) {
            let (a, b) = rows.split_at(stride);
            for (p, q) in a.chunks_exact(8).zip(b.chunks_exact(8)).take(w) {
                for c in 0..4 {
                    let sum = p[c] as u16 + p[c + 4] as u16 + q[c] as u16 + q[c + 4] as u16;
                    data.push((sum / 4) as u8);
                }
            }
        }
        let half = Picture { width: w, height: h, data };
        half.shrink().or(Some(half))
    }
}

pub struct VideoEncoder {
    inner: Encoder,
    size: (usize, usize),
    yuv: Vec<u8>,
    bps: u32,
}

impl VideoEncoder {
    pub fn new(bps: u32) -> Result<Self> {
        let config = EncoderConfig::new()
            // La modalità "schermo" comprime meglio ma costa quasi il triplo del tempo.
            .usage_type(UsageType::CameraVideoRealTime)
            .rate_control_mode(RateControlMode::Bitrate)
            .bitrate(BitRate::from_bps(bps))
            .max_frame_rate(FrameRate::from_hz(60.0))
            .complexity(Complexity::Low)
            .skip_frames(false)
            .scene_change_detect(false)
            .adaptive_quantization(false)
            .background_detection(false)
            .num_threads(threads())
            .vui(VuiConfig::bt709());
        let inner =
            Encoder::with_api_config(OpenH264API::from_source(), config).map_err(|e| e.to_string())?;
        Ok(Self { inner, size: (0, 0), yuv: Vec::new(), bps })
    }

    pub fn set_bitrate(&mut self, bps: u32) {
        self.bps = bps;
        if self.size == (0, 0) {
            return;
        }
        let mut info = SBitrateInfo { iLayer: SPATIAL_LAYER_ALL, iBitrate: bps as i32 };
        // SAFETY: il codificatore è inizializzato e `info` è la struttura attesa dall'opzione.
        unsafe {
            self.inner.raw_api().set_option(ENCODER_OPTION_BITRATE, (&raw mut info).cast());
        }
    }

    pub fn encode(&mut self, pic: &Picture) -> Result<Vec<u8>> {
        let half = pic.shrink();
        let pic = half.as_ref().unwrap_or(pic);
        let (w, h) = (pic.width & !1, pic.height & !1);
        if w < 16 || h < 16 {
            return Err("schermo troppo piccolo".into());
        }
        if self.size != (w, h) || self.yuv.is_empty() {
            // Dimensioni nuove: si riparte da zero, con un fotogramma completo.
            if self.size != (0, 0) {
                *self = Self::new(self.bps)?;
            }
            self.yuv = vec![0; w * h * 3 / 2];
        }
        let mut yuv = std::mem::take(&mut self.yuv);
        let (y, uv) = yuv.split_at_mut(w * h);
        let (u, v) = uv.split_at_mut(w * h / 4);
        let mut planes = YuvPlanarImageMut {
            y_plane: BufferStoreMut::Borrowed(y),
            y_stride: w as u32,
            u_plane: BufferStoreMut::Borrowed(u),
            u_stride: w as u32 / 2,
            v_plane: BufferStoreMut::Borrowed(v),
            v_stride: w as u32 / 2,
            width: w as u32,
            height: h as u32,
        };
        yuv::bgra_to_yuv420(
            &mut planes,
            &pic.data,
            pic.width as u32 * 4,
            RANGE,
            MATRIX,
            YuvConversionMode::Balanced,
        )
        .map_err(|e| format!("{e:?}"))?;
        let src = YUVSlices::new((y, u, v), (w, h), (w, w / 2, w / 2));
        let first = self.size != (w, h);
        let mut out = self.inner.encode(&src).map_err(|e| e.to_string())?.to_vec();
        self.size = (w, h);
        if first && self.split_work() {
            // Il primo fotogramma è servito solo ad avviare il codificatore.
            self.inner.force_intra_frame();
            out = self.inner.encode(&src).map_err(|e| e.to_string())?.to_vec();
        }
        self.yuv = yuv;
        Ok(out)
    }

    /// Divide ogni fotogramma in fasce codificate in parallelo.
    fn split_work(&mut self) -> bool {
        let n = threads();
        if n < 2 {
            return false;
        }
        let mut p = SEncParamExt::default();
        // SAFETY: il codificatore è inizializzato; `p` è la struttura attesa in lettura e scrittura.
        unsafe {
            let api = self.inner.raw_api();
            if api.get_option(ENCODER_OPTION_SVC_ENCODE_PARAM_EXT, (&raw mut p).cast()) != 0 {
                return false;
            }
            p.iMultipleThreadIdc = n;
            p.sSpatialLayers[0].sSliceArgument.uiSliceMode = SM_FIXEDSLCNUM_SLICE;
            p.sSpatialLayers[0].sSliceArgument.uiSliceNum = n as u32;
            api.set_option(ENCODER_OPTION_SVC_ENCODE_PARAM_EXT, (&raw mut p).cast()) == 0
        }
    }
}

/// Metà dei processori, tra 1 e 4: il PC controllato deve restare reattivo.
fn threads() -> u16 {
    (std::thread::available_parallelism().map_or(1, |n| n.get()) / 2).clamp(1, 4) as u16
}

pub struct VideoDecoder(Decoder);

impl VideoDecoder {
    pub fn new() -> Result<Self> {
        Decoder::with_api_config(OpenH264API::from_source(), DecoderConfig::new())
            .map(Self)
            .map_err(|e| e.to_string())
    }

    /// Decodifica e scrive l'immagine RGBA nel buffer creato da `target(larghezza, altezza)`.
    pub fn decode<B: AsMut<[u8]>>(
        &mut self,
        data: &[u8],
        target: impl FnOnce(u32, u32) -> B,
    ) -> Result<Option<B>> {
        let Some(img) = self.0.decode(data).map_err(|e| e.to_string())? else { return Ok(None) };
        let (w, h) = img.dimensions();
        let (ys, us, vs) = img.strides();
        let planes = YuvPlanarImage {
            y_plane: img.y(),
            y_stride: ys as u32,
            u_plane: img.u(),
            u_stride: us as u32,
            v_plane: img.v(),
            v_stride: vs as u32,
            width: w as u32,
            height: h as u32,
        };
        let mut out = target(w as u32, h as u32);
        yuv::yuv420_to_rgba(&planes, out.as_mut(), w as u32 * 4, RANGE, MATRIX)
            .map_err(|e| format!("{e:?}"))?;
        Ok(Some(out))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn screen(w: usize, h: usize, t: usize) -> Picture {
        let mut data = Vec::with_capacity(w * h * 4);
        for y in 0..h {
            for x in 0..w {
                // Righe simili a testo, con una finestra in movimento.
                let window = x > 100 + t * 8 && x < 700 + t * 8 && y > 200 && y < 600;
                let ink = (x / 3 * 7 + y / 14 * 13) % 11 < 4 && y % 14 < 9;
                let px = match (window, ink) {
                    (true, _) => [200, 80, 40, 255],
                    (_, true) => [30, 30, 30, 255],
                    _ => [245, 245, 245, 255],
                };
                data.extend_from_slice(&px);
            }
        }
        Picture { width: w, height: h, data }
    }

    fn error(pic: &Picture, rgba: &[u8], w: usize) -> f64 {
        let h = rgba.len() / 4 / w;
        let mut sum = 0u64;
        for y in 0..h {
            for x in 0..w {
                let a = &pic.data[(y * pic.width + x) * 4..][..4];
                let b = &rgba[(y * w + x) * 4..][..4];
                sum += a[2].abs_diff(b[0]) as u64 + a[1].abs_diff(b[1]) as u64 + a[0].abs_diff(b[2]) as u64;
            }
        }
        sum as f64 / (w * h * 3) as f64
    }

    #[test]
    fn picture_survives_including_odd_sizes_and_resizes() {
        let mut enc = VideoEncoder::new(20_000_000).unwrap();
        let mut dec = VideoDecoder::new().unwrap();
        for (w, h) in [(1280, 720), (1367, 767), (800, 600)] {
            let mut last = (Vec::new(), 0);
            for t in 0..12 {
                // Le ultime ripetono la stessa immagine, come a schermo fermo.
                let data = enc.encode(&screen(w, h, t.min(3))).unwrap();
                let mut size = 0;
                let rgba = dec
                    .decode(&data, |w, h| {
                        size = w as usize;
                        assert_eq!(h as usize, h as usize & !1);
                        vec![0u8; (w * h * 4) as usize]
                    })
                    .unwrap()
                    .expect("ogni fotogramma deve uscire subito, senza attese");
                last = (rgba, size);
            }
            assert_eq!(last.1, w & !1);
            let e = error(&screen(w, h, 3), &last.0, last.1);
            assert!(e < 6.0, "errore medio {e} a {w}x{h}");
        }
    }

    #[test]
    fn huge_screens_are_halved() {
        let half = screen(5120, 1440, 0).shrink().unwrap();
        assert_eq!((half.width, half.height, half.data.len()), (2560, 720, 2560 * 720 * 4));
        assert!(screen(3840, 2160, 0).shrink().is_none());
    }

    /// cargo test --profile fast speed -- --nocapture --ignored
    #[test]
    #[ignore = "misura, non verifica"]
    fn speed() {
        for (w, h) in [(1920, 1080), (3840, 2160)] {
            let pics: Vec<_> = (0..10).map(|t| screen(w, h, t)).collect();
            let mut enc = VideoEncoder::new(10_000_000).unwrap();
            let mut dec = VideoDecoder::new().unwrap();
            let d = enc.encode(&pics[0]).unwrap();
            dec.decode(&d, |w, h| vec![0u8; (w * h * 4) as usize]).unwrap().unwrap();
            let (mut te, mut td, mut bytes) = (0.0, 0.0, 0);
            for i in 0..60 {
                let t = Instant::now();
                let d = enc.encode(&pics[i % 10]).unwrap();
                te += t.elapsed().as_secs_f64();
                bytes += d.len();
                let t = Instant::now();
                dec.decode(&d, |w, h| vec![0u8; (w * h * 4) as usize]).unwrap().unwrap();
                td += t.elapsed().as_secs_f64();
            }
            println!(
                "{w}x{h}: codifica {:.1} ms, decodifica {:.1} ms, {:.1} Mbit/s a 60 fps",
                te / 60.0 * 1e3, td / 60.0 * 1e3, bytes as f64 * 8.0 / 1e6
            );
        }
    }
}
