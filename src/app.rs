//! Interfaz. La foto ocupa la ventana; en la tira, lo elegido sube y lo descartado se hunde.

use crate::carga::{Cargador, Dato, Histo, Que, Tarea};
use crate::foto::{Fallo, Meta};
use crate::marcas::{self, Datos, Encargo, Informe, Marca, Progreso};
use crate::origen::{self, Dispositivo, Foto};
use eframe::egui::*;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, atomic::Ordering::Relaxed, mpsc::{Receiver, channel}};
use std::time::{Duration, Instant};

// Grises neutros: cualquier tinte alrededor cambia cómo se ve el color de la foto.
const FONDO: Color32 = Color32::from_gray(28);
const PANEL: Color32 = Color32::from_gray(42);
const TENUE: Color32 = Color32::from_gray(160);
const CLARO: Color32 = Color32::from_gray(240);
const COLORES: [Color32; 5] = [Color32::TRANSPARENT, Color32::from_rgb(226, 74, 66), Color32::from_rgb(232, 188, 60), Color32::from_rgb(84, 180, 104), Color32::from_rgb(78, 142, 226)];
const BARRA: f32 = 44.0;
const TIRA: f32 = 148.0;
const SALTO: f32 = 15.0;

#[derive(PartialEq, Clone, Copy)]
enum Vista { Foto, Cuadricula, Comparar }

#[derive(PartialEq, Clone, Copy)]
enum Filtro { Todas, Elegidas, Descartadas, SinMarcar }

struct Copia { progreso: Arc<Progreso>, total: usize, rx: Receiver<Informe> }

#[derive(Default)]
struct Dialogo { solo_filtro: bool, titulo: String, copia: Option<Copia>, informe: Option<Informe> }

type Escaneo = Receiver<(String, Option<Dispositivo>, Fallo<Vec<Foto>>)>;

pub struct App {
    cargador: Cargador,
    datos: Datos,
    sucio: Option<Instant>,
    dispositivos: Vec<Dispositivo>,
    rx_disp: Receiver<Vec<Dispositivo>>,
    escaneo: Option<Escaneo>,
    aviso: Option<(String, Instant)>,

    sesion: u64,
    titulo: String,
    origen: Option<Dispositivo>,
    fotos: Arc<Vec<Foto>>,
    metas: Vec<Option<Meta>>,
    claves: Vec<String>,
    marcas: Vec<Marca>,
    grupos: Vec<u32>,
    nitidez: Vec<Option<f32>>,
    listas: bool,

    minis: Vec<Option<TextureHandle>>,
    mini_buena: Vec<bool>,
    vistas: HashMap<usize, (TextureHandle, Histo)>,
    /// Entera y a media resolución.
    completas: HashMap<usize, (TextureHandle, TextureHandle)>,
    fallos: HashMap<Tarea, String>,

    /// Todas las fotos por hora de captura, y las que deja ver el filtro.
    todas: Vec<usize>,
    orden: Vec<usize>,
    pos: usize,
    fija: Option<usize>,
    filtro: Filtro,
    min_estrellas: u8,
    vista: Vista,
    zoom: Option<f32>,
    centro: Vec2,
    deshacer: Vec<(Vec<(usize, Marca)>, usize)>,

    info: bool,
    ayuda: bool,
    dialogo: Option<Dialogo>,
    movida: Instant,
    raton: Instant,
    tecla: Instant,
    desliz: f32,
    seguir_cuadricula: bool,
    pantalla_completa: bool,
}

fn mas_px(r: Rect, dy: f32) -> Rect { r.translate(vec2(0.0, dy)) }
fn letra(t: f32) -> FontId { FontId::proportional(t) }
fn gris(v: f32) -> Color32 { Color32::from_gray((v * 255.0) as u8) }

/// Grupos de fotos hechas con un segundo o menos entre una y otra. `v` va por hora.
pub fn rafagas(v: &[f64]) -> Vec<u32> {
    let mut g = 0;
    (0..v.len()).map(|i| {
        if i > 0 && (v[i] <= 0.0 || v[i] - v[i - 1] > 1.0) { g += 1 }
        g
    }).collect()
}

impl App {
    pub fn nueva(cc: &eframe::CreationContext) -> Self {
        estilo(&cc.egui_ctx);
        redondear(cc);
        let ctx = cc.egui_ctx.clone();
        let (tx, rx_disp) = channel();
        let c = ctx.clone();
        origen::vigilar(tx, move || c.request_repaint());
        let ya = Instant::now();
        let mut a = Self {
            cargador: Cargador::nuevo(move || ctx.request_repaint()),
            datos: Datos::cargar(),
            sucio: None, dispositivos: vec![], rx_disp, escaneo: None, aviso: None,
            sesion: 0, titulo: String::new(), origen: None, fotos: Arc::default(), metas: vec![], claves: vec![], marcas: vec![],
            grupos: vec![], nitidez: vec![], listas: false,
            minis: vec![], mini_buena: vec![], vistas: HashMap::new(), completas: HashMap::new(), fallos: HashMap::new(),
            todas: vec![], orden: vec![], pos: 0, fija: None, filtro: Filtro::Todas, min_estrellas: 0,
            vista: Vista::Foto, zoom: None, centro: vec2(0.5, 0.5), deshacer: vec![],
            info: false, ayuda: false, dialogo: None, movida: ya, raton: ya, tecla: ya, desliz: 0.0,
            seguir_cuadricula: true, pantalla_completa: false,
        };
        if let Some(p) = std::env::args_os().nth(1) { a.abrir_carpeta(p.into(), &cc.egui_ctx) }
        a
    }

    // ---------- abrir ----------

