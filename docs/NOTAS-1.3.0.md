# Notas de la versión 1.3.0

JARVIS termina las órdenes largas, pulsa controles por su número y muestra un cursor propio mientras actúa. Parte de las ideas vienen de [freefall](https://github.com/walidboulanouar/freefall).

Lee también [SEGURIDAD.md](SEGURIDAD.md) y las [notas de la 1.2.1](NOTAS-1.2.1.md).

---

## 1. Cambios

### Órdenes con varias acciones

- Antes, una orden larga acababa tras una o dos acciones: el modelo escribía «Ahora abro…» sin llamar a la herramienta y JARVIS lo daba por final.
- El agente termina ahora con la herramienta `task_done`. Si el modelo anuncia una acción sin hacerla, o dice que algo está hecho sin haber ejecutado nada, se le insiste; si sigue igual, informa «Tarea incompleta».
- Nunca se insiste después de una acción bloqueada o denegada.
- `tab`, las flechas, `backspace` y `scroll` pueden repetirse hasta 9 veces seguidas.
- Por voz, una frase que empieza por «y», «luego», «después»… justo tras una orden se acepta sin repetir «Jarvis». Las frases pueden durar hasta 28 s.

### Controles numerados

- `ui_snapshot` lista los controles de la ventana activa (UI Automation) y `click_element` pulsa uno por su número. Pasa por las mismas reglas que `click_text`, incluida la de «Pegar».

### Cursor de JARVIS

- Mientras trabaja, un reactor acompaña al puntero y vuela hasta donde va a hacer clic. Los clics lo atraviesan y no roba el foco. Se desactiva en Ajustes (`ghost_cursor`).

### Escritura

- En el Bloc de notas de Windows 11, `type_text` podía repetir un carácter en lugar del resto de la frase. Ahora envía los caracteres de uno en uno.

---

## 2. Comprobaciones hechas

- `cargo test --workspace`: todas las pruebas pasan.
- Con el binario release y NVIDIA NIM (`nvidia/nemotron-3.5-super-vl-120b-a12b`): orden de varias acciones, escritura en el Bloc de notas, `ui_snapshot` + `click_element` en modo texto y desde la ventana con el cursor activo.
- Cursor: capturas de pantalla, clics que lo atraviesan y foco intacto.

**Pendiente de probar a mano:** órdenes partidas por voz, el cursor con la ventana minimizada y en varios monitores con distinta escala.
