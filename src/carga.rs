//! Hilos que leen y decodifican. La interfaz dice qué quiere y en qué orden; aquí se obedece.

use crate::foto::{self, *};
use crate::origen::{Foto, Lugar};
use eframe::egui::ColorImage;
use std::collections::HashSet;
use std::sync::{Arc, Condvar, Mutex, mpsc::{Receiver, Sender, channel}};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Que { Cabeza, Mini, Vista, Completa, Nitidez }
pub type Tarea = (Que, usize);

/// Rojo, verde y azul en 64 tramos, y el % de píxeles quemados y negros.
#[derive(Clone)]
pub struct Histo { pub rgb: [[f32; 64]; 3], pub quemado: f32, pub negro: f32 }

pub enum Dato {
    Cabeza(Meta, Option<ColorImage>),
    Mini(ColorImage),
    Vista(ColorImage, ColorImage, Histo),
    /// Foto entera, la misma a media resolución (para verla encajada sin dientes) y su nitidez.
    Completa(ColorImage, ColorImage, Option<f32>),
    Nitidez(f32),
}

pub struct Mensaje { pub sesion: u64, pub tarea: Tarea, pub dato: Fallo<Dato> }

#[derive(Default)]
struct Cola { sesion: u64, fotos: Arc<Vec<Foto>>, pedidos: Vec<Tarea>, en_vuelo: HashSet<(u64, Tarea)>, usb: bool }

pub struct Cargador { cola: Arc<(Mutex<Cola>, Condvar)>, pub rx: Receiver<Mensaje> }

const MINI: usize = 288;
/// Lado máximo de una textura en la tarjeta gráfica.
const TEXTURA: usize = 8192;

impl Cargador {
    pub fn nuevo(despertar: impl Fn() + Send + Clone + 'static) -> Self {
        let (tx, rx) = channel();
        let cola = Arc::new((Mutex::new(Cola::default()), Condvar::new()));
        for _ in 0..std::thread::available_parallelism().map_or(4, |n| n.get()).clamp(2, 8) {
            let (c, tx, d) = (cola.clone(), tx.clone(), despertar.clone());
            std::thread::spawn(move || trabajar(&c, &tx, &d));
        }
        Self { cola, rx }
    }

    pub fn abrir(&self, sesion: u64, fotos: Arc<Vec<Foto>>) {
        let mut c = self.cola.0.lock().unwrap();
        c.usb = fotos.first().is_some_and(|f| matches!(f.principal().lugar, Lugar::Mtp(..)));
        (c.sesion, c.fotos) = (sesion, fotos);
        c.pedidos.clear();
    }

    pub fn pedir(&self, v: Vec<Tarea>) {
        self.cola.0.lock().unwrap().pedidos = v;
        self.cola.1.notify_all();
    }
}

impl Cola {
    /// Las lecturas de archivos enteros se limitan para que no ahoguen la foto que se está mirando.
    fn siguiente(&self) -> Option<usize> {
        if self.usb && !self.en_vuelo.is_empty() { return None }
        let vuelan = |q: Que| self.en_vuelo.iter().filter(|t| t.1.0 == q).count();
        let (completas, nitideces) = (vuelan(Que::Completa), vuelan(Que::Nitidez));
        self.pedidos.iter().position(|t| {
            !self.en_vuelo.contains(&(self.sesion, *t)) && match t.0 {
                Que::Completa => completas < 2,
                Que::Nitidez => nitideces < 1,
                _ => true,
            }
        })
    }
}

fn trabajar(c: &(Mutex<Cola>, Condvar), tx: &Sender<Mensaje>, despertar: &impl Fn()) {
    loop {
        let (sesion, fotos, tarea) = {
            let mut g = c.0.lock().unwrap();
            loop {
                if let Some(p) = g.siguiente() {
                    let t = g.pedidos.remove(p);
                    let s = g.sesion;
                    g.en_vuelo.insert((s, t));
                    break (s, g.fotos.clone(), t);
                }
                g = c.1.wait(g).unwrap();
            }
        };
        // Un archivo raro no puede tumbar el hilo.
        let dato = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| hacer(&fotos[tarea.1], tarea.0)))
            .unwrap_or_else(|_| Err("archivo dañado".into()));
        if tx.send(Mensaje { sesion, tarea, dato }).is_err() { return }
        c.0.lock().unwrap().en_vuelo.remove(&(sesion, tarea));
        c.1.notify_all();
        despertar();
    }
}