    fn escanear(&mut self, ctx: &Context, titulo: String, d: Option<Dispositivo>, f: impl FnOnce() -> Fallo<Vec<Foto>> + Send + 'static) {
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        self.escaneo = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send((titulo, d, f()));
            ctx.request_repaint();
        });
    }

    fn abrir_carpeta(&mut self, p: PathBuf, ctx: &Context) {
        let n = p.file_name().map_or(p.display().to_string(), |n| n.to_string_lossy().into());
        self.datos.ultima = Some(p.clone());
        self.sucio = Some(Instant::now());
        self.escanear(ctx, n, None, move || origen::carpeta(&p));
    }

    fn abrir_dispositivo(&mut self, d: Dispositivo, ctx: &Context) {
        self.escanear(ctx, d.nombre().into(), Some(d.clone()), move || d.abrir());
    }

    fn elegir_carpeta(&mut self, ctx: &Context) {
        if let Some(p) = rfd::FileDialog::new().set_title("Abrir carpeta de fotos").pick_folder() { self.abrir_carpeta(p, ctx) }
    }

    fn avisar(&mut self, t: impl Into<String>) { self.aviso = Some((t.into(), Instant::now())) }

    fn empezar(&mut self, titulo: String, origen: Option<Dispositivo>, fotos: Vec<Foto>) {
        let n = fotos.len();
        self.sesion += 1;
        self.fotos = Arc::new(fotos);
        self.cargador.abrir(self.sesion, self.fotos.clone());
        (self.titulo, self.origen) = (titulo, origen);
        self.metas = vec![None; n];
        self.claves = vec![String::new(); n];
        self.marcas = vec![Marca::default(); n];
        self.grupos = (0..n as u32).collect();
        self.nitidez = vec![None; n];
        self.minis = vec![None; n];
        self.mini_buena = vec![false; n];
        self.vistas.clear();
        self.completas.clear();
        self.fallos.clear();
        self.deshacer.clear();
        self.todas = (0..n).collect();
        self.orden = self.todas.clone();
        (self.pos, self.fija, self.listas) = (0, None, false);
        (self.filtro, self.min_estrellas, self.vista, self.zoom) = (Filtro::Todas, 0, Vista::Foto, None);
        (self.movida, self.tecla, self.desliz) = (Instant::now(), Instant::now(), 0.0);
        self.dialogo = None;
    }

    // ---------- estado ----------

    fn actual(&self) -> Option<usize> { self.orden.get(self.pos).copied() }

    fn pasa(&self, i: usize) -> bool {
        let m = self.marcas[i];
        m.estrellas >= self.min_estrellas && match self.filtro {
            Filtro::Todas => true,
            Filtro::Elegidas => m.bandera == 1,
            Filtro::Descartadas => m.bandera == -1,
            Filtro::SinMarcar => m.bandera == 0,
        }
    }

    fn filtrar(&mut self) {
        let foto = self.actual();
        self.orden = self.todas.iter().copied().filter(|i| self.pasa(*i)).collect();
        // Si la foto actual ya no está, se queda en su hueco: es la siguiente.
        if let Some(p) = foto.and_then(|f| self.orden.iter().position(|i| *i == f)) { self.pos = p }
        self.pos = self.pos.min(self.orden.len().saturating_sub(1));
        self.seguir_cuadricula = true;
    }

    fn ir(&mut self, p: usize) {
        let p = p.min(self.orden.len().saturating_sub(1));
        if p == self.pos { return }
        // La tira se desliza desde donde estaba, sin arrastrar saltos largos.
        self.desliz += ((p as f32 - self.pos as f32) * 90.0).clamp(-600.0, 600.0);
        self.pos = p;
        self.movida = Instant::now();
        self.seguir_cuadricula = true;
    }

    fn mover(&mut self, d: isize) { self.ir(self.pos.saturating_add_signed(d)) }

    fn rafaga(&self, i: usize) -> Vec<usize> {
        self.todas.iter().copied().filter(|j| self.grupos[*j] == self.grupos[i]).collect()
    }

    fn saltar_rafaga(&mut self, d: isize) {
        let Some(i) = self.actual() else { return };
        let g = |p: usize| self.grupos[self.orden[p]];
        let mut p = self.pos;
        while let Some(q) = p.checked_add_signed(d).filter(|q| *q < self.orden.len()) {
            p = q;
            if g(p) != self.grupos[i] { break }
        }
        while d < 0 && p > 0 && g(p - 1) == g(p) { p -= 1 }
        self.ir(p);
    }

    /// La más nítida de la ráfaga, si ya se han medido todas.
    fn mas_nitida(&self, r: &[usize]) -> Option<(usize, f32)> {
        if r.len() < 2 { return None }
        let mut m = (r[0], 0.0);
        for i in r {
            // Las que no se pueden leer no bloquean al resto.
            let n = match self.nitidez[*i] { Some(n) => n, None if self.fallos.contains_key(&(Que::Nitidez, *i)) => 0.0, None => return None };
            if n > m.1 { m = (*i, n) }
        }
        (m.1 > 0.0).then_some(m)
    }

    fn marcar(&mut self, v: Vec<(usize, Marca)>, avanzar: bool) {
        let antes: Vec<_> = v.iter().map(|(i, _)| (*i, self.marcas[*i])).collect();
        let foto = self.actual();
        if antes != v { self.deshacer.push((antes, foto.unwrap_or(0))) }
        for (i, m) in v {
            self.marcas[i] = m;
            // Sin metadatos aún no hay clave; se guardará al recibirlos.
            if !self.claves[i].is_empty() { self.datos.marcas.insert(self.claves[i].clone(), m); }
        }
        self.sucio = Some(Instant::now());
        self.filtrar();
        if avanzar && self.actual() == foto { self.mover(1) } else if self.actual() != foto { self.movida = Instant::now() }
    }

    fn bandera(&mut self, b: i8) {
        let Some(i) = self.actual() else { return };
        self.marcar(vec![(i, Marca { bandera: b, ..self.marcas[i] })], b != 0);
    }

    /// Elige esta foto y descarta el resto de su ráfaga.
    fn solo_esta(&mut self) {
        let Some(i) = self.actual() else { return };
        let r = self.rafaga(i);
        if r.len() < 2 { return self.bandera(1) }
        let v = r.iter().map(|j| (*j, Marca { bandera: if *j == i { 1 } else { -1 }, ..self.marcas[*j] })).collect();
        self.marcar(v, false);
        if self.actual() == Some(i) { self.saltar_rafaga(1) }
        self.avisar(format!("Elegida 1 y descartadas {}. Ctrl+Z para deshacer", r.len() - 1));
    }

    fn deshacer(&mut self) {
        let Some((v, foto)) = self.deshacer.pop() else { return self.avisar("No hay nada que deshacer") };
        for (i, m) in v {
            self.marcas[i] = m;
            if !self.claves[i].is_empty() { self.datos.marcas.insert(self.claves[i].clone(), m); }
        }
        self.sucio = Some(Instant::now());
        self.filtrar();
        if let Some(p) = self.orden.iter().position(|i| *i == foto) { self.ir(p) }
        self.avisar("Deshecho");
    }

    fn comparar(&mut self) {
        if self.vista == Vista::Comparar { self.vista = Vista::Foto; return }
        if self.orden.len() < 2 { return self.avisar("Hacen falta dos fotos para comparar") }
        if self.pos + 1 >= self.orden.len() { self.mover(-1) }
        self.fija = self.actual();
        self.vista = Vista::Comparar;
        self.mover(1);
    }

    // ---------- mensajes de los hilos ----------

    fn recibir(&mut self, ctx: &Context) {
        while let Ok(v) = self.rx_disp.try_recv() {
            let nuevo = v.iter().find(|d| !self.dispositivos.contains(d)).cloned();
            if let Some(o) = &self.origen && self.dispositivos.contains(o) && !v.contains(o) {
                self.avisar(format!("Se ha desconectado {}. Tus marcas están guardadas", o.nombre()));
            }
            self.dispositivos = v;
            // Solo se abre sola si no hay otra sesión en pantalla, o si vuelve la misma tarjeta.
            if let Some(d) = nuevo && d.se_abre_sola() && self.escaneo.is_none() && (self.fotos.is_empty() || self.origen.as_ref() == Some(&d)) {
                self.abrir_dispositivo(d, ctx);
            }
        }
        if let Some((t, d, r)) = self.escaneo.as_ref().and_then(|e| e.try_recv().ok()) {
            self.escaneo = None;
            match r {
                Ok(v) if v.is_empty() => self.avisar(format!("No hay fotos en {t}")),
                Ok(v) => self.empezar(t, d, v),
                Err(e) => self.avisar(e),
            }
        }
        let mut cabezas = false;
        while let Ok(m) = self.cargador.rx.try_recv() {
            if m.sesion != self.sesion { continue }
            let i = m.tarea.1;
            let tex = |im: ColorImage, op: TextureOptions| ctx.load_texture("f", im, op);
            let suave = TextureOptions::LINEAR;
            match m.dato {
                Ok(Dato::Cabeza(meta, mini)) => {
                    if let Some(im) = mini && self.minis[i].is_none() { self.minis[i] = Some(tex(im, suave)) }
                    self.con_meta(i, meta);
                    cabezas = true;
                }
                Ok(Dato::Mini(im)) => { self.minis[i] = Some(tex(im, suave)); self.mini_buena[i] = true }
                Ok(Dato::Vista(v, mini, h)) => {
                    self.minis[i] = Some(tex(mini, suave));
                    self.mini_buena[i] = true;
                    self.vistas.insert(i, (tex(v, suave), h));
                }
                Ok(Dato::Completa(im, media, n)) => {
                    // Al ampliar se ven los píxeles reales, sin suavizar.
                    self.completas.insert(i, (tex(im, TextureOptions { magnification: TextureFilter::Nearest, ..suave }), tex(media, suave)));
                    if !self.por_cable() { self.nitidez[i] = self.nitidez[i].or(n) }
                }
                Ok(Dato::Nitidez(n)) => self.nitidez[i] = Some(n),
                Err(e) => {
                    self.fallos.insert(m.tarea, e);
                    if m.tarea.0 == Que::Cabeza { self.con_meta(i, Meta::default()); cabezas = true }
                }
            }
        }
        if cabezas && !self.listas && self.metas.iter().all(Option::is_some) { self.ordenar() }
    }

    fn por_cable(&self) -> bool { matches!(self.origen, Some(Dispositivo::Camara { .. })) }

    fn con_meta(&mut self, i: usize, m: Meta) {
        self.claves[i] = marcas::clave(&self.fotos[i], &m);
        if self.marcas[i] != Marca::default() {
            self.datos.marcas.insert(self.claves[i].clone(), self.marcas[i]);
            self.sucio = Some(Instant::now());
        } else if let Some(g) = self.datos.marcas.get(&self.claves[i]) {
            self.marcas[i] = *g;
        }
        self.metas[i] = Some(m);
    }

    /// Con todos los metadatos leídos: orden por hora y ráfagas.
    fn ordenar(&mut self) {
        self.listas = true;
        let seg = |i: usize| self.metas[i].as_ref().map_or(0.0, |m| m.segundos);
        // Las que no tienen fecha, al final.
        let clave = |i: usize| if seg(i) > 0.0 { seg(i) } else { f64::MAX };
        let foto = self.actual();
        let mut t = std::mem::take(&mut self.todas);
        t.sort_by(|a, b| clave(*a).total_cmp(&clave(*b)).then_with(|| self.fotos[*a].nombre.cmp(&self.fotos[*b].nombre)));
        let g = rafagas(&t.iter().map(|i| seg(*i)).collect::<Vec<_>>());
        for (i, g) in t.iter().zip(g) { self.grupos[*i] = g }
        self.todas = t;
        // Si aún no se ha tocado nada, se empieza por la primera sin marcar: así se retoma una sesión.
        let empezar = self.pos == 0 && self.deshacer.is_empty();
        self.filtrar();
        if empezar {
            let hay = self.marcas.iter().any(|m| m.bandera != 0);
            self.pos = self.orden.iter().position(|i| hay && self.marcas[*i].bandera == 0).unwrap_or(0);
            self.desliz = 0.0;
        } else if let Some(p) = foto.and_then(|f| self.orden.iter().position(|i| *i == f)) { self.pos = p }
    }

    /// Lo que hace falta ahora mismo, de más a menos urgente.
    fn pedir(&mut self, ctx: &Context) {
        let Some(c) = self.actual() else { return self.cargador.pedir(vec![]) };
        let en = |d: isize| self.pos.checked_add_signed(d).and_then(|p| self.orden.get(p)).copied();
        let quieta = self.movida.elapsed() > Duration::from_millis(110);
        if !quieta { ctx.request_repaint_after(Duration::from_millis(115)) }

        let cerca: HashSet<usize> = (-6..=16).filter_map(en).chain(self.fija).collect();
        self.vistas.retain(|i, _| cerca.contains(i));
        let con_completa: Vec<usize> = [0, 1, -1, 2].into_iter().filter_map(en).chain(self.fija.filter(|_| self.vista == Vista::Comparar)).collect();
        self.completas.retain(|i, _| con_completa.contains(i));

        let mut v: Vec<Tarea> = vec![];
        let grande = self.vista != Vista::Cuadricula;
        let t = |q: Que, i: usize| (q, i);
        if grande {
            v.push(t(Que::Vista, c));
            v.extend(self.fija.map(|i| t(Que::Vista, i)));
            if quieta && (!self.por_cable() || self.zoom.is_some()) { v.push(t(Que::Completa, c)) }
            v.extend([1, 2].into_iter().filter_map(en).map(|i| t(Que::Vista, i)));
        }
        let radio = if grande { 14 } else { 60 };
        let ventana: Vec<usize> = (0..=radio).flat_map(|d| [en(d), en(-d)]).flatten().collect();
        if !self.listas {
            v.extend(ventana.iter().map(|i| t(Que::Cabeza, *i)));
            v.extend(self.todas.iter().map(|i| t(Que::Cabeza, *i)));
        }
        if quieta && grande && (!self.por_cable() || self.zoom.is_some()) { v.extend(con_completa.iter().map(|i| t(Que::Completa, *i))) }
        v.extend(ventana.iter().map(|i| t(Que::Mini, *i)));
        if grande { v.extend([-1, 3, 4, 5, 6, 7, 8, -2, 9, 10, 11, 12].into_iter().filter_map(en).map(|i| t(Que::Vista, i))) }
        if self.listas {
            // shortcut: hasta 3000 miniaturas en memoria (~500 MB de vídeo); descargar las lejanas si hay carpetas mayores.
            v.extend(self.todas.iter().take(3000).map(|i| t(Que::Mini, *i)));
            let mut n = HashMap::new();
            for i in &self.todas { *n.entry(self.grupos[*i]).or_insert(0) += 1 }
            v.extend(self.rafaga(c).into_iter().chain(self.todas.iter().copied()).filter(|i| n[&self.grupos[*i]] > 1).map(|i| t(Que::Nitidez, i)));
        }
        let mut visto = HashSet::new();
        v.retain(|x| {
            let i = x.1;
            let ya = match x.0 {
                Que::Cabeza => self.metas[i].is_some(),
                Que::Mini => self.mini_buena[i],
                Que::Vista => self.vistas.contains_key(&i),
                Que::Completa => self.completas.contains_key(&i),
                Que::Nitidez => self.nitidez[i].is_some(),
            };
            !ya && !self.fallos.contains_key(x) && visto.insert(*x)
        });
        self.cargador.pedir(v);
    }

    // ---------- teclado ----------

    fn teclas(&mut self, ctx: &Context) {
        if ctx.input(|i| i.viewport().close_requested()) { return }
        let ev: Vec<(Key, Modifiers, bool)> = ctx.input(|i| i.events.iter().filter_map(|e| match e {
            Event::Key { key, pressed: true, modifiers, repeat, .. } => Some((*key, *modifiers, *repeat)),
            _ => None,
        }).collect());
        for (k, m, rep) in ev {
            if self.dialogo.is_some() { return } // el diálogo tiene su propio teclado
            if self.ayuda { self.ayuda = false; continue }
            match (k, m.command) {
                (Key::O, true) if !rep => { self.elegir_carpeta(ctx); continue }
                (Key::F11, _) => { self.alternar_pantalla(ctx); continue }
                (Key::H | Key::Questionmark | Key::F1, false) => { self.ayuda = true; continue }
                _ => {}
            }
            if self.fotos.is_empty() { continue }
            self.tecla = Instant::now();
            match (k, m.command) {
                (Key::ArrowRight, _) if m.shift => self.saltar_rafaga(1),
                (Key::ArrowLeft, _) if m.shift => self.saltar_rafaga(-1),
                (Key::ArrowRight, _) => self.mover(1),
                (Key::ArrowLeft, _) => self.mover(-1),
                (Key::Home, _) => self.ir(0),
                (Key::End, _) => self.ir(usize::MAX),
                (Key::PageDown, _) => self.mover(10),
                (Key::PageUp, _) => self.mover(-10),
                (Key::Z, true) => self.deshacer(),
                (Key::E, true) if !rep => self.abrir_copia(),
                _ if rep || m.command => {} // mantener pulsada una tecla no marca en cadena
                (Key::ArrowUp, _) if m.shift => self.solo_esta(),
                (Key::ArrowUp | Key::P, _) => self.bandera(1),
                (Key::ArrowDown | Key::X, _) => self.bandera(-1),
                (Key::U, _) => self.bandera(0),
                (Key::Num0 | Key::Num1 | Key::Num2 | Key::Num3 | Key::Num4 | Key::Num5, _) => self.poner(|x| Marca { estrellas: k as u8 - Key::Num0 as u8, ..x }),
                (Key::Num6 | Key::Num7 | Key::Num8 | Key::Num9, _) => {
                    let c = k as u8 - Key::Num5 as u8;
                    self.poner(|x| Marca { color: if x.color == c { 0 } else { c }, ..x });
                }
                (Key::Space | Key::Z, _) => self.alternar_zoom(None),
                (Key::G, _) => { self.vista = if self.vista == Vista::Cuadricula { Vista::Foto } else { Vista::Cuadricula }; self.seguir_cuadricula = true }
                (Key::C, _) => self.comparar(),
                (Key::S, _) => {
                    let r = self.actual().map(|i| self.rafaga(i)).unwrap_or_default();
                    match self.mas_nitida(&r) {
                        Some((i, _)) => if let Some(p) = self.orden.iter().position(|j| *j == i) { self.ir(p) } else { self.avisar("La más nítida está oculta por el filtro") },
                        None if r.len() < 2 => self.avisar("Esta foto no es de una ráfaga"),
                        None => self.avisar("Todavía estoy midiendo la nitidez de esta ráfaga"),
                    }
                }
                (Key::I, _) => self.info = !self.info,
                (Key::T, _) => { self.datos.tira_fija = !self.datos.tira_fija; self.sucio = Some(Instant::now()) }
                (Key::Enter, _) => match self.vista {
                    Vista::Cuadricula => self.vista = Vista::Foto,
                    Vista::Comparar => { self.fija = self.actual(); self.mover(1) }
                    Vista::Foto => {}
                },
                (Key::Escape, _) => {
                    if self.pantalla_completa { self.alternar_pantalla(ctx) }
                    else if self.zoom.is_some() { self.zoom = None }
                    else { self.vista = Vista::Foto }
                }
                _ => {}
            }
        }
    }

    fn poner(&mut self, f: impl Fn(Marca) -> Marca) {
        if let Some(i) = self.actual() { self.marcar(vec![(i, f(self.marcas[i]))], false) }
    }

    fn alternar_pantalla(&mut self, ctx: &Context) {
        self.pantalla_completa = !self.pantalla_completa;
        ctx.send_viewport_cmd(ViewportCommand::Fullscreen(self.pantalla_completa));
    }

    fn alternar_zoom(&mut self, punto: Option<Vec2>) {
        if self.vista == Vista::Cuadricula { self.vista = Vista::Foto }
        if self.zoom.is_some() { self.zoom = None } else {
            self.zoom = Some(1.0);
            if let Some(p) = punto { self.centro = p }
        }
    }

    // ---------- foto ----------

    /// Tamaño real en píxeles, o el de lo que haya cargado si los metadatos no cuadran.
    fn medida(&self, i: usize) -> Option<Vec2> {
        let tex = self.completas.get(&i).map(|c| &c.0).or(self.vistas.get(&i).map(|v| &v.0)).or(self.minis[i].as_ref())?.resolution_vec2();
        if self.completas.contains_key(&i) { return Some(tex) }
        let m = self.metas[i].as_ref().map_or(Vec2::ZERO, |m| vec2(m.ancho as f32, m.alto as f32));
        Some(if m.min_elem() > 0.0 && (m.x / m.y / (tex.x / tex.y) - 1.0).abs() < 0.03 { m } else { tex })
    }

    fn pintar_foto(&mut self, ui: &mut Ui, r: Rect, i: usize, id: &str) {
        let resp = ui.interact(r, Id::unique(id), Sense::click_and_drag());
        let p = ui.painter().with_clip_rect(r);
        let Some(m) = self.medida(i) else {
            if let Some(e) = self.fallos.get(&(Que::Vista, i)) {
                p.text(r.center(), Align2::CENTER_CENTER, format!("No se puede mostrar {}\n{e}", self.fotos[i].nombre), letra(15.0), TENUE);
            }
            return;
        };
        let ppp = ui.ctx().pixels_per_point();
        let ajuste = (r.width() / m.x).min(r.height() / m.y);
        let (raton, rueda) = ui.input(|i| (i.pointer.hover_pos(), i.smooth_scroll_delta.y));

        // Punto de la foto (0..1) que hay bajo el ratón con la escala actual.
        let escala = |z: Option<f32>| z.map_or(ajuste, |z| z / ppp);
        let bajo = |c: Vec2, e: f32, q: Pos2| c + (q - r.center()) / (m * e);
        if resp.hovered() && rueda != 0.0 && let Some(q) = raton {
            let e0 = escala(self.zoom);
            let c0 = if self.zoom.is_some() { self.centro } else { vec2(0.5, 0.5) };
            let e1 = (e0 * (rueda * 0.005).exp()).min(16.0 / ppp);
            if e1 <= ajuste { self.zoom = None } else {
                self.zoom = Some(e1 * ppp);
                self.centro = bajo(c0, e0, q) - (q - r.center()) / (m * e1);
            }
        }
        if resp.clicked() && let Some(q) = resp.interact_pointer_pos() {
            let c = bajo(vec2(0.5, 0.5), ajuste, q);
            // El punto pulsado se queda bajo el ratón.
            self.alternar_zoom(Some(c - (q - r.center()) / (m / ppp)));
        }
        let e = escala(self.zoom);
        let t = m * e;
        if self.zoom.is_some() {
            if resp.dragged() { self.centro -= resp.drag_delta() / t }
            for k in 0..2 {
                let medio = (r.size()[k] / t[k] / 2.0).min(0.5);
                self.centro[k] = self.centro[k].clamp(medio, 1.0 - medio);
            }
            ui.ctx().set_cursor_icon(if !resp.hovered() { CursorIcon::Default } else if resp.dragged() { CursorIcon::Grabbing } else { CursorIcon::Grab });
        }
        let c = if self.zoom.is_some() { self.centro } else { vec2(0.5, 0.5) };
        let mut min = r.center() - c * t;
        // A píxel entero: al 100 % cada píxel de la foto es uno de la pantalla.
        min = pos2((min.x * ppp).round() / ppp, (min.y * ppp).round() / ppp);
        let tex = self.completas.get(&i).map(|c| if e * ppp < 0.6 { &c.1 } else { &c.0 }).or(self.vistas.get(&i).map(|v| &v.0)).or(self.minis[i].as_ref()).unwrap();
        let luz = if self.marcas[i].bandera == -1 { 0.4 } else { 1.0 };
        let luz = ui.ctx().animate_value_with_time(Id::unique((id, "luz", i)), luz, 0.12);
        p.image(tex.id(), Rect::from_min_size(min, t), Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)), gris(luz));
    }

    // ---------- tira ----------

    fn tira(&mut self, ui: &mut Ui, r: Rect, alfa: f32) {
        if alfa <= 0.01 || self.orden.is_empty() { return }
        let resp = ui.interact(r, Id::unique("tira"), Sense::click());
        let mut p = ui.painter().with_clip_rect(r);
        p.set_opacity(alfa);
        let rueda = ui.input(|i| i.smooth_scroll_delta.y);
        if resp.hovered() && rueda.abs() > 6.0 { self.mover(-rueda.signum() as isize) }

        self.desliz *= (-14.0 * ui.input(|i| i.stable_dt).min(0.05)).exp();
        if self.desliz.abs() < 0.5 { self.desliz = 0.0 } else { ui.ctx().request_repaint() }

        let base = r.bottom() - 30.0;
        let clic = resp.clicked().then(|| resp.interact_pointer_pos()).flatten();
        let mut ir = None;
        let mut nitidas: HashMap<u32, Option<(usize, f32)>> = HashMap::new();
        for dir in [1isize, -1] {
            let mut x = r.center().x + self.desliz;
            let mut q = self.pos as isize;
            while let Some(&i) = usize::try_from(q).ok().and_then(|q| self.orden.get(q)) {
                let sel = q as usize == self.pos;
                let prop = self.minis[i].as_ref().map_or(1.5, |t| t.resolution_vec2().x / t.resolution_vec2().y);
                let alto = ui.ctx().animate_value_with_time(Id::unique(("alto", i)), if sel { 82.0 } else { 58.0 }, 0.1);
                let ancho = (alto * prop).min(alto * 1.6);
                if sel && dir == 1 { x -= ancho / 2.0 }
                if sel && dir == -1 { x += ancho / 2.0 }
                if dir == -1 { x -= ancho }
                if x > r.right() || x + ancho < r.left() { break }

                if !(sel && dir == -1) {
                    let m = self.marcas[i];
                    let dy = ui.ctx().animate_value_with_time(Id::unique(("dy", i)), -SALTO * m.bandera as f32, 0.12);
                    let f = mas_px(Rect::from_min_size(pos2(x, base - alto), vec2(ancho, alto)), dy);
                    let luz = match m.bandera { -1 => 0.28, 1 => 1.0, _ if sel => 1.0, _ => 0.66 };
                    self.miniatura(&p, f, i, luz, 3.0);
                    if m.color > 0 { p.rect_filled(Rect::from_min_size(f.left_top() - vec2(0.0, 5.0), vec2(ancho, 3.0)), 1.5, COLORES[m.color as usize]); }
                    // Nitidez relativa dentro de la ráfaga: la más nítida, línea completa y blanca.
                    let mejor = *nitidas.entry(self.grupos[i]).or_insert_with(|| self.mas_nitida(&self.rafaga(i)));
                    if let (Some((j, max)), Some(n)) = (mejor, self.nitidez[i]) {
                        let l = Rect::from_min_size(pos2(x, r.bottom() - 10.0), vec2(ancho * (n / max), 2.0));
                        p.rect_filled(l, 1.0, if j == i { CLARO } else { Color32::from_gray(120) });
                    }
                    if clic.is_some_and(|c| c.x >= x && c.x < x + ancho) { ir = Some(q as usize) }
                }
                // Las de una misma ráfaga van pegadas; entre grupos hay aire.
                let vecina = usize::try_from(q + dir).ok().and_then(|q| self.orden.get(q));
                let hueco = if vecina.is_some_and(|j| self.grupos[*j] == self.grupos[i]) { 2.0 } else { 14.0 };
                if dir == 1 { x += ancho + hueco } else { x -= hueco }
                q += dir;
            }
        }
        if let Some(q) = ir { self.ir(q) }
    }

    fn miniatura(&self, p: &Painter, r: Rect, i: usize, luz: f32, radio: f32) {
        match &self.minis[i] {
            Some(t) => {
                // Recorte centrado si la foto es más ancha que su hueco.
                let (a, b) = (t.resolution_vec2(), r.size());
                let k = (b / a).max_elem();
                let uv = Rect::from_center_size(pos2(0.5, 0.5), b / (a * k));
                p.add(epaint::RectShape::filled(r, radio, gris(luz)).with_texture(t.id(), uv));
            }
            None => { p.rect_filled(r, radio, Color32::from_gray(50)); }
        }
    }

    // ---------- cuadrícula ----------

    fn cuadricula(&mut self, ui: &mut Ui, r: Rect) {
        if self.orden.is_empty() { return }
        let mut ui = ui.new_child(UiBuilder::new().max_rect(r.shrink2(vec2(20.0, 0.0))));
        let hueco = 10.0;
        let cols = ((ui.available_width() + hueco) / (220.0 + hueco)).floor().max(2.0) as usize;
        let w = (ui.available_width() - 14.0 - hueco * (cols - 1) as f32) / cols as f32;
        let h = w / 1.5 + 26.0;
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        let paso = h + hueco;
        let mut s = ScrollArea::vertical().auto_shrink(false);
        if std::mem::take(&mut self.seguir_cuadricula) {
            let y = (self.pos / cols) as f32 * paso;
            let id = Id::unique("desplaza");
            let antes: f32 = ui.ctx().data(|d| d.get_temp(id)).unwrap_or(0.0);
            // Solo se mueve si la foto actual queda fuera.
            if y < antes || y + paso > antes + r.height() { s = s.vertical_scroll_offset((y - (r.height() - paso) / 2.0).max(0.0)) }
        }
        let (mut ir, mut abrir) = (None, false);
        let o = s.show_rows(&mut ui, paso, self.orden.len().div_ceil(cols), |ui, filas| {
            let izq = ui.max_rect().left();
            for f in filas {
                let (fila, _) = ui.allocate_exact_size(vec2(ui.available_width(), paso), Sense::hover());
                for c in 0..cols {
                    let q = f * cols + c;
                    let Some(&i) = self.orden.get(q) else { break };
                    let celda = Rect::from_min_size(pos2(izq + c as f32 * (w + hueco), fila.top()), vec2(w, w / 1.5));
                    let resp = ui.interact(celda, Id::unique(("celda", i)), Sense::click());
                    if resp.clicked() { ir = Some(q) }
                    if resp.double_clicked() { abrir = true }
                    let (m, sel) = (self.marcas[i], q == self.pos);
                    let (k, luz): (f32, f32) = match m.bandera { 1 => (1.0, 1.0), -1 => (0.8, 0.25), _ => (0.9, 0.7) };
                    let k = ui.ctx().animate_value_with_time(Id::unique(("k", i)), k, 0.12);
                    let prop = self.minis[i].as_ref().map_or(1.5, |t| t.resolution_vec2().x / t.resolution_vec2().y);
                    let t = if prop > 1.5 { vec2(w, w / prop) } else { vec2(w / 1.5 * prop, w / 1.5) } * k;
                    let foto = Rect::from_center_size(celda.center(), t);
                    let p = ui.painter();
                    self.miniatura(p, foto, i, if sel || resp.hovered() { luz.max(0.85) } else { luz }, 4.0);
                    if sel { p.rect_stroke(foto.expand(3.0), 6.0, Stroke::new(2.0, CLARO), StrokeKind::Outside); }
                    let y = celda.bottom() + 13.0;
                    let n = p.text(pos2(celda.left() + 2.0, y), Align2::LEFT_CENTER, &self.fotos[i].nombre, letra(12.5), if sel { CLARO } else { TENUE });
                    if m.color > 0 { p.circle_filled(pos2(n.right() + 11.0, y), 4.0, COLORES[m.color as usize]); }
                    if m.estrellas > 0 { p.text(pos2(celda.right() - 2.0, y), Align2::RIGHT_CENTER, "★".repeat(m.estrellas as usize), letra(12.0), CLARO); }
                    // Une con una línea las fotos seguidas de una ráfaga.
                    if c + 1 < cols && self.orden.get(q + 1).is_some_and(|j| self.grupos[*j] == self.grupos[i]) {
                        p.hline(celda.center().x..=celda.center().x + w + hueco, celda.bottom() + 25.0, Stroke::new(2.0, Color32::from_gray(80)));
                    }
                }
            }
        });
        ui.ctx().data_mut(|d| d.insert_temp(Id::unique("desplaza"), o.state.clamped_offset().y));
        if let Some(q) = ir { let s = self.seguir_cuadricula; self.ir(q); self.seguir_cuadricula = s }
        if abrir { self.vista = Vista::Foto }
    }

    // ---------- barras ----------

    fn enlace(&self, ui: &Ui, p: &Painter, pos: Pos2, al: Align2, t: &str, activo: bool) -> Response {
        let g = p.layout_no_wrap(t.into(), letra(14.0), CLARO);
        let r = al.anchor_size(pos, g.size());
        let resp = ui.interact(r.expand2(vec2(8.0, 10.0)), Id::unique(("enlace", t.trim_start_matches(|c: char| c.is_ascii_digit() || c == ' '), al.x() == Align::Min)), Sense::click());
        let c = if activo || resp.hovered() { CLARO } else { Color32::from_gray(172) };
        p.galley_with_override_text_color(r.min, g, c);
        if activo { p.hline(r.x_range(), r.bottom() + 4.0, Stroke::new(1.5, CLARO)); }
        resp.on_hover_cursor(CursorIcon::PointingHand)
    }

    fn barra(&mut self, ui: &mut Ui, r: Rect, alfa: f32) {
        // Mover la ventana desde cualquier hueco de la barra.
        let fondo = ui.interact(r, Id::unique("barra"), Sense::click_and_drag());
        if fondo.drag_started() { ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag) }
        let max = ui.input(|i| i.viewport().maximized.unwrap_or(false));
        if fondo.double_clicked() { ui.ctx().send_viewport_cmd(ViewportCommand::Maximized(!max)) }

        let mut p = ui.painter().with_clip_rect(r.expand2(vec2(0.0, 20.0)));
        p.set_opacity(alfa);
        let y = r.center().y;
        let mut x = r.right();
        for k in 0..3 {
            let b = Rect::from_min_size(pos2(x - 46.0, r.top()), vec2(46.0, 36.0));
            x -= 46.0;
            let resp = ui.interact(b, Id::unique(("ventana", k)), Sense::click());
            if resp.hovered() { p.rect_filled(b, 0.0, if k == 0 { Color32::from_rgb(196, 43, 28) } else { Color32::from_white_alpha(28) }); }
            let (c, s) = (b.center(), Stroke::new(1.0, CLARO));
            match k {
                0 => { p.line_segment([c - vec2(5.0, 5.0), c + vec2(5.0, 5.0)], s); p.line_segment([c + vec2(-5.0, 5.0), c + vec2(5.0, -5.0)], s); }
                1 => { p.rect_stroke(Rect::from_center_size(c, vec2(10.0, 10.0)), 1.5, s, StrokeKind::Middle); }
                _ => { p.hline(c.x - 5.0..=c.x + 5.0, c.y, s); }
            }
            if resp.clicked() {
                ui.ctx().send_viewport_cmd(match k { 0 => ViewportCommand::Close, 1 => ViewportCommand::Maximized(!max), _ => ViewportCommand::Minimized(true) });
            }
        }
        if self.fotos.is_empty() { return }

        let n = |b: i8| self.marcas.iter().filter(|m| m.bandera == b).count();
        let mut cambiar = None;
        let mut xi = r.left() + 20.0;
        for (f, k, uno, varias) in [(Filtro::Todas, self.fotos.len(), "foto", "fotos"), (Filtro::Elegidas, n(1), "elegida", "elegidas"), (Filtro::Descartadas, n(-1), "descartada", "descartadas"), (Filtro::SinMarcar, n(0), "sin marcar", "sin marcar")] {
            let e = self.enlace(ui, &p, pos2(xi, y), Align2::LEFT_CENTER, &format!("{k} {}", if k == 1 { uno } else { varias }), self.filtro == f);
            if e.clicked() { cambiar = Some((if self.filtro == f { Filtro::Todas } else { f }, self.min_estrellas)) }
            xi = e.rect.right() + 14.0;
        }
        for k in 1..=5u8 {
            let b = Rect::from_center_size(pos2(xi + 8.0, y), vec2(17.0, 30.0));
            let resp = ui.interact(b, Id::unique(("min", k)), Sense::click()).on_hover_text(format!("Ver solo {k} o más estrellas"));
            p.text(b.center(), Align2::CENTER_CENTER, "★", letra(14.0), if k <= self.min_estrellas { CLARO } else if resp.hovered() { TENUE } else { Color32::from_gray(125) });
            if resp.clicked() { cambiar = Some((self.filtro, if self.min_estrellas == k { 0 } else { k })) }
            xi += 17.0;
        }
        if let Some((f, e)) = cambiar { (self.filtro, self.min_estrellas) = (f, e); self.filtrar() }

        x -= 20.0;
        let e = self.enlace(ui, &p, pos2(x, y), Align2::RIGHT_CENTER, "Copiar", false).on_hover_text("Ctrl+E");
        if e.clicked() { self.abrir_copia() }
        x = e.rect.left() - 14.0;
        for (t, tecla, v) in [("Comparar", "C", Vista::Comparar), ("Cuadrícula", "G", Vista::Cuadricula)] {
            let e = self.enlace(ui, &p, pos2(x, y), Align2::RIGHT_CENTER, t, self.vista == v).on_hover_text(tecla);
            if e.clicked() {
                if v == Vista::Comparar { self.comparar() } else { self.vista = if self.vista == v { Vista::Foto } else { v }; self.seguir_cuadricula = true }
            }
            x = e.rect.left() - 14.0;
        }
        let e = self.enlace(ui, &p, pos2(x, y), Align2::RIGHT_CENTER, "Abrir", false).on_hover_text("Ctrl+O");
        if e.clicked() { self.elegir_carpeta(ui.ctx()) }
        x = e.rect.left() - 14.0;
        let e = self.enlace(ui, &p, pos2(x, y), Align2::RIGHT_CENTER, "Teclas", self.ayuda).on_hover_text("H");
        if e.clicked() { self.ayuda = true }
        x = e.rect.left() - 14.0;
        // Tarjeta o cámara conectada que no es la que se está viendo.
        if let Some(d) = self.dispositivos.iter().find(|d| self.origen.as_ref() != Some(d)).cloned() && x - xi > 220.0 {
            let e = self.enlace(ui, &p, pos2(x, y), Align2::RIGHT_CENTER, &format!("Abrir {}", d.nombre()), true);
            if e.clicked() { self.abrir_dispositivo(d, ui.ctx()) }
        }
    }

    /// Datos de la foto actual, en una línea sobre la tira.
    fn pie(&self, ui: &Ui, r: Rect, alfa: f32) {
        let Some(i) = self.actual() else { return };
        if alfa <= 0.01 { return }
        let mut p = ui.painter().clone();
        p.set_opacity(alfa);
        let y = r.top();
        let m = self.marcas[i];
        let mut x = r.left() + 20.0;
        let mut pon = |t: &str, c: Color32| { x = p.text(pos2(x, y), Align2::LEFT_CENTER, t, letra(14.0), c).right() + 16.0 };
        pon(&self.fotos[i].nombre, CLARO);
        if let Some(d) = &self.metas[i] { for t in tecnicos(d) { pon(&t, TENUE) } }
        let mut x = r.right() - 20.0;
        let mut pon = |t: &str, c: Color32| if !t.is_empty() { x = p.text(pos2(x, y), Align2::RIGHT_CENTER, t, letra(14.0), c).left() - 16.0 };
        pon(&format!("{} de {}", self.pos + 1, self.orden.len()), TENUE);
        if let Some(z) = self.zoom { pon(&format!("{:.0} %", z * 100.0), TENUE) }
        pon(match m.bandera { 1 => "Elegida", -1 => "Descartada", _ => "" }, CLARO);
        if m.color > 0 { pon("●", COLORES[m.color as usize]) }
        pon(&"★".repeat(m.estrellas as usize), CLARO);
        let r = self.rafaga(i);
        if let (Some((j, max)), Some(n)) = (self.mas_nitida(&r), self.nitidez[i]) {
            pon(&if j == i { format!("La más nítida de {}", r.len()) } else { format!("Nitidez {:.0} %", n / max * 100.0) }, if j == i { CLARO } else { TENUE });
        }
    }

    fn panel_info(&self, ui: &Ui, r: Rect) {
        let Some(i) = self.actual() else { return };
        let caja = Rect::from_min_size(pos2(r.right() - 284.0, r.top() + BARRA + 10.0), vec2(264.0, 274.0));
        let p = ui.painter();
        p.rect_filled(caja, 10.0, Color32::from_black_alpha(205));
        let g = Rect::from_min_size(caja.min + vec2(16.0, 16.0), vec2(232.0, 84.0));
        if let Some((_, h)) = self.vistas.get(&i) {
            // Escala por el segundo tramo más alto, para que un pico no aplaste el resto.
            let mut picos: Vec<f32> = h.rgb.iter().flat_map(|c| c[1..63].iter().copied()).collect();
            picos.sort_by(|a, b| b.total_cmp(a));
            let max = picos[6].max(0.1);
            for (k, c) in [Color32::from_rgb(130, 38, 38), Color32::from_rgb(34, 112, 48), Color32::from_rgb(40, 60, 140)].into_iter().enumerate() {
                for (b, v) in h.rgb[k].iter().enumerate() {
                    let x = g.left() + b as f32 * g.width() / 64.0;
                    let r = Rect::from_min_max(pos2(x, g.bottom() - g.height() * (v / max).min(1.0)), pos2(x + g.width() / 64.0, g.bottom()));
                    p.rect_filled(r, 0.0, Color32::from_rgba_premultiplied(c.r(), c.g(), c.b(), 0));
                }
            }
            p.text(g.left_bottom() + vec2(0.0, 14.0), Align2::LEFT_CENTER, format!("Negro {:.1} %", h.negro), letra(12.5), TENUE);
            p.text(g.right_bottom() + vec2(0.0, 14.0), Align2::RIGHT_CENTER, format!("Quemado {:.1} %", h.quemado), letra(12.5), if h.quemado > 2.0 { CLARO } else { TENUE });
        }
        let Some(m) = &self.metas[i] else { return };
        let f = &self.fotos[i];
        let mb = f.archivos().map(|a| a.bytes).sum::<u64>() as f64 / 1e6;
        let tipo = match (&f.raw, &f.jpg) { (Some(_), Some(_)) => "RAW y JPEG", (Some(_), _) => "RAW", _ => "JPEG" };
        let filas = [("Fecha", m.fecha.replacen(':', "-", 2)), ("Cámara", m.camara.clone()), ("Objetivo", m.objetivo.clone()), ("Tamaño", self.medida(i).map_or(String::new(), |t| format!("{} × {}", t.x, t.y))), ("Archivo", format!("{tipo}, {mb:.1} MB"))];
        let mut y = g.bottom() + 44.0;
        for (a, b) in filas.iter().filter(|f| !f.1.is_empty()) {
            p.text(pos2(g.left(), y), Align2::LEFT_CENTER, a, letra(13.0), TENUE);
            let job = text::LayoutJob { wrap: text::TextWrapping::truncate_at_width(166.0), ..text::LayoutJob::simple_singleline(b.clone(), letra(13.0), CLARO) };
            let t = p.layout_job(job);
            p.galley(pos2(g.left() + 66.0, y - t.size().y / 2.0), t, CLARO);
            y += 25.0;
        }
    }

    fn panel_ayuda(&mut self, ctx: &Context) {
        let m = Modal::new(Id::unique("ayuda")).frame(marco()).show(ctx, |ui| {
            ui.label(RichText::new("Teclas").size(20.0).color(CLARO));
            ui.add_space(10.0);
            Grid::new("teclas").num_columns(4).spacing([22.0, 9.0]).show(ui, |ui| {
                for f in [
                    ("← →", "Pasar de foto", "Espacio", "Ver al 100 %"),
                    ("↑", "Elegir", "Rueda", "Acercar o alejar"),
                    ("↓", "Descartar", "C", "Comparar con la siguiente"),
                    ("U", "Quitar la marca", "Intro", "Al comparar: esta gana y se fija"),
                    ("Mayús ↑", "Elegir esta y descartar su ráfaga", "G", "Cuadrícula"),
                    ("Mayús ← →", "Saltar de ráfaga", "I", "Histograma y datos"),
                    ("S", "Ir a la más nítida de la ráfaga", "T", "Dejar fija la tira"),
                    ("1 a 5, 0", "Estrellas", "F11", "Pantalla completa"),
                    ("6 a 9", "Rojo, amarillo, verde, azul", "Ctrl O", "Abrir carpeta"),
                    ("Ctrl Z", "Deshacer", "Ctrl E", "Copiar las elegidas"),
                ] {
                    for (k, t) in [(f.0, f.1), (f.2, f.3)] {
                        ui.label(RichText::new(k).color(CLARO));
                        ui.label(RichText::new(t).color(TENUE));
                    }
                    ui.end_row();
                }
            });
        });
        if m.should_close() || m.response.clicked() { self.ayuda = false }
    }

    // ---------- copiar ----------

    fn abrir_copia(&mut self) {
        if !self.listas { return self.avisar("Espera a que termine de leer las fotos") }
        let solo_filtro = !self.marcas.iter().any(|m| m.bandera == 1);
        self.dialogo = Some(Dialogo { solo_filtro, ..Default::default() });
    }

    fn panel_copia(&mut self, ctx: &Context) {
        let Some(mut d) = self.dialogo.take() else { return };
        if let Some(c) = &d.copia && let Ok(i) = c.rx.try_recv() { d.informe = Some(i); d.copia = None }
        let elegidas: Vec<usize> = self.todas.iter().copied().filter(|i| self.marcas[*i].bandera == 1).collect();
        let mut cerrar = false;
        let m = Modal::new(Id::unique("copia")).frame(marco()).show(ctx, |ui| {
            ui.set_width(440.0);
            if let Some(c) = &d.copia {
                let h = c.progreso.hechas.load(Relaxed);
                ui.label(RichText::new(format!("Copiando {h} de {}", c.total)).size(20.0).color(CLARO));
                ui.add_space(12.0);
                ui.add(ProgressBar::new(h as f32 / c.total.max(1) as f32).desired_height(6.0).fill(CLARO));
                ui.add_space(14.0);
                if ui.button("Parar").clicked() { c.progreso.parar.store(true, Relaxed) }
                ctx.request_repaint_after(Duration::from_millis(100));
                return;
            }
            if let Some(i) = &d.informe {
                ui.label(RichText::new(match i.copiadas { 1 => "1 foto copiada".into(), n => format!("{n} fotos copiadas") }).size(20.0).color(CLARO));
                ui.add_space(6.0);
                if i.ya_estaban > 0 { ui.label(format!("{} ya estaban en la carpeta y no se han tocado, tampoco sus marcas.", i.ya_estaban)); }
                if i.sin_conexion > 0 {
                    let d = self.datos.destino.as_ref().map_or(String::new(), |d| d.display().to_string());
                    ui.label(RichText::new(format!("{d} ha dejado de responder. Faltan {}. Cuando vuelva, copia otra vez y seguirá donde se quedó.", i.sin_conexion)).color(COLORES[2]));
                }
                if !i.errores.is_empty() {
                    ui.label(RichText::new(format!("{} no se han podido copiar. Siguen intactas en el origen:", i.errores.len())).color(COLORES[2]));
                    ScrollArea::vertical().max_height(140.0).show(ui, |ui| for e in &i.errores { ui.label(e); });
                }
                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    if i.copiadas + i.ya_estaban > 0 && principal(ui, "Abrir la carpeta", true) { let _ = std::process::Command::new("explorer").arg(&i.carpeta).spawn(); cerrar = true }
                    if ui.button("Cerrar").clicked() { cerrar = true }
                });
                return;
            }
            ui.label(RichText::new("Copiar fotos").size(20.0).color(CLARO));
            ui.add_space(10.0);
            ui.radio_value(&mut d.solo_filtro, false, format!("Las elegidas ({})", elegidas.len()));
            ui.radio_value(&mut d.solo_filtro, true, format!("Las que se ven con el filtro actual ({})", self.orden.len()));
            ui.add_space(12.0);
            ui.label("Carpeta del PC o del NAS");
            for p in self.datos.destinos.clone() {
                let sel = self.datos.destino.as_ref() == Some(&p);
                if ui.add(RadioButton::new(sel, p.display().to_string())).clicked() && !sel {
                    self.datos.destino = Some(p);
                    self.sucio = Some(Instant::now());
                }
            }
            if ui.button(if self.datos.destinos.is_empty() { "Elegir carpeta" } else { "Otra carpeta" }).clicked() && let Some(p) = rfd::FileDialog::new().set_title("Copiar las fotos en").pick_folder() {
                if !self.datos.destinos.contains(&p) { self.datos.destinos.push(p.clone()) }
                if self.datos.destinos.len() > 4 { self.datos.destinos.remove(0); }
                self.datos.destino = Some(p);
                self.sucio = Some(Instant::now());
            }
            ui.add_space(12.0);
            ui.label("Nombre de la sesión (opcional)");
            ui.add(TextEdit::singleline(&mut d.titulo).desired_width(f32::INFINITY).margin(vec2(10.0, 8.0)));
            let v = if d.solo_filtro { &self.orden } else { &elegidas };
            let dia = v.first().and_then(|i| self.metas[*i].as_ref()).and_then(|m| m.fecha.get(..10)).unwrap_or("Sin fecha").replace(':', "-");
            ui.label(RichText::new(format!("Se crea una carpeta por día: {}", marcas::nombre_valido(&format!("{dia} {}", d.titulo)))).size(12.5));
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                ui.label("Lightroom está en");
                let a = self.datos.etiquetas_en;
                ui.radio_value(&mut self.datos.etiquetas_en, false, "español");
                ui.radio_value(&mut self.datos.etiquetas_en, true, "inglés");
                if a != self.datos.etiquetas_en { self.sucio = Some(Instant::now()) }
            }).response.on_hover_text("Lightroom solo reconoce el color si su nombre está en su idioma");
            ui.add_space(18.0);
            let gb = v.iter().flat_map(|i| self.fotos[*i].archivos()).map(|a| a.bytes).sum::<u64>() as f64 / 1e9;
            ui.horizontal(|ui| {
                let listo = !v.is_empty() && self.datos.destino.is_some();
                let t = if v.len() == 1 { "Copiar 1 foto".into() } else { format!("Copiar {} fotos", v.len()) };
                if principal(ui, &t, listo) || listo && ui.input(|i| i.key_pressed(Key::Enter)) {
                    let enc: Vec<Encargo> = v.iter().map(|i| Encargo { foto: self.fotos[*i].clone(), meta: self.metas[*i].clone().unwrap_or_default(), marca: self.marcas[*i] }).collect();
                    let (tx, rx) = channel();
                    let progreso = Arc::new(Progreso::default());
                    d.copia = Some(Copia { progreso: progreso.clone(), total: enc.len(), rx });
                    let (dest, tit, en, ctx) = (self.datos.destino.clone().unwrap(), d.titulo.clone(), self.datos.etiquetas_en, ctx.clone());
                    std::thread::spawn(move || { let _ = tx.send(marcas::copiar(&enc, &dest, &tit, en, &progreso)); ctx.request_repaint() });
                }
                if ui.button("Cancelar").clicked() { cerrar = true }
                ui.label(format!("{gb:.2} GB"));
            });
        });
        if !(cerrar || m.should_close() && d.copia.is_none()) { self.dialogo = Some(d) }
    }

    // ---------- inicio ----------

    fn inicio(&mut self, ui: &mut Ui, r: Rect) {
        let p = ui.painter().clone();
        // La propia tira, vacía: una arriba, otra hundida.
        let n = (r.width() / 104.0) as i32 + 2;
        for k in -n / 2..=n / 2 {
            let (dy, c) = match k.rem_euclid(7) { 0 => (-SALTO, 78), 3 => (SALTO, 34), _ => (0.0, 46) };
            p.rect_filled(Rect::from_center_size(pos2(r.center().x + k as f32 * 104.0, r.bottom() - 84.0 + dy), vec2(94.0, 63.0)), 4.0, Color32::from_gray(c));
        }
        let c = r.center() - vec2(0.0, 90.0);
        let t = if self.escaneo.is_some() { "Leyendo las fotos" } else { "Mete la tarjeta o conecta la cámara" };
        p.text(c, Align2::CENTER_CENTER, t, letra(30.0), CLARO);
        if self.escaneo.is_some() { return }
        p.text(c + vec2(0.0, 36.0), Align2::CENTER_CENTER, "Las fotos se abren solas. También puedes soltar aquí una carpeta.", letra(15.0), TENUE);
        let mut hacer: Option<Box<dyn FnOnce(&mut Self, &Context)>> = None;
        ui.scope_builder(UiBuilder::new().max_rect(Rect::from_center_size(c + vec2(0.0, 130.0), vec2(420.0, 110.0))).layout(Layout::top_down(Align::Center)), |ui| {
            for d in &self.dispositivos {
                if principal(ui, &format!("Abrir {}", d.nombre()), true) { let d = d.clone(); hacer = Some(Box::new(move |s, c| s.abrir_dispositivo(d, c))) }
            }
            if ui.button("Abrir una carpeta").clicked() { hacer = Some(Box::new(|s, c| s.elegir_carpeta(c))) }
            // Sin comprobar si existe: con un NAS apagado congelaría la ventana. Ya avisará al abrirla.
            if let Some(u) = self.datos.ultima.clone() {
                let n = u.file_name().map_or(u.display().to_string(), |n| n.to_string_lossy().into());
                if ui.add(Button::new(format!("Seguir con {n}")).frame(false)).clicked() { hacer = Some(Box::new(move |s, c| s.abrir_carpeta(u, c))) }
            }
        });
        if let Some(f) = hacer { f(self, ui.ctx()) }
    }
}

