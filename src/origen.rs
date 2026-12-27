//! De dónde salen las fotos: carpetas, tarjetas y cámaras por USB (MTP).

use crate::foto::{Fallo, JPG, RAW};
use std::collections::BTreeMap;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc::Sender};
use std::time::Duration;
use windows::Win32::Devices::PortableDevices::*;
use windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW};
use windows::Win32::System::Com::*;
use windows::core::{GUID, HSTRING, PWSTR};

#[derive(Clone)]
pub enum Lugar {
    Ruta(PathBuf),
    Mtp(Arc<Mtp>, String),
}

#[derive(Clone)]
pub struct Archivo {
    pub nombre: String,
    pub bytes: u64,
    pub lugar: Lugar,
}

/// Una foto: el RAW, el JPEG o la pareja.
#[derive(Clone)]
pub struct Foto {
    pub nombre: String,
    pub raw: Option<Archivo>,
    pub jpg: Option<Archivo>,
}

impl Foto {
    pub fn principal(&self) -> &Archivo {
        self.raw.as_ref().or(self.jpg.as_ref()).expect("una foto tiene al menos un archivo")
    }
    pub fn archivos(&self) -> impl Iterator<Item = &Archivo> {
        self.raw.iter().chain(&self.jpg)
    }
}

impl Archivo {
    /// Lee `cuantos` bytes desde `desde`; menos si el archivo acaba antes.
    pub fn leer(&self, desde: u64, cuantos: u64) -> Fallo<Vec<u8>> {
        // Las posiciones vienen del propio archivo: si está dañado podrían pedir gigas.
        let cuantos = cuantos.min(self.bytes.saturating_sub(desde));
        match &self.lugar {
            Lugar::Ruta(p) => {
                let mut f = std::fs::File::open(p).map_err(|e| e.to_string())?;
                f.seek(SeekFrom::Start(desde)).map_err(|e| e.to_string())?;
                let mut v = Vec::with_capacity(cuantos as usize);
                f.take(cuantos).read_to_end(&mut v).map_err(|e| e.to_string())?;
                Ok(v)
            }
            Lugar::Mtp(m, id) => {
                let mut v = Vec::with_capacity(cuantos as usize);
                m.leer(id, desde, cuantos, &mut |b| { v.extend_from_slice(b); Ok(()) })?;
                Ok(v)
            }
        }
    }

    pub fn todo(&self) -> Fallo<Vec<u8>> {
        self.leer(0, self.bytes)
    }

    pub fn copiar(&self, a: &Path) -> Fallo<()> {
        match &self.lugar {
            Lugar::Ruta(p) => { std::fs::copy(p, a).map_err(|e| e.to_string())?; }
            Lugar::Mtp(m, id) => {
                let mut f = std::fs::File::create(a).map_err(|e| e.to_string())?;
                m.leer(id, 0, self.bytes, &mut |b| f.write_all(b).map_err(|e| e.to_string()))?;
                f.sync_all().map_err(|e| e.to_string())?;
            }
        }
        let n = std::fs::metadata(a).map_err(|e| e.to_string())?.len();
        if n == self.bytes { Ok(()) } else { Err(format!("copia incompleta: {n} de {} bytes", self.bytes)) }
    }
}

/// Junta RAW y JPEG del mismo nombre y carpeta.
fn emparejar(archivos: Vec<(String, Archivo)>) -> Vec<Foto> {
    let mut m: BTreeMap<(String, String), Foto> = BTreeMap::new();
    for (carpeta, a) in archivos {
        let Some((base, ext)) = a.nombre.rsplit_once('.') else { continue };
        let ext = ext.to_lowercase();
        let (raw, jpg) = (RAW.contains(&&*ext), JPG.contains(&&*ext));
        if !raw && !jpg || base.starts_with("._") { continue }
        let f = m.entry((carpeta, base.to_lowercase())).or_insert_with(|| Foto { nombre: base.into(), raw: None, jpg: None });
        *(if raw { &mut f.raw } else { &mut f.jpg }) = Some(a);
    }
    m.into_values().collect()
}

pub fn carpeta(raiz: &Path) -> Fallo<Vec<Foto>> {
    let raiz = if raiz.is_file() { raiz.parent().unwrap_or(raiz) } else { raiz };
    std::fs::read_dir(raiz).map_err(|e| format!("No se puede abrir {}: {e}", raiz.display()))?;
    let mut pila = vec![raiz.to_path_buf()];
    let mut v = vec![];
    while let Some(d) = pila.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let Ok(m) = e.metadata() else { continue };
            let nombre = e.file_name().to_string_lossy().into_owned();
            // `is_dir` es falso en enlaces simbólicos, así que no hay bucles.
            if m.is_dir() {
                if !nombre.starts_with(['.', '$']) { pila.push(e.path()) }
            } else {
                v.push((d.to_string_lossy().into_owned(), Archivo { nombre, bytes: m.len(), lugar: Lugar::Ruta(e.path()) }));
            }
        }
    }
    Ok(emparejar(v))
}

