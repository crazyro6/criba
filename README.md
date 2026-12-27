# Criba

App de Windows para elegir fotos rápido: mete la tarjeta, elige con las flechas y copia las buenas al PC o al NAS. Pensada para una Sony NEX-5R.

## Uso

Abre `Criba.exe`. Si hay una tarjeta o una cámara conectada, las fotos se abren solas. También puedes soltar una carpeta en la ventana.

| Tecla | Qué hace |
| --- | --- |
| ← → | Pasar de foto (con Mayús, de ráfaga) |
| ↑ / ↓ / U | Elegir / descartar / quitar la marca |
| Mayús ↑ | Elegir esta y descartar el resto de su ráfaga |
| S | Ir a la más nítida de la ráfaga |
| Espacio, clic, rueda | Ver al 100 %, acercar |
| C | Comparar; Intro fija la que gana |
| 1 a 5, 6 a 9 | Estrellas, colores (como en Lightroom) |
| G / I / T | Cuadrícula / histograma y datos / tira fija |
| Ctrl+Z / Ctrl+O / Ctrl+E | Deshacer / abrir carpeta / copiar |
| H | Ver todas las teclas |

## Qué hace con tus archivos

- Nunca modifica, mueve ni borra los originales.
- Al copiar crea una carpeta por día. No sobrescribe: si ya hay otra foto con ese nombre, añade `-2`.
- Las estrellas y colores van en un `.xmp` junto al RAW, o dentro de la copia si es un JPEG.
- Elegida y descartada son marcas de Criba: Lightroom no las recibe.
- Las marcas se guardan en `%APPDATA%\Criba\criba.json`, así que puedes cerrar y seguir otro día.

## Cable USB

En la NEX-5R, pon la conexión USB en almacenamiento masivo: se ve como una tarjeta y va mucho más rápido. En MTP también debería abrirse, pero esa vía no está probada con una cámara real.

## Compilar

```powershell
cargo build --profile dist
cargo test --release
```

Si la ruta del proyecto es muy larga, el enlazador de Windows falla: usa `CARGO_TARGET_DIR` con una ruta corta.
Pruebas opcionales: `CRIBA_MUESTRA=foto.arw` (tiempos con un RAW real) y `CRIBA_RED=\\nas\carpeta` (copia por red).

- `src/foto.rs`: metadatos, revelado del RAW, nitidez
- `src/origen.rs`: carpetas, tarjetas, cámaras por MTP
- `src/marcas.rs`: marcas, XMP, copia
- `src/carga.rs`: hilos de carga
- `src/app.rs`: interfaz