impl eframe::App for App {
    fn clear_color(&self, _: &Visuals) -> [f32; 4] { FONDO.to_normalized_gamma_f32() }

    fn on_exit(&mut self) { let _ = self.datos.guardar(); }

    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.recibir(&ctx);
        if let Some(p) = ctx.input(|i| i.raw.dropped_files.first().and_then(|f| Some(f.path().to_path_buf()))) { self.abrir_carpeta(p, &ctx) }
        self.teclas(&ctx);
        self.pedir(&ctx);
        if self.sucio.is_some_and(|t| t.elapsed() > Duration::from_millis(600)) {
            self.sucio = None;
            if let Err(e) = self.datos.guardar() { self.avisar(e) }
        } else if self.sucio.is_some() { ctx.request_repaint_after(Duration::from_millis(620)) }

        let r = ctx.content_rect();
        ui.painter().rect_filled(r, 0.0, FONDO);
        let barra = Rect::from_min_size(r.min, vec2(r.width(), BARRA));
        if self.fotos.is_empty() {
            self.inicio(ui, r);
            self.barra(ui, barra, 1.0);
        } else {
            // Los controles se van a los 2 s sin ratón; la tira también vuelve al usar el teclado.
            if ctx.input(|i| i.pointer.delta() != Vec2::ZERO || i.pointer.any_down()) { self.raton = Instant::now() }
            let encima = ctx.input(|i| i.pointer.hover_pos()).is_some_and(|q| q.y < BARRA || q.y > r.bottom() - TIRA);
            let hace = |t: Instant| t.elapsed() < Duration::from_millis(2000);
            let fija = self.datos.tira_fija || self.vista == Vista::Comparar;
            let ver_barra = hace(self.raton) || encima || self.vista != Vista::Foto || self.orden.is_empty();
            let ver_tira = self.vista != Vista::Cuadricula && (ver_barra || fija || hace(self.tecla));
            if hace(self.raton) || hace(self.tecla) { ctx.request_repaint_after(Duration::from_millis(300)) }
            let ab = ctx.animate_bool_with_time(Id::unique("ab"), ver_barra, 0.18);
            let at = ctx.animate_bool_with_time(Id::unique("at"), ver_tira, 0.18);

            let mut hueco = r;
            if fija { hueco.max.y -= TIRA + 24.0 }
            match (self.vista, self.actual()) {
                (_, None) => { ui.painter().text(r.center(), Align2::CENTER_CENTER, "Ninguna foto cumple este filtro", letra(18.0), TENUE); }
                (Vista::Cuadricula, _) => { hueco.min.y += BARRA + 8.0; self.cuadricula(ui, hueco) }
                (Vista::Comparar, Some(i)) => {
                    hueco.min.y += BARRA;
                    let (a, b) = hueco.split_left_right_at_fraction(0.5);
                    if let Some(f) = self.fija { self.pintar_foto(ui, a.with_max_x(a.right() - 2.0), f, "fija") }
                    self.pintar_foto(ui, b.with_min_x(b.left() + 2.0), i, "foto");
                    if let Some(f) = self.fija {
                        for (r, t) in [(a, format!("Fija: {}", self.fotos[f].nombre)), (b, self.fotos[i].nombre.clone())] {
                            etiqueta(ui.painter(), r.left_top() + vec2(20.0, 22.0), Align2::LEFT_CENTER, &t);
                        }
                    }
                }
                (Vista::Foto, Some(i)) => self.pintar_foto(ui, hueco, i, "foto"),
            }
            if self.vista == Vista::Foto { 
                velo(ui.painter(), barra, 0.8 * ab, 0.62 * ab);
                velo(ui.painter(), Rect::from_min_size(barra.left_bottom(), vec2(r.width(), 50.0)), 0.62 * ab, 0.0);
            }
            if self.vista != Vista::Cuadricula {
                let tira = Rect::from_min_max(pos2(r.left(), r.bottom() - TIRA), r.max);
                if !fija {
                    let corte = tira.top() - 26.0;
                    velo(ui.painter(), Rect::from_min_max(pos2(r.left(), corte - 70.0), pos2(r.right(), corte)), 0.0, 0.66 * at);
                    velo(ui.painter(), tira.with_min_y(corte), 0.66 * at, 0.88 * at);
                }
                self.tira(ui, tira, at);
                self.pie(ui, tira.with_min_y(tira.top() - 4.0), at);
            }
            if self.info && self.vista != Vista::Cuadricula { self.panel_info(ui, r) }
            if ab > 0.01 { self.barra(ui, barra, ab) }
            if !self.listas {
                let k = self.metas.iter().flatten().count() as f32 / self.metas.len() as f32;
                ui.painter().rect_filled(Rect::from_min_size(r.min, vec2(r.width() * k, 2.0)), 0.0, CLARO);
            }
        }
        if let Some((t, c)) = &self.aviso {
            if c.elapsed() > Duration::from_secs(4) { self.aviso = None } else {
                etiqueta(ui.painter(), pos2(r.center().x, r.top() + 74.0), Align2::CENTER_CENTER, t);
                ctx.request_repaint_after(Duration::from_millis(500));
            }
        }
        if self.ayuda { self.panel_ayuda(&ctx) }
        self.panel_copia(&ctx);
        bordes(&ctx, r);
    }
}

