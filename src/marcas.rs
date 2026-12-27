//! Marcas de cada foto, guardado en disco y copia final con XMP.

use crate::foto::{Fallo, Meta, segmentos};
use crate::origen::{Archivo, Foto, Lugar};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};

#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Marca {
    /// 1 elegida, -1 descartada, 0 sin decidir.
    pub bandera: i8,
    pub estrellas: u8,
    /// 0 sin color; 1 rojo, 2 amarillo, 3 verde, 4 azul.
    pub color: u8,
}

/// La misma foto tiene la misma clave en la tarjeta y en el PC.
pub fn clave(f: &Foto, m: &Meta) -> String {
    let resto = if m.fecha.is_empty() { f.principal().bytes.to_string() } else { m.fecha.clone() };
    format!("{}|{resto}", f.nombre)
}

#[derive(Default)]
pub struct Datos {
    pub marcas: HashMap<String, Marca>,
    pub destino: Option<PathBuf>,
    /// Los últimos usados, para alternar entre el PC y el NAS.
    pub destinos: Vec<PathBuf>,
    pub ultima: Option<PathBuf>,
    pub etiquetas_en: bool,
    pub tira_fija: bool,
}

fn fichero() -> PathBuf {
    // CRIBA_DATOS permite probar sin tocar las marcas reales.
    let d = std::env::var_os("CRIBA_DATOS").map(PathBuf::from);
    d.unwrap_or_else(|| PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join("Criba")).join("criba.json")
}

impl Datos {
    pub fn cargar() -> Self {
        let f = fichero();
        let Ok(t) = std::fs::read(&f) else { return Self::default() };
        let Ok(j) = serde_json::from_slice::<Value>(&t) else {
            // Dañado: se aparta en vez de sobrescribirlo al guardar.
            let _ = std::fs::rename(&f, f.with_extension("dañado.json"));
            return Self::default();
        };
        let ruta = |k: &str| j[k].as_str().map(PathBuf::from);
        Self {
            marcas: j["marcas"].as_object().into_iter().flatten().map(|(k, v)| {
                let n = |i: usize| v[i].as_i64().unwrap_or(0);
                (k.clone(), Marca { bandera: n(0).clamp(-1, 1) as i8, estrellas: n(1).clamp(0, 5) as u8, color: n(2).clamp(0, 4) as u8 })
            }).collect(),
            destino: ruta("destino"),
            destinos: j["destinos"].as_array().into_iter().flatten().filter_map(|v| v.as_str()).map(PathBuf::from).collect(),
            ultima: ruta("ultima"),
            etiquetas_en: j["etiquetas_en"] == true,
            tira_fija: j["tira_fija"] == true,
        }
    }

    // shortcut: un solo archivo y gana la última ventana que guarda; separar por sesión si algún día se usan dos a la vez.
    pub fn guardar(&self) -> Fallo<()> {
        let m: serde_json::Map<_, _> = self.marcas.iter().filter(|(_, m)| **m != Marca::default())
            .map(|(k, m)| (k.clone(), json!([m.bandera, m.estrellas, m.color]))).collect();
        let j = json!({"marcas": m, "destino": self.destino, "destinos": self.destinos, "ultima": self.ultima, "etiquetas_en": self.etiquetas_en, "tira_fija": self.tira_fija});
        let f = fichero();
        let tmp = f.with_extension("tmp");
        std::fs::create_dir_all(f.parent().unwrap())
            .and_then(|_| std::fs::write(&tmp, j.to_string()))
            .and_then(|_| std::fs::rename(&tmp, &f))
            .map_err(|e| format!("No se pueden guardar las marcas: {e}"))
    }
}

const ES: [&str; 5] = ["", "Rojo", "Amarillo", "Verde", "Azul"];
const EN: [&str; 5] = ["", "Red", "Yellow", "Green", "Blue"];

