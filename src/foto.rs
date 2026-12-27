//! Lee fotos: metadatos, JPEG incrustado, revelado rápido del RAW y nitidez.

use eframe::egui::{Color32, ColorImage};
use rayon::prelude::*;
use std::sync::Arc;

pub const RAW: &[&str] = &["arw", "sr2", "nef", "cr2", "dng", "pef"];
pub const JPG: &[&str] = &["jpg", "jpeg"];
/// En la NEX-5R los metadatos y la miniatura caben en los primeros 50 KB.
pub const CABEZA: u64 = 64 * 1024;

pub type Fallo<T> = Result<T, String>;

#[derive(Default, Clone, Debug, PartialEq)]
pub struct Meta {
    pub fecha: String,
    pub segundos: f64,
    pub camara: String,
    pub objetivo: String,
    pub exposicion: f64,
    pub diafragma: f64,
    pub iso: u32,
    pub focal: f64,
    pub orientacion: u32,
    /// Tamaño real de la foto ya girada, aunque solo tengamos la vista previa.
    pub ancho: u32,
    pub alto: u32,
    /// JPEG incrustados (posición, bytes), de mayor a menor.
    pub jpegs: Vec<(u64, u64)>,
}

struct Tiff<'a> {
    b: &'a [u8],
    base: usize,
    le: bool,
}

impl Tiff<'_> {
    fn u16(&self, o: usize) -> Option<u32> {
        let s: [u8; 2] = self.b.get(self.base + o..self.base + o + 2)?.try_into().ok()?;
        Some(if self.le { u16::from_le_bytes(s) } else { u16::from_be_bytes(s) } as u32)
    }
    fn u32(&self, o: usize) -> Option<u32> {
        let s: [u8; 4] = self.b.get(self.base + o..self.base + o + 4)?.try_into().ok()?;
        Some(if self.le { u32::from_le_bytes(s) } else { u32::from_be_bytes(s) })
    }

    /// Recorre un IFD y devuelve la posición del siguiente (0 si no hay más).
    fn ifd(&self, pos: usize, m: &mut Meta, nivel: u8) -> Option<usize> {
        let n = self.u16(pos)? as usize;
        let (mut jpg, mut tira, mut comp) = ((0, 0), (0, 0), 0);
        for i in 0..n {
            let e = pos + 2 + i * 12;
            let (tag, tipo, cuantos) = (self.u16(e)?, self.u16(e + 2)?, self.u32(e + 4)? as usize);
            let tam = match tipo { 1 | 2 | 6 | 7 => 1, 3 | 8 => 2, 5 | 10 | 12 => 8, _ => 4 };
            let v = if cuantos.saturating_mul(tam) <= 4 { e + 8 } else { self.u32(e + 8)? as usize };
            let num = || if tipo == 3 { self.u16(v) } else { self.u32(v) }.unwrap_or(0);
            let razon = || match (self.u32(v), self.u32(v + 4)) {
                (Some(a), Some(b)) if b != 0 && matches!(tipo, 5 | 10) => a as f64 / b as f64,
                _ => 0.0,
            };
            let texto = || {
                let s = self.b.get(self.base + v..self.base + v + cuantos).unwrap_or(&[]);
                String::from_utf8_lossy(s).trim_matches(['\0', ' ']).to_string()
            };
            match tag {
                0x100 | 0xA002 => m.ancho = m.ancho.max(num()),
                0x101 | 0xA003 => m.alto = m.alto.max(num()),
                0x103 => comp = num(),
                0x110 => m.camara = texto(),
                0x111 if cuantos == 1 => tira.0 = num(),
                0x117 if cuantos == 1 => tira.1 = num(),
                0x112 if nivel == 0 && m.orientacion == 0 => m.orientacion = num(),
                0x201 => jpg.0 = num(),
                0x202 => jpg.1 = num(),
                0x14A if nivel < 2 => {
                    for k in 0..cuantos.min(8) {
                        if let Some(p) = self.u32(v + k * 4) {
                            self.ifd(p as usize, m, nivel + 1);
                        }
                    }
                }
                0x8769 if nivel < 2 => {
                    self.ifd(num() as usize, m, nivel + 1);
                }
                0x829A => m.exposicion = razon(),
                0x829D => m.diafragma = razon(),
                0x8827 => m.iso = num(),
                0x920A => m.focal = razon(),
                0x9003 => m.fecha = texto(),
                0x9291 => m.segundos = format!("0.{}", texto()).parse().unwrap_or(0.0),
                0xA434 => m.objetivo = texto(),
                _ => {}
            }
        }
        if jpg.1 == 0 && matches!(comp, 6 | 7) {
            jpg = tira;
        }
        if jpg.1 > 0 {
            m.jpegs.push(((self.base + jpg.0 as usize) as u64, jpg.1 as u64));
        }
        self.u32(pos + 2 + n * 12).map(|x| x as usize)
    }
}