fn tecnicos(m: &Meta) -> Vec<String> {
    let mut v = vec![];
    if m.exposicion > 0.0 { v.push(if m.exposicion < 0.4 { format!("1/{:.0} s", 1.0 / m.exposicion) } else { format!("{} s", (m.exposicion * 10.0).round() / 10.0) }) }
    if m.diafragma > 0.0 { v.push(format!("f/{}", (m.diafragma * 10.0).round() / 10.0)) }
    if m.iso > 0 { v.push(format!("ISO {}", m.iso)) }
    if m.focal > 0.0 { v.push(format!("{:.0} mm", m.focal)) }
    v
}

fn etiqueta(p: &Painter, pos: Pos2, al: Align2, t: &str) {
    let g = p.layout_no_wrap(t.into(), letra(14.0), CLARO);
    let r = al.anchor_size(pos, g.size());
    p.rect_filled(r.expand2(vec2(14.0, 9.0)), 8.0, Color32::from_black_alpha(200));
    p.galley(r.min, g, CLARO);
}

/// Sombra degradada para que el texto se lea sobre cualquier foto.
fn velo(p: &Painter, r: Rect, arriba: f32, abajo: f32) {
    if arriba + abajo < 0.01 { return }
    let mut m = Mesh::default();
    for (q, a) in [(r.left_top(), arriba), (r.right_top(), arriba), (r.right_bottom(), abajo), (r.left_bottom(), abajo)] {
        m.colored_vertex(q, Color32::from_black_alpha((a * 255.0) as u8));
    }
    m.add_triangle(0, 1, 2);
    m.add_triangle(0, 2, 3);
    p.add(m);
}