/// Pone una propiedad en un XMP existente sin tocar lo demás (revelados de Lightroom, etc.).
fn poner(x: &str, prop: &str, valor: &str) -> Option<String> {
    let (abre, cierra) = (format!("<{prop}>"), format!("</{prop}>"));
    if let (Some(a), Some(c)) = (x.find(&abre), x.find(&cierra)) {
        return Some(format!("{}{valor}{}", &x[..a + abre.len()], &x[c..]));
    }
    for q in ['"', '\''] {
        let at = format!("{prop}={q}");
        if let Some(a) = x.find(&at).map(|a| a + at.len()) {
            let c = a + x[a..].find(q)?;
            return Some(format!("{}{valor}{}", &x[..a], &x[c..]));
        }
    }
    let d = x.find("<rdf:Description")? + "<rdf:Description".len();
    let ns = if x.contains("xmlns:xmp=") { "" } else { " xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\"" };
    Some(format!("{}{ns} {prop}=\"{valor}\"{}", &x[..d], &x[d..]))
}

fn xmp(previo: Option<&str>, m: Marca, en: bool) -> Fallo<String> {
    const VACIO: &str = "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\n <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n  <rdf:Description rdf:about=\"\"/>\n </rdf:RDF>\n</x:xmpmeta>\n";
    let mut x = previo.unwrap_or(VACIO).to_string();
    let e = "el XMP que ya tenía la foto no se entiende";
    if m.estrellas > 0 { x = poner(&x, "xmp:Rating", &m.estrellas.to_string()).ok_or(e)? }
    if m.color > 0 { x = poner(&x, "xmp:Label", (if en { EN } else { ES })[m.color as usize]).ok_or(e)? }
    Ok(x)
}

/// Lightroom no lee .xmp junto a un JPEG: las marcas van dentro del archivo copiado.
fn xmp_en_jpeg(b: &[u8], m: Marca, en: bool) -> Fallo<Vec<u8>> {
    const ID: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";
    if !b.starts_with(&[0xFF, 0xD8]) { return Err("no es un JPEG".into()) }
    let (mut ini, mut fin, mut previo) = (2, 2, None);
    for s in segmentos(b) {
        if let Some(x) = s.datos(b).strip_prefix(ID) {
            (ini, fin, previo) = (s.ini, s.fin, Some(String::from_utf8_lossy(x).into_owned()));
            break;
        }
        // Detrás de JFIF y Exif, que deben ir primero.
        if matches!(b[s.ini + 1], 0xE0 | 0xE1) && s.fin <= b.len() { (ini, fin) = (s.fin, s.fin) }
    }
    let x = xmp(previo.as_deref(), m, en)?;
    let largo = u16::try_from(2 + ID.len() + x.len()).map_err(|_| "el XMP no cabe en el JPEG")?;
    Ok([&b[..ini], &[0xFF, 0xE1], &largo.to_be_bytes(), ID, x.as_bytes(), &b[fin..]].concat())
}

#[derive(Clone)]
pub struct Encargo {
    pub foto: Foto,
    pub meta: Meta,
    pub marca: Marca,
}

#[derive(Default)]
pub struct Progreso {
    pub hechas: AtomicUsize,
    pub parar: AtomicBool,
}

#[derive(Default, Debug)]
pub struct Informe {
    pub copiadas: usize,
    pub ya_estaban: usize,
    pub errores: Vec<String>,
    pub carpeta: PathBuf,
    /// Fotos que faltan porque el destino dejó de responder.
    pub sin_conexion: usize,
}