fn vista(f: &Foto) -> Fallo<ColorImage> {
    let a = f.principal();
    if f.raw.is_none() {
        let b = a.todo()?;
        return Ok(orientar(reducir(&jpeg(&b)?, 1920), meta(&b).orientacion));
    }
    let m = meta(&a.leer(0, CABEZA)?);
    // El mayor puede ser un RAW comprimido como JPEG sin pérdida: entonces se prueba el siguiente.
    let mut e = "el RAW no lleva vista previa".to_string();
    for j in &m.jpegs {
        match a.leer(j.0, j.1).and_then(|b| jpeg(&b)) {
            Ok(im) => return Ok(orientar(if im.width().max(im.height()) > 2600 { reducir(&im, 1920) } else { im }, m.orientacion)),
            Err(x) => e = x,
        }
    }
    Err(e)
}

fn completa(f: &Foto, solo_medir: bool) -> Fallo<Dato> {
    if let Some(j) = &f.jpg {
        let b = j.todo()?;
        let im = jpeg(&b)?;
        let n = nitidez_jpeg(&im);
        return Ok(if solo_medir { Dato::Nitidez(n) } else { entera(orientar(im, meta(&b).orientacion), Some(n)) });
    }
    let b = f.principal().todo()?;
    let m = meta(&b);
    let guia = if solo_medir { None } else {
        m.jpegs.iter().find_map(|j| b.get(j.0 as usize..(j.0 + j.1) as usize).and_then(|x| jpeg(x).ok()))
    };
    let s = sensor(b)?;
    let n = s.nitidez();
    if solo_medir { return n.map(Dato::Nitidez).ok_or("sensor no compatible".into()) }
    Ok(entera(orientar(s.revelar(guia.as_ref())?, m.orientacion), n))
}

fn entera(im: ColorImage, n: Option<f32>) -> Dato {
    let im = if im.width().max(im.height()) > TEXTURA { reducir(&im, TEXTURA) } else { im };
    let media = reducir(&im, im.width().max(im.height()) / 2);
    Dato::Completa(im, media, n)
}

fn histo(im: &ColorImage) -> Histo {
    let mut h = Histo { rgb: [[0.0; 64]; 3], quemado: 0.0, negro: 0.0 };
    let n = 100.0 / im.pixels().len() as f32;
    for p in im.pixels() {
        let c = p.to_array();
        for k in 0..3 { h.rgb[k][c[k] as usize / 4] += n }
        if c[..3].iter().any(|v| *v >= 254) { h.quemado += n }
        if c[..3].iter().all(|v| *v <= 1) { h.negro += n }
    }
    h
}

fn hacer(f: &Foto, que: Que) -> Fallo<Dato> {
    Ok(match que {
        Que::Cabeza => {
            let b = f.principal().leer(0, CABEZA)?;
            let m = foto::meta(&b);
            let mini = m.jpegs.last().and_then(|j| b.get(j.0 as usize..(j.0 + j.1) as usize)).and_then(|x| jpeg(x).ok());
            let mini = mini.map(|i| orientar(sin_bandas(i), m.orientacion));
            Dato::Cabeza(m, mini)
        }
        Que::Mini => Dato::Mini(reducir(&vista(f)?, MINI)),
        Que::Vista => { let v = vista(f)?; let (m, h) = (reducir(&v, MINI), histo(&v)); Dato::Vista(v, m, h) }
        Que::Completa => completa(f, false)?,
        // Por cable, leer cada RAW entero bloquearía la cámara: se mide en la vista previa.
        Que::Nitidez if matches!(f.principal().lugar, Lugar::Mtp(..)) => Dato::Nitidez(nitidez_jpeg(&vista(f)?)),
        Que::Nitidez => completa(f, true)?,
    })
}