fn marco() -> Frame { Frame::new().fill(PANEL).corner_radius(14.0).inner_margin(24.0) }

fn principal(ui: &mut Ui, t: &str, activo: bool) -> bool {
    ui.add_enabled(activo, Button::new(RichText::new(t).color(Color32::from_gray(20))).fill(CLARO)).clicked()
}

/// Sin marco de Windows, los bordes para cambiar el tamaño son cosa nuestra.
fn bordes(ctx: &Context, r: Rect) {
    let (q, pulsa, v) = ctx.input(|i| (i.pointer.hover_pos(), i.pointer.primary_pressed(), i.viewport().clone()));
    let Some(q) = q else { return };
    if v.maximized == Some(true) || v.fullscreen == Some(true) { return }
    const B: f32 = 5.0;
    use viewport::ResizeDirection as D;
    let (n, s, o, e) = (q.y < r.top() + B, q.y > r.bottom() - B, q.x < r.left() + B, q.x > r.right() - B);
    let (d, c) = match (n, s, o, e) {
        (true, _, true, _) => (D::NorthWest, CursorIcon::ResizeNwSe),
        (true, _, _, true) => (D::NorthEast, CursorIcon::ResizeNeSw),
        (_, true, true, _) => (D::SouthWest, CursorIcon::ResizeNeSw),
        (_, true, _, true) => (D::SouthEast, CursorIcon::ResizeNwSe),
        (true, ..) => (D::North, CursorIcon::ResizeVertical),
        (_, true, ..) => (D::South, CursorIcon::ResizeVertical),
        (_, _, true, _) => (D::West, CursorIcon::ResizeHorizontal),
        (_, _, _, true) => (D::East, CursorIcon::ResizeHorizontal),
        _ => return,
    };
    ctx.set_cursor_icon(c);
    if pulsa { ctx.send_viewport_cmd(ViewportCommand::BeginResize(d)) }
}