#[derive(Clone, PartialEq, Debug)]
pub enum Dispositivo {
    Tarjeta { ruta: PathBuf, nombre: String },
    Camara { id: String, nombre: String },
}

impl Dispositivo {
    pub fn nombre(&self) -> &str {
        match self { Self::Tarjeta { nombre, .. } | Self::Camara { nombre, .. } => nombre }
    }
    /// Las tarjetas y las cámaras Sony. Un móvil enchufado para cargar, no.
    pub fn se_abre_sola(&self) -> bool {
        match self { Self::Tarjeta { .. } => true, Self::Camara { id, .. } => id.to_lowercase().contains("vid_054c") }
    }
    pub fn abrir(&self) -> Fallo<Vec<Foto>> {
        match self {
            Self::Tarjeta { ruta, .. } => carpeta(&ruta.join("DCIM")),
            Self::Camara { id, .. } => Mtp::abrir(id)?.fotos(),
        }
    }
}

/// Avisa con la lista completa cada vez que se conecta o desconecta algo.
pub fn vigilar(tx: Sender<Vec<Dispositivo>>, despertar: impl Fn() + Send + 'static) {
    std::thread::spawn(move || {
        com();
        let gestor: Option<IPortableDeviceManager> = unsafe { CoCreateInstance(&PortableDeviceManager, None, CLSCTX_INPROC_SERVER) }.ok();
        let mut antes = None;
        loop {
            let mut v = tarjetas();
            if let Some(g) = &gestor { v.extend(camaras(g).unwrap_or_default()) }
            if antes.as_ref() != Some(&v) {
                if tx.send(v.clone()).is_err() { return }
                despertar();
                antes = Some(v);
            }
            std::thread::sleep(Duration::from_millis(700));
        }
    });
}

fn tarjetas() -> Vec<Dispositivo> {
    const EXTRAIBLE: u32 = 2;
    let mascara = unsafe { GetLogicalDrives() };
    (0..26).filter(|i| mascara >> i & 1 == 1).filter_map(|i| {
        let raiz = format!("{}:\\", (b'A' + i) as char);
        let h = HSTRING::from(&raiz);
        let ruta = PathBuf::from(&raiz);
        if unsafe { GetDriveTypeW(&h) } != EXTRAIBLE || !ruta.join("DCIM").is_dir() { return None }
        let mut n = [0u16; 64];
        let _ = unsafe { GetVolumeInformationW(&h, Some(&mut n), None, None, None, None) };
        let etiqueta = String::from_utf16_lossy(&n).trim_end_matches('\0').to_string();
        let nombre = if etiqueta.is_empty() { format!("Tarjeta ({}:)", &raiz[..1]) } else { format!("{etiqueta} ({}:)", &raiz[..1]) };
        Some(Dispositivo::Tarjeta { ruta, nombre })
    }).collect()
}

fn com() {
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
}

/// Copia y libera una cadena que devuelve COM.
fn cadena(p: PWSTR) -> String {
    if p.is_null() { return String::new() }
    let s = unsafe { p.to_string() }.unwrap_or_default();
    unsafe { CoTaskMemFree(Some(p.0 as _)) };
    s
}

fn camaras(g: &IPortableDeviceManager) -> windows::core::Result<Vec<Dispositivo>> {
    unsafe {
        g.RefreshDeviceList()?;
        let mut n = 0;
        g.GetDevices(std::ptr::null_mut(), &mut n)?;
        if n == 0 { return Ok(vec![]) }
        let mut ids = vec![PWSTR::null(); n as usize];
        g.GetDevices(ids.as_mut_ptr(), &mut n)?;
        // Las unidades USB también salen aquí, como "swd#wpdbusenum": esas ya son tarjetas.
        Ok(ids.into_iter().map(cadena).filter(|id| id.to_lowercase().starts_with(r"\\?\usb#")).map(|id| {
            let h = HSTRING::from(&id);
            let mut t = [0u16; 128];
            let mut k = t.len() as u32;
            let ok = g.GetDeviceFriendlyName(&h, PWSTR(t.as_mut_ptr()), &mut k).is_ok()
                || { k = t.len() as u32; g.GetDeviceDescription(&h, PWSTR(t.as_mut_ptr()), &mut k).is_ok() };
            let nombre = if ok { String::from_utf16_lossy(&t).trim_end_matches('\0').to_string() } else { "Cámara USB".into() };
            Dispositivo::Camara { id, nombre }
        }).collect())
    }
}