/// Segundos desde 1970 de "2013:07:01 18:34:12".
fn segundos(f: &str) -> Option<f64> {
    let n: Vec<i64> = f.split([':', ' ']).map(|x| x.parse().ok()).collect::<Option<_>>()?;
    let [a, m, d, h, min, s] = n[..] else { return None };
    let (y, mm) = if m <= 2 { (a - 1, m + 9) } else { (a, m - 3) };
    let dias = 365 * y + y / 4 - y / 100 + y / 400 + (153 * mm + 2) / 5 + d - 719469;
    Some((dias * 86400 + h * 3600 + min * 60 + s) as f64)
}

/// Lee los metadatos del principio de un RAW con estructura TIFF o de un JPEG.
pub fn meta(b: &[u8]) -> Meta {
    let mut m = Meta::default();
    let base = if b.starts_with(&[0xFF, 0xD8]) {
        segmentos(b).find(|s| s.datos(b).starts_with(b"Exif\0\0")).map(|s| s.ini + 10)
    } else {
        Some(0)
    };
    if let Some(base) = base {
        let t = Tiff { b, base, le: b.get(base) == Some(&b'I') };
        let mut pos = t.u32(4).unwrap_or(0) as usize;
        for _ in 0..4 {
            if pos == 0 { break }
            pos = t.ifd(pos, &mut m, 0).unwrap_or(0);
        }
    }
    m.segundos += segundos(&m.fecha).unwrap_or(0.0);
    m.jpegs.sort_by_key(|j| std::cmp::Reverse(j.1));
    if m.orientacion >= 5 {
        std::mem::swap(&mut m.ancho, &mut m.alto);
    }
    m
}

/// Segmento de cabecera de un JPEG, desde su marca 0xFF.
pub struct Segmento { pub ini: usize, pub fin: usize }
impl Segmento {
    pub fn datos<'a>(&self, b: &'a [u8]) -> &'a [u8] { b.get(self.ini + 4..self.fin).unwrap_or(&[]) }
}
pub fn segmentos(b: &[u8]) -> impl Iterator<Item = Segmento> + '_ {
    let mut p = 2;
    std::iter::from_fn(move || {
        let c = b.get(p..p + 4)?;
        // Solo APPn y COM: a partir de ahí empieza la imagen.
        if c[0] != 0xFF || !(0xE0..=0xEF).contains(&c[1]) && c[1] != 0xFE { return None }
        let s = Segmento { ini: p, fin: p + 2 + u16::from_be_bytes([c[2], c[3]]) as usize };
        p = s.fin;
        Some(s)
    })
}

pub fn jpeg(b: &[u8]) -> Fallo<ColorImage> {
    use zune_jpeg::{JpegDecoder, zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions}};
    let op = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::RGBA);
    let mut d = JpegDecoder::new_with_options(ZCursor::new(b), op);
    let px = d.decode().map_err(|e| e.to_string())?;
    let i = d.info().ok_or("JPEG sin cabecera")?;
    let px = px.chunks_exact(4).map(|c| Color32::from_rgb(c[0], c[1], c[2])).collect();
    Ok(ColorImage::new([i.width as usize, i.height as usize], px))
}

