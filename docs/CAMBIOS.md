# S8 Bridge: cambios hechos sobre la versión original

Este documento compara la versión original de [s8-djay-bridge](https://github.com/DavidMrLane/s8-djay-bridge) (commit `334ca52`) con la versión modificada que uso con el **Traktor Kontrol S8** y **djay Pro 6.0.3** en una Mac Mini.

Las capturas de las pantallas **no son montajes**. Salen del mismo código de dibujo del bridge (`skia_screen.rs`), compilado dos veces: una con el código original y otra con el modificado. Las dos versiones reciben exactamente los mismos datos de prueba (canciones, waveform, cues y tempo).

---

## Resumen

| Área | Antes | Después |
|---|---|---|
| Pantalla del deck | Datos en texto plano, cursor de reproducción en el centro | Tono y BPM en etiquetas de color, tiempo restante en rojo en los últimos 30 s, parte ya tocada más oscura, cursor más a la izquierda, nombres de cues |
| Decks C/D | Sin waveform ni datos | Waveform, loop, beat grid, cues y nombre de la canción |
| Navegador | Se trababa y perdía la sincronía con djay | Reintento, re-sincronización y espera de lista corregidos; carpetas azules; tocar Browse abre la biblioteca |
| Looper | No existía | Modo Looper en los pads con pantallas, 3 páginas, colores de djay y faders con soft takeover |
| Packs de Looper | Solo los de djay | Selector de packs con la perilla Browse y app **Looper Pack Maker** para cargar loops propios |
| Overlays | Solo BPM y tono | También el loop al tocar la perilla, aunque no haya telemetría |
| LEDs | FX Select apagado | FX Select tenue en reposo y a tope al presionar |
| Herramientas | Terminal | **S8 Panel** (panel de control) y scripts `.command` |

---

## 1. Pantalla de los decks

![Pantallas de los decks: antes y después](img/pantalla_decks.png)

1. **Tono y BPM en etiquetas.** El tono toma el color de la rueda Camelot y el BPM va en una etiqueta gris. Los datos se separaron del borde derecho.
2. **Últimos 30 segundos.** El tiempo pasa a cuenta regresiva en rojo y parpadea, como en djay. La waveform completa de arriba también parpadea en rojo.
3. **Cursor de reproducción 20 % a la izquierda.** Así se ve más de lo que viene que de lo que ya pasó. La waveform, el grid, los loops y los cues siguen la misma posición.
4. **Nombres de los cues** (Intro, Build, Drop…) sobre la waveform de detalle.
5. **La parte ya tocada se oscurece** en la waveform completa.

![Detalle de los datos del deck](img/zoom_datos.png)

### Decks C y D

La telemetría SYSTEM ONE de djay solo cubre los decks A y B. Para los decks C y D, el bridge ahora lee el canal **PERFORMER LCD** y saca de él:

- la waveform completa y la de detalle;
- el loop activo;
- los hot cues con sus colores;
- el beat grid, desde los análisis de djay (`beatgrid.rs`);
- el título y el artista, desde el historial de djay (`deck_history.rs`), porque ese canal no los envía.

---

## 2. Navegador de la biblioteca

![Navegador: antes y después](img/navegador_carpetas.png)

- **Carpeta azul** junto al nombre de la lista y en cada carpeta o playlist, para saber dónde estás en la biblioteca.
- **Tocar la perilla Browse** muestra la biblioteca, como en Traktor. Se cierra sola 3 segundos después de soltarla si no la giraste ni la presionaste.

Errores corregidos:

```mermaid
flowchart LR
    A[Giro de la perilla Browse] --> B{¿djay se movió?}
    B -- sí --> C[Sigue normal]
    B -- no --> D[Reintenta una sola vez]
    D --> E{¿Se movió en 2 s?}
    E -- no --> F[Deja de insistir y sigue a djay]
    E -- sí --> C
    C --> G[La perilla descansa 0.9 s] --> H[Re-sincroniza la lista con djay]
```

| Problema | Causa | Arreglo |
|---|---|---|
| El scroll se frenaba en la primera carpeta | djay descarta el primer paso justo después de abrir una carpeta | Un solo reintento, y solo si djay no se movió |
| La selección "se movía sola" | Los reintentos se acumulaban | Tope de un reintento; a los 2 s el bridge sigue a djay |
| Se quedaba en "Opening list…" | La lista nueva tenía el mismo título y conteo que la anterior | Pide la lista otra vez cada 2 s y acepta la respuesta aunque no cambie |
| El S8 se desincronizaba de djay | No había re-sincronización | Al soltar la perilla, la lista vuelve a seguir a djay |

---

## 3. Looper (nuevo)

**Freeze** cambia los pads al modo Looper. **Shift + Freeze** abre el Slicer.

![Pantalla del Looper](img/looper.png)

- Cada pantalla muestra 4 pistas. Cada pista tiene su barra de volumen y sus 6 loops, con los colores de djay.
- **3 páginas**, dos filas de loops por página. La banda blanca marca las filas que controlan los pads.
- **Faders con soft takeover.** La marca blanca es la posición física del fader cuando todavía no alcanzó el volumen actual, así el volumen no salta.
- Si el pack se reemplazó con Looper Pack Maker, cada loop se ve como **"nombre de djay: nombre propio"**.

![Selector de packs](img/looper_selector.png)

En modo Looper, la perilla **Browse** abre el selector de packs. Al presionarla, el pack se carga en djay.

---

## 4. Overlays al tocar las perillas

![Overlays de loop y tono](img/overlays.png)

Tocar la perilla de **Loop** muestra el largo del loop, también en los decks C/D. Si todavía no hay telemetría, muestra "Loop —". Antes no aparecía nada.

---

## 5. Looper Pack Maker (app nueva)

djay ignora las carpetas de packs nuevas, pero sí toca los archivos de audio que haya dentro de un pack que ya conoce. La app aprovecha eso: **reemplaza los loops de un pack existente** y guarda una copia del original.

```mermaid
flowchart LR
    A[Loops propios<br/>WAV / MP3 / FLAC] --> B[Ubicación automática<br/>por nombre de archivo]
    B --> C{¿Tempo dentro<br/>del 2 % del pack?}
    C -- no --> D[Marca 'Está a X BPM'<br/>y lo excluye]
    C -- sí --> E[Recorta a 1, 2, 4, 8 o 16 compases<br/>FLAC 44.1 kHz 16 bit]
    E --> F[Respalda el pack original]
    F --> G[Instala sobre el pack de djay]
    G --> H[Se ve en el S8 como<br/>'djay: propio']
```

- Cuadrícula de 8 pistas × 6 loops, con vista previa (barra espaciadora o doble clic).
- El BPM queda fijo al del pack destino. No estira el tiempo: solo avisa si un loop no cuadra.
- Botones para escuchar el pack destino, restaurar el original, borrar packs propios y exportar o importar en ZIP.

---

## 6. S8 Panel (app nueva)

![S8 Panel](img/s8_panel.jpg)

Panel para no usar la Terminal:

- luces de estado del bridge y de djay;
- abrir djay con el bridge, o cerrar el bridge;
- abrir o recompilar Looper Pack Maker;
- todos los scripts `.command` de la carpeta (se agregan solos);
- ver el registro del navegador y abrir la carpeta del bridge.

---

## 7. LEDs

| Botón | Antes | Después |
|---|---|---|
| FX Select | Apagado | Tenue en reposo, a tope mientras se presiona |

---

## 8. Límites conocidos

- **Nombres de efectos:** djay no los envía por SYSTEM ONE ni por PERFORMER. También se probó la salida `beatFxDisplayIndex` del mapeo del DDJ-GRV6, y djay no la actualiza al cambiar de efecto.
- **Packs de Looper nuevos:** djay solo carga los packs de su catálogo. Por eso Looper Pack Maker reemplaza packs existentes en vez de crear packs nuevos.
- **Telemetría SYSTEM ONE:** cubre solo los decks A y B. Los decks C y D dependen del canal PERFORMER.

---

## 9. Archivos

| Archivo | Cambio |
|---|---|
| `src/skia_screen.rs` | +531 / −34: rediseño de pantallas, Looper, navegador |
| `src/main.rs` | +455 / −5: Looper, touch de Browse, LEDs, re-sincronización |
| `src/performer.rs` | +249 / −12: decks C/D (loop, cues, grid, tiles de 1000 ms de djay 6) |
| `src/telemetry.rs` | +32 / −1: nombres de cues |
| `src/midi.rs` | +29: lectura del feedback MIDI de djay |
| `src/looper_pack.rs` | nuevo (257 líneas) |
| `src/beatgrid.rs` | nuevo (147 líneas) |
| `src/deck_history.rs` | nuevo (114 líneas) |
| `src/bin/s8_feature_probe.rs` | nuevo (80 líneas) |
| `tools/looper-pack-maker/` | app nueva (≈1,600 líneas) |
| `tools/s8-panel/` | app nueva (183 líneas) |

### Cómo se generaron las capturas

Se separó el cuerpo de `ScreenState::draw` en `paint_frame(&Canvas)`, para poder dibujar un cuadro en una superficie de CPU sin el S8 conectado. Una prueba (`render_demo`) llena el estado con los mismos datos en las dos versiones y guarda las dos pantallas (960 × 272).