/// Cámara o teléfono abierto por MTP. Solo atiende una lectura a la vez.
pub struct Mtp(Mutex<IPortableDeviceContent>, #[allow(dead_code)] IPortableDevice);
// PortableDeviceFTM es "free-threaded": se puede usar desde cualquier hilo del MTA.
unsafe impl Send for Mtp {}
unsafe impl Sync for Mtp {}

impl Mtp {
    fn abrir(id: &str) -> Fallo<Arc<Self>> {
        com();
        let f = || -> windows::core::Result<Self> {
            unsafe {
                let v: IPortableDeviceValues = CoCreateInstance(&PortableDeviceValues, None, CLSCTX_INPROC_SERVER)?;
                v.SetStringValue(&WPD_CLIENT_NAME, &HSTRING::from("Criba"))?;
                v.SetUnsignedIntegerValue(&WPD_CLIENT_DESIRED_ACCESS, 0x8000_0000)?; // GENERIC_READ
                let d: IPortableDevice = CoCreateInstance(&PortableDeviceFTM, None, CLSCTX_INPROC_SERVER)?;
                d.Open(&HSTRING::from(id), &v)?;
                Ok(Self(Mutex::new(d.Content()?), d))
            }
        };
        f().map(Arc::new).map_err(|e| format!("La cámara no responde: {}", e.message()))
    }

    fn fotos(self: Arc<Self>) -> Fallo<Vec<Foto>> {
        let c = self.0.lock().unwrap();
        let mut v = vec![];
        let r = (|| -> windows::core::Result<()> {
            let props = unsafe { c.Properties()? };
            let mut pila = vec!["DEVICE".to_string()];
            while let Some(padre) = pila.pop() {
                let e = unsafe { c.EnumObjects(0, &HSTRING::from(&padre), None)? };
                loop {
                    let mut ids = [PWSTR::null(); 32];
                    let mut n = 0;
                    unsafe { e.Next(&mut ids, &mut n).ok()? };
                    for id in ids.into_iter().take(n as usize).map(cadena) {
                        let Ok(p) = (unsafe { props.GetValues(&HSTRING::from(&id), None) }) else { continue };
                        let tipo = unsafe { p.GetGuidValue(&WPD_OBJECT_CONTENT_TYPE) }.unwrap_or(GUID::zeroed());
                        if tipo == WPD_CONTENT_TYPE_FOLDER || tipo == WPD_CONTENT_TYPE_FUNCTIONAL_OBJECT {
                            pila.push(id);
                            continue;
                        }
                        let nombre = unsafe { p.GetStringValue(&WPD_OBJECT_ORIGINAL_FILE_NAME) }.map(cadena).unwrap_or_default();
                        let bytes = unsafe { p.GetUnsignedLargeIntegerValue(&WPD_OBJECT_SIZE) }.unwrap_or(0);
                        v.push((padre.clone(), Archivo { nombre, bytes, lugar: Lugar::Mtp(self.clone(), id) }));
                    }
                    if n < 32 { break }
                }
            }
            Ok(())
        })();
        r.map_err(|e| format!("No se pueden leer las fotos de la cámara: {}", e.message()))?;
        Ok(emparejar(v))
    }

    fn leer(&self, id: &str, desde: u64, cuantos: u64, salida: &mut dyn FnMut(&[u8]) -> Fallo<()>) -> Fallo<()> {
        com();
        let c = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let err = |e: windows::core::Error| format!("La cámara dejó de responder: {}", e.message());
        unsafe {
            let (mut optimo, mut s) = (0u32, None);
            c.Transfer().and_then(|t| t.GetStream(&HSTRING::from(id), &WPD_RESOURCE_DEFAULT, STGM_READ.0, &mut optimo, &mut s)).map_err(err)?;
            let s = s.ok_or("La cámara no devolvió datos")?;
            let mut buf = vec![0u8; (optimo as usize).clamp(64 * 1024, 1024 * 1024)];
            // Muchas cámaras no permiten saltar dentro del archivo: entonces se lee y se descarta.
            let mut saltar = if desde > 0 && s.Seek(desde as i64, STREAM_SEEK_SET, None).is_err() { desde } else { 0 };
            let mut faltan = cuantos;
            while faltan > 0 {
                let pedir = (buf.len() as u64).min(saltar + faltan) as u32;
                let mut n = 0;
                s.Read(buf.as_mut_ptr() as _, pedir, Some(&mut n)).ok().map_err(err)?;
                if n == 0 { break }
                let quita = saltar.min(n as u64);
                saltar -= quita;
                salida(&buf[quita as usize..n as usize])?;
                faltan -= n as u64 - quita;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn parejas() {
        let a = |n: &str| ("d".to_string(), Archivo { nombre: n.into(), bytes: 1, lugar: Lugar::Ruta(n.into()) });
        let v = emparejar(vec![a("DSC1.ARW"), a("DSC1.JPG"), a("DSC2.jpg"), a("._DSC2.jpg"), a("MOV.MTS"), a("x")]);
        assert_eq!(v.len(), 2);
        assert!(v[0].raw.is_some() && v[0].jpg.is_some());
        assert_eq!(v[1].principal().nombre, "DSC2.jpg");
    }

    #[test]
    fn enumerar_dispositivos_no_falla() {
        com();
        let g: IPortableDeviceManager = unsafe { CoCreateInstance(&PortableDeviceManager, None, CLSCTX_INPROC_SERVER) }.unwrap();
        println!("{:?} {:?}", tarjetas(), camaras(&g).unwrap());
    }
}