pub fn orientar(im: ColorImage, o: u32) -> ColorImage {
    let [w, h] = im.resolution();
    let (nw, nh, f): (_, _, fn(usize, usize, usize, usize) -> usize) = match o {
        3 => (w, h, |x, y, w, h| (h - 1 - y) * w + w - 1 - x),
        6 => (h, w, |x, y, w, h| (h - 1 - x) * w + y),
        8 => (h, w, |x, y, w, _| x * w + w - 1 - y),
        _ => return im,
    };
    let mut px = vec![Color32::BLACK; w * h];
    px.par_chunks_exact_mut(nw).enumerate().for_each(|(y, fila)| {
        for (x, p) in fila.iter_mut().enumerate() { *p = im.pixels()[f(x, y, w, h)] }
    });
    ColorImage::new([nw, nh], px)
}

/// Reduce promediando, hasta que el lado largo mida `max`.
pub fn reducir(im: &ColorImage, max: usize) -> ColorImage {
    let [w, h] = im.resolution();
    let lado = w.max(h);
    if lado <= max { return im.clone() }
    let (nw, nh) = ((w * max / lado).max(1), (h * max / lado).max(1));
    let (src, mut px) = (im.pixels(), vec![Color32::BLACK; nw * nh]);
    px.par_chunks_exact_mut(nw).enumerate().for_each(|(y, fila)| {
        for (x, d) in fila.iter_mut().enumerate() {
            let (mut s, mut n) = ([0u32; 3], 0);
            for yy in y * h / nh..((y + 1) * h / nh).max(y * h / nh + 1) {
                for p in &src[yy * w + x * w / nw..yy * w + ((x + 1) * w / nw).max(x * w / nw + 1)] {
                    s[0] += p.r() as u32;
                    s[1] += p.g() as u32;
                    s[2] += p.b() as u32;
                    n += 1;
                }
            }
            *d = Color32::from_rgb((s[0] / n) as u8, (s[1] / n) as u8, (s[2] / n) as u8);
        }
    });
    ColorImage::new([nw, nh], px)
}

/// Sony guarda la miniatura 3:2 dentro de un marco 4:3 con bandas negras.
pub fn sin_bandas(im: ColorImage) -> ColorImage {
    if im.resolution() != [160, 120] || im.pixels()[..160 * 5].iter().any(|p| p.r().max(p.g()).max(p.b()) > 24) {
        return im;
    }
    ColorImage::new([160, 106], im.pixels()[160 * 7..160 * 113].to_vec())
}

pub struct Sensor(rawler::RawImage);

pub fn sensor(bytes: Vec<u8>) -> Fallo<Sensor> {
    let src = rawler::rawsource::RawSource::new_from_shared_vec(Arc::new(bytes));
    // rawler puede entrar en pánico con archivos dañados; aquí solo es "no se puede leer".
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        rawler::decode(&src, &Default::default()).map_err(|e| e.to_string())
    }))
    .unwrap_or_else(|_| Err("RAW dañado".into()))
    .map(Sensor)
}

impl Sensor {
    /// (x, y, ancho, alto) útiles, alineados al patrón de Bayer.
    fn zona(&self) -> (usize, usize, usize, usize) {
        let r = &self.0;
        match r.crop_area.or(r.active_area) {
            Some(c) => (c.p.x & !1, c.p.y & !1, c.d.w & !1, c.d.h & !1),
            None => (0, 0, r.width & !1, r.height & !1),
        }
    }

    fn bayer(&self) -> Option<(&[u16], [usize; 4])> {
        use rawler::rawimage::{RawImageData, RawPhotometricInterpretation as F};
        let F::Cfa(c) = &self.0.photometric else { return None };
        let RawImageData::Integer(d) = &self.0.data else { return None };
        let p = [(0, 0), (0, 1), (1, 0), (1, 1)].map(|(y, x)| c.cfa.color_at(y, x));
        let ok = c.cfa.width == 2 && c.cfa.height == 2 && self.0.cpp == 1 && p.iter().all(|&c| c < 3);
        ok.then_some((d, p))
    }