/// Quita lo que Windows no admite en el nombre de una carpeta.
pub fn nombre_valido(s: &str) -> String {
    s.chars().filter(|c| !c.is_control() && !r#"\/:*?"<>|"#.contains(*c)).collect::<String>().trim_matches([' ', '.']).into()
}

/// Nunca modifica el origen ni sobrescribe nada en el destino.
pub fn copiar(v: &[Encargo], destino: &Path, titulo: &str, en: bool, p: &Progreso) -> Informe {
    let mut r = Informe { carpeta: destino.into(), ..Default::default() };
    for e in v {
        if p.parar.load(Relaxed) { break }
        let dia = e.meta.fecha.get(..10).map(|d| d.replace(':', "-")).filter(|d| !d.trim().is_empty()).unwrap_or("Sin fecha".into());
        let dir = destino.join(nombre_valido(&format!("{dia} {titulo}")));
        match una(e, &dir, en) {
            Ok(true) => { r.copiadas += 1; r.carpeta = dir }
            Ok(false) => { r.ya_estaban += 1; r.carpeta = dir }
            Err(_) if !destino.is_dir() => {
                // NAS apagado o disco quitado: esperar el tiempo límite foto a foto no sirve de nada.
                r.sin_conexion = v.len() - r.copiadas - r.ya_estaban - r.errores.len();
                break;
            }
            Err(m) => r.errores.push(format!("{}: {m}", e.foto.nombre)),
        }
        p.hechas.fetch_add(1, Relaxed);
    }
    r
}

/// Compara la cabecera (lleva fecha, hora y número): los RAW de Sony pesan todos lo mismo.
fn misma(a: &Archivo, b: &Path) -> bool {
    let (Ok(x), Ok(m)) = (a.leer(0, 32 * 1024), std::fs::metadata(b)) else { return false };
    let y = Archivo { nombre: String::new(), bytes: m.len(), lugar: Lugar::Ruta(b.into()) }.leer(0, 32 * 1024);
    let raw = |v: &[u8]| !v.starts_with(&[0xFF, 0xD8]);
    let fecha = |v: &[u8]| { let m = crate::foto::meta(v); (m.fecha, m.camara, m.ancho) };
    // Al JPEG copiado se le añade XMP, así que se compara por sus datos y no byte a byte.
    y.is_ok_and(|y| if raw(&x) { m.len() == a.bytes && x == y } else { !fecha(&x).0.is_empty() && fecha(&x) == fecha(&y) || x == y && m.len() == a.bytes })
}

/// Espera a que el disco o el NAS confirme que lo ha guardado.
fn escribir(p: &Path, b: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut f = std::fs::File::create(p)?;
    f.write_all(b)?;
    f.sync_all()
}

fn una(e: &Encargo, dir: &Path, en: bool) -> Fallo<bool> {
    let io = |e: std::io::Error| e.to_string();
    std::fs::create_dir_all(dir).map_err(io)?;
    let ext = |a: &Archivo| a.nombre.rsplit_once('.').map_or(String::new(), |x| x.1.to_string());
    // Un mismo nombre libre para RAW, JPEG y XMP.
    let (mut base, mut n) = (e.foto.nombre.clone(), 1);
    // try_exists y no exists: con la red caída, "no lo sé" no puede contar como "no está".
    'nombre: loop {
        for a in e.foto.archivos() {
            let d = dir.join(format!("{base}.{}", ext(a)));
            if d.try_exists().map_err(io)? && !misma(a, &d) {
                n += 1;
                base = format!("{}-{n}", e.foto.nombre);
                continue 'nombre;
            }
        }
        break;
    }
    let marcada = e.marca.estrellas > 0 || e.marca.color > 0;
    let mut nueva = false;
    for a in e.foto.archivos() {
        let d = dir.join(format!("{base}.{}", ext(a)));
        if d.try_exists().map_err(io)? { continue }
        let tmp = dir.join(format!("{base}.{}.criba-tmp", ext(a)));
        let es_jpg = crate::foto::JPG.contains(&&*ext(a).to_lowercase());
        let r = if es_jpg && marcada {
            a.todo().and_then(|b| {
                if b.len() as u64 != a.bytes { return Err("lectura incompleta".into()) }
                escribir(&tmp, &xmp_en_jpeg(&b, e.marca, en)?).map_err(io)
            })
        } else {
            a.copiar(&tmp)
        };
        if let Err(m) = r.and_then(|_| std::fs::rename(&tmp, &d).map_err(io)) {
            let _ = std::fs::remove_file(&tmp);
            return Err(m);
        }
        nueva = true;
    }
    if let Some(raw) = &e.foto.raw {
        let d = dir.join(format!("{base}.xmp"));
        // Si la foto ya tenía .xmp al lado, viaja con ella y conserva sus ajustes.
        let previo = match &raw.lugar { Lugar::Ruta(p) => std::fs::read_to_string(p.with_extension("xmp")).ok(), _ => None };
        if !d.try_exists().map_err(io)? && (marcada || previo.is_some()) {
            escribir(&d, xmp(previo.as_deref(), e.marca, en)?.as_bytes()).map_err(io)?;
        }
    }
    Ok(nueva)
}