/// Esquinas redondeadas de Windows 11 en una ventana sin marco.
fn redondear(cc: &eframe::CreationContext) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::{Foundation::HWND, Graphics::Dwm::*};
    if let Ok(h) = cc.window_handle() && let RawWindowHandle::Win32(h) = h.as_raw() {
        let v = DWMWCP_ROUND;
        let _ = unsafe { DwmSetWindowAttribute(HWND(h.hwnd.get() as _), DWMWA_WINDOW_CORNER_PREFERENCE, &v as *const _ as _, 4) };
    }
}

fn estilo(ctx: &Context) {
    // Bahnschrift: la DIN que llevan grabada los objetivos. Viene con Windows 10 y 11.
    if let Ok(b) = std::fs::read(r"C:\Windows\Fonts\bahnschrift.ttf") {
        let mut f = FontDefinitions::default();
        f.font_data.insert("din".into(), Arc::new(FontData::from_owned(b)));
        f.families.get_mut(&FontFamily::Proportional).unwrap().insert(0, "din".into());
        // La DIN no trae estrellas ni flechas.
        if let Ok(b) = std::fs::read(r"C:\Windows\Fonts\seguisym.ttf") {
            f.font_data.insert("simbolos".into(), Arc::new(FontData::from_owned(b)));
            f.families.get_mut(&FontFamily::Proportional).unwrap().insert(1, "simbolos".into());
        }
        ctx.set_fonts(f);
    }
    ctx.set_theme(Theme::Dark);
    ctx.all_styles_mut(|s| {
        for f in s.text_styles.values_mut() { f.size = 14.5 }
        s.spacing.button_padding = vec2(16.0, 9.0);
        s.spacing.item_spacing = vec2(10.0, 8.0);
        s.interaction.selectable_labels = false;
        let v = &mut s.visuals;
        v.override_text_color = None;
        v.panel_fill = FONDO;
        v.extreme_bg_color = Color32::from_gray(26);
        v.selection.bg_fill = Color32::from_gray(110);
        v.selection.stroke = Stroke::new(1.0, CLARO);
        v.window_corner_radius = 14.0.into();
        for (w, f) in [(&mut v.widgets.noninteractive, 42), (&mut v.widgets.inactive, 62), (&mut v.widgets.hovered, 80), (&mut v.widgets.active, 96), (&mut v.widgets.open, 80)] {
            w.corner_radius = 8.0.into();
            w.bg_fill = Color32::from_gray(f);
            w.weak_bg_fill = Color32::from_gray(f);
            w.bg_stroke = Stroke::NONE;
            w.expansion = 0.0;
            w.fg_stroke.color = CLARO;
        }
        v.widgets.noninteractive.fg_stroke.color = Color32::from_gray(180);
    });
}

#[cfg(test)]
mod pruebas {
    #[test]
    fn rafagas_por_tiempo() {
        assert_eq!(super::rafagas(&[10.0, 10.0, 11.0, 13.0, 13.4, 99.0]), [0, 0, 0, 1, 1, 2]);
        // Sin fecha no hay ráfaga.
        assert_eq!(super::rafagas(&[0.0, 0.0, 0.0]), [0, 1, 2]);
        assert!(super::rafagas(&[]).is_empty());
    }
}