    /// Revela a resolución completa imitando el color de la vista previa de la cámara.
    pub fn revelar(&self, guia: Option<&ColorImage>) -> Fallo<ColorImage> {
        let r = &self.0;
        let (datos, cfa) = self.bayer().ok_or("sensor no compatible")?;
        let (x0, y0, w, h) = self.zona();
        let (negro, blanco) = (r.blacklevel.as_bayer_array(), r.whitelevel.as_bayer_array());
        let wb = if r.wb_coeffs[1] > 0.0 && r.wb_coeffs[0].is_finite() { r.wb_coeffs } else { [2.0, 1.0, 1.5, 1.0] };
        let gan: [f32; 4] = std::array::from_fn(|i| wb[cfa[i]] / wb[1] / (blanco[cfa[i]] - negro[i]).max(1.0));

        // Copia con 2 px de margen en espejo: así el filtro no tiene casos especiales.
        let pw = w + 4;
        let espejo = |i: usize, n: usize| if i < 2 { 2 - i } else if i >= n + 2 { 2 * n - i } else { i - 2 };
        let mut p = vec![0f32; pw * (h + 4)];
        p.par_chunks_exact_mut(pw).enumerate().for_each(|(y, fila)| {
            let sy = espejo(y, h);
            let src = &datos[(y0 + sy) * r.width + x0..][..w];
            for (x, v) in fila.iter_mut().enumerate() {
                let sx = espejo(x, w);
                let c = (sy & 1) * 2 + (sx & 1);
                *v = ((src[sx] as f32 - negro[c]) * gan[c]).clamp(0.0, 1.0);
            }
        });

        let m = matriz(r);
        // Interpolación de Malvar-He-Cutler: nítida y lineal.
        let rgb = |x: usize, y: usize| -> [f32; 3] {
            let i = (y + 2) * pw + x + 2;
            let f = |dy: isize, dx: isize| p[(i as isize + dy * pw as isize + dx) as usize];
            let c = p[i];
            let (ns, eo) = (f(-1, 0) + f(1, 0), f(0, -1) + f(0, 1));
            let (ns2, eo2) = (f(-2, 0) + f(2, 0), f(0, -2) + f(0, 2));
            let dg = f(-1, -1) + f(-1, 1) + f(1, -1) + f(1, 1);
            let yo = (y & 1) * 2 + (x & 1);
            let mut o = [0f32; 3];
            if cfa[yo] == 1 {
                o[1] = c;
                o[cfa[yo ^ 1]] = (5.0 * c + 4.0 * eo - dg - eo2 + 0.5 * ns2) / 8.0;
                o[cfa[yo ^ 2]] = (5.0 * c + 4.0 * ns - dg - ns2 + 0.5 * eo2) / 8.0;
            } else {
                o[cfa[yo]] = c;
                o[1] = (4.0 * c + 2.0 * (ns + eo) - ns2 - eo2) / 8.0;
                o[cfa[yo ^ 3]] = (6.0 * c + 2.0 * dg - 1.5 * (ns2 + eo2)) / 8.0;
            }
            std::array::from_fn(|k| (m[k][0] * o[0] + m[k][1] * o[1] + m[k][2] * o[2]).clamp(0.0, 1.0))
        };

        let tono = tonos(guia, w, h, &rgb);
        let mut px = vec![Color32::BLACK; w * h];
        px.par_chunks_exact_mut(w).enumerate().for_each(|(y, fila)| {
            for (x, d) in fila.iter_mut().enumerate() {
                let c = rgb(x, y);
                let t = |k: usize| tono[k][(c[k].sqrt() * (NIVELES - 1) as f32) as usize];
                *d = Color32::from_rgb(t(0), t(1), t(2));
            }
        });
        Ok(ColorImage::new([w, h], px))
    }

    /// Nitidez medida en los píxeles verdes del sensor, sin revelar.
    pub fn nitidez(&self) -> Option<f32> {
        let (d, cfa) = self.bayer()?;
        let (x0, y0, w, h) = self.zona();
        let g = if cfa[0] == 1 { [0, self.0.width + 1] } else { [1, self.0.width] };
        let negro = self.0.blacklevel.as_bayer_array()[1];
        let (hw, hh) = (w / 2, h / 2);
        let mut l = vec![0f32; hw * hh];
        l.par_chunks_exact_mut(hw).enumerate().for_each(|(y, f)| {
            for (x, v) in f.iter_mut().enumerate() {
                let i = (y0 + y * 2) * self.0.width + x0 + x * 2;
                *v = (d[i + g[0]] as f32 + d[i + g[1]] as f32) * 0.5 - negro;
            }
        });
        Some(nitidez(&l, hw, hh))
    }
}