#[cfg(test)]
mod pruebas {
    use super::*;
    const M: Marca = Marca { bandera: 1, estrellas: 4, color: 1 };

    #[test]
    fn xmp_nuevo_y_existente() {
        let n = xmp(None, M, false).unwrap();
        assert!(n.contains("xmp:Rating=\"4\"") && n.contains("xmp:Label=\"Rojo\"") && n.matches("xmlns:xmp=").count() == 1, "{n}");
        let lr = r#"<rdf:Description xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmp:Rating="2" crs:Exposure2012="+0.50"/>"#;
        let y = xmp(Some(lr), M, true).unwrap();
        assert!(y.contains("xmp:Rating=\"4\"") && y.contains("Exposure2012=\"+0.50\"") && y.contains("\"Red\"") && !y.contains("\"2\""), "{y}");
        assert!(xmp(Some("<rdf:Description><xmp:Rating>1</xmp:Rating>"), M, true).unwrap().contains("<xmp:Rating>4</xmp:Rating>"));
        assert!(xmp(Some("roto"), M, true).is_err());
    }

    #[test]
    fn jpeg_conserva_imagen_y_exif() {
        let exif = [&[0xFF, 0xE1, 0, 10][..], b"Exif\0\0II"].concat();
        let j = [&[0xFF, 0xD8][..], &exif, &[0xFF, 0xDB, 0, 4, 1, 2, 9, 9]].concat();
        let a = xmp_en_jpeg(&j, M, false).unwrap();
        assert!(a.starts_with(&j[..14]) && a.ends_with(&j[14..]));
        // Repetirlo sustituye el bloque, no lo duplica.
        let b = xmp_en_jpeg(&a, Marca { estrellas: 2, ..M }, false).unwrap();
        assert_eq!(a.len(), b.len());
        assert!(String::from_utf8_lossy(&b).contains("Rating=\"2\""));
    }

    #[test]
    fn copia_sin_pisar() {
        let t = std::env::temp_dir().join(format!("criba-{}", std::process::id()));
        // CRIBA_RED=\\nas\carpeta repite la prueba contra una carpeta de red.
        let d = std::env::var_os("CRIBA_RED").map_or(t.join("d"), |r| PathBuf::from(r).join(format!("criba-prueba-{}", std::process::id())));
        let o = t.join("o");
        std::fs::create_dir_all(&o).unwrap();
        let enc = |bytes: &[u8]| {
            std::fs::write(o.join("DSC1.ARW"), bytes).unwrap();
            let foto = crate::origen::carpeta(&o).unwrap().remove(0);
            vec![Encargo { foto, meta: Meta { fecha: "2026:12:27 10:00:00".into(), ..Default::default() }, marca: M }]
        };
        let hacer = |v: &[Encargo]| copiar(v, &d, "Cumple: Ana", false, &Progreso::default());
        let dir = d.join("2026-12-27 Cumple Ana");
        let r = hacer(&enc(b"uno"));
        assert_eq!((r.copiadas, r.errores.len()), (1, 0), "{r:?}");
        assert!(dir.join("DSC1.xmp").exists());
        assert_eq!(hacer(&enc(b"uno")).ya_estaban, 1);
        // Otra foto con el mismo nombre y tamaño no pisa a la primera.
        assert_eq!(hacer(&enc(b"dos")).copiadas, 1);
        assert_eq!(std::fs::read(dir.join("DSC1.ARW")).unwrap(), b"uno");
        assert_eq!(std::fs::read(dir.join("DSC1-2.ARW")).unwrap(), b"dos");
        // Red caída: para a la primera, sin inventar errores por foto.
        let v = [enc(b"dos"), enc(b"dos"), enc(b"dos")].concat();
        let r = copiar(&v, Path::new(r"\\localhost\no-existe-criba\fotos"), "", false, &Progreso::default());
        assert_eq!((r.copiadas, r.sin_conexion, r.errores.len()), (0, 3, 0), "{r:?}");
        std::fs::remove_dir_all(d).unwrap();
        std::fs::remove_dir_all(t).unwrap();
    }
}