const NIVELES: usize = 4096;

/// Cámara -> sRGB lineal, con las filas normalizadas para no teñir los grises.
fn matriz(r: &rawler::RawImage) -> [[f32; 3]; 3] {
    use rawler::imgop::xyz::Illuminant::*;
    const ID: [[f32; 3]; 3] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    const S: [[f32; 3]; 3] = [[0.4124564, 0.3575761, 0.1804375], [0.2126729, 0.7151522, 0.0721750], [0.0193339, 0.119192, 0.9503041]];
    let Some((_, cm)) = r.color_matrix_find_first([D65, D55, D50, A]) else { return ID };
    if cm.len() < 9 { return ID }
    let mut a = [[0f32; 3]; 3];
    for i in 0..3 {
        for j in 0..3 { a[i][j] = (0..3).map(|k| cm[i * 3 + k] * S[k][j]).sum() }
        let s: f32 = a[i].iter().sum();
        a[i].iter_mut().for_each(|v| *v /= s);
    }
    let cof = |i: usize, j: usize| {
        let (p, q, u, v) = ((i + 1) % 3, (i + 2) % 3, (j + 1) % 3, (j + 2) % 3);
        a[p][u] * a[q][v] - a[p][v] * a[q][u]
    };
    let det: f32 = (0..3).map(|j| a[0][j] * cof(0, j)).sum();
    if det.abs() < 1e-6 { return ID }
    std::array::from_fn(|i| std::array::from_fn(|j| cof(j, i) / det))
}

/// Curva por canal que iguala el histograma del revelado al del JPEG de la cámara,
/// para que no se note el salto de la vista previa al RAW.
fn tonos(guia: Option<&ColorImage>, w: usize, h: usize, rgb: &(impl Fn(usize, usize) -> [f32; 3] + Sync)) -> [Vec<u8>; 3] {
    let Some(g) = guia else {
        let t: Vec<u8> = (0..NIVELES).map(|i| {
            let v = (i as f32 / (NIVELES - 1) as f32).powi(2);
            ((if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }) * 255.0) as u8
        }).collect();
        return [t.clone(), t.clone(), t];
    };
    let muestras: Vec<[f32; 3]> = (4..h).into_par_iter().step_by(9).flat_map_iter(|y| (4..w).step_by(9).map(move |x| (x, y))).map(|(x, y)| rgb(x, y)).collect();
    std::array::from_fn(|k| {
        let mut a = vec![0f32; NIVELES];
        for m in &muestras { a[(m[k].sqrt() * (NIVELES - 1) as f32) as usize] += 1.0 / muestras.len() as f32 }
        let mut b = [0f32; 256];
        for p in g.pixels() { b[p.to_array()[k] as usize] += 1.0 / g.pixels().len() as f32 }
        let (mut ca, mut cb, mut j) = (0.0, b[0], 0);
        a.iter().map(|v| {
            ca += v;
            while cb < ca - v * 0.5 && j < 255 { j += 1; cb += b[j] }
            j as u8
        }).collect()
    })
}

/// Energía de detalle de las zonas más nítidas, así un fondo borroso no penaliza.
/// Solo sirve para comparar fotos parecidas entre sí.
pub fn nitidez(l: &[f32], w: usize, h: usize) -> f32 {
    const T: usize = 48;
    let media = (l.iter().sum::<f32>() / l.len() as f32).max(1.0);
    let mut z: Vec<f32> = (0..h / T).into_par_iter().flat_map_iter(|ty| (0..w / T).map(move |tx| (tx, ty))).map(|(tx, ty)| {
        let mut s = 0.0;
        for y in ty * T + 1..(ty + 1) * T - 1 {
            for x in tx * T + 1..(tx + 1) * T - 1 {
                let i = y * w + x;
                let d = 4.0 * l[i] - l[i - 1] - l[i + 1] - l[i - w] - l[i + w];
                s += d * d;
            }
        }
        s.sqrt() / T as f32 / media
    }).collect();
    if z.is_empty() { return 0.0 }
    z.sort_by(|a, b| b.total_cmp(a));
    let n = (z.len() / 20).max(1);
    z[..n].iter().sum::<f32>() / n as f32
}

pub fn nitidez_jpeg(im: &ColorImage) -> f32 {
    let l: Vec<f32> = im.pixels().par_iter().map(|p| p.g() as f32).collect();
    nitidez(&l, im.resolution()[0], im.resolution()[1])
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn fechas() {
        assert_eq!(segundos("1970:01:01 00:00:00"), Some(0.0));
        assert_eq!(segundos("2013:07:01 18:34:12"), Some(1372703652.0));
        assert_eq!(segundos("    :  :     :  :  "), None);
    }

    #[test]
    fn basura_no_rompe() {
        for n in [0, 1, 4, 8, 200] { meta(&vec![0xFF; n]); meta(&vec![b'I'; n]); }
        let mut b = b"II*\0\x08\0\0\0\xFF\xFF".to_vec();
        b.extend([0x4A, 1, 4, 0, 255, 255, 255, 255, 8, 0, 0, 0].repeat(20));
        meta(&b);
        assert!(sensor(vec![7; 5000]).is_err());
    }

    #[test]
    fn reducir_promedia() {
        let im = ColorImage::new([4, 2], [0, 100, 40, 60, 100, 200, 50, 50].map(Color32::from_gray).to_vec());
        let r = reducir(&im, 2);
        assert_eq!((r.resolution(), r.pixels()[0].r(), r.pixels()[1].r()), ([2, 1], 100, 50));
    }

    #[test]
    fn girar() {
        let c = |v| Color32::from_gray(v);
        let im = ColorImage::new([3, 2], (0..6).map(c).collect());
        let v = |o| orientar(im.clone(), o).pixels().iter().map(|p| p.r()).collect::<Vec<_>>();
        assert_eq!(v(3), [5, 4, 3, 2, 1, 0]);
        assert_eq!(v(6), [3, 0, 4, 1, 5, 2]);
        assert_eq!(v(8), [2, 5, 1, 4, 0, 3]);
    }

    #[test]
    fn enfocada_gana_a_borrosa() {
        let (w, h) = (480, 480);
        let nit: Vec<f32> = (0..w * h).map(|i| if (i % w / 4 + i / w / 4) % 2 == 0 { 200.0 } else { 50.0 }).collect();
        let bor: Vec<f32> = (0..w * h).map(|i| (0..9).map(|k| nit[(i + k * 1) % (w * h)]).sum::<f32>() / 9.0).collect();
        assert!(nitidez(&nit, w, h) > nitidez(&bor, w, h) * 1.3);
    }

    /// CRIBA_MUESTRA=foto.arw cargo test --release muestra -- --nocapture
    #[test]
    fn muestra() {
        let Ok(ruta) = std::env::var("CRIBA_MUESTRA") else { return };
        let b = std::fs::read(&ruta).unwrap();
        for _ in 0..2 {
            let t = std::time::Instant::now();
            let ms = |que: &str, t: std::time::Instant| println!("{que}: {:.1} ms", t.elapsed().as_secs_f64() * 1e3);
            let m = meta(&b[..CABEZA as usize]);
            ms("cabecera", t);
            println!("{m:?}");
            let j = m.jpegs[0];
            let t = std::time::Instant::now();
            let v = jpeg(&b[j.0 as usize..(j.0 + j.1) as usize]).unwrap();
            ms("vista", t);
            let t = std::time::Instant::now();
            let s = sensor(b.clone()).unwrap();
            ms("decodificar RAW", t);
            let t = std::time::Instant::now();
            println!("nitidez {:?}", s.nitidez());
            ms("nitidez", t);
            let t = std::time::Instant::now();
            let f = s.revelar(Some(&v)).unwrap();
            ms("revelar", t);
            println!("vista {:?} completa {:?}", v.resolution(), f.resolution());
            if let Ok(d) = std::env::var("CRIBA_SALIDA") {
                for (n, i) in [("vista", &v), ("completa", &f)] {
                    let mut o = format!("P6 {} {} 255\n", i.resolution()[0], i.resolution()[1]).into_bytes();
                    o.extend(i.pixels().iter().flat_map(|p| [p.r(), p.g(), p.b()]));
                    std::fs::write(format!("{d}/{n}.ppm"), o).unwrap();
                }
            }
        }
    }
}
