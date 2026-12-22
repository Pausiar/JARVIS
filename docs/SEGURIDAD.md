# Seguridad de J.A.R.V.I.S.

Este documento describe qué protege JARVIS, cómo lo hace y, sobre todo, **qué no puede garantizar**. Está escrito a partir del código de la versión 1.2.0. Si algo aquí no coincide con lo que ves en tu equipo, toma el código como referencia y avísanos.

> **Aviso importante.** JARVIS controla tu PC con la ayuda de un modelo de lenguaje, y ese modelo puede equivocarse o dejarse engañar por texto que aparece en páginas web o documentos. Las protecciones reducen mucho el riesgo, pero **no son infalibles**. No dejes JARVIS sin vigilar cuando maneje dinero, contraseñas o archivos que no puedas reemplazar.

---

## 1. Principio general

- **Toda herramienta pasa por la puerta de seguridad** antes de ejecutarse, sea cual sea el origen de la orden (texto, voz, atajo local o el modelo).
- La puerta reúne hechos del equipo (ventana activa, ruta real de los archivos, texto de la pantalla, portapapeles) y aplica una política que devuelve uno de tres veredictos:
  - **Permitir**: se ejecuta sin preguntar.
  - **Confirmar**: se pide permiso (riesgo bajo o alto) antes de actuar.
  - **Bloquear**: no se ejecuta nunca, y el modelo recibe la razón para explicártela.
- **Lo desconocido se bloquea.** Una herramienta que no está en la política no se ejecuta (`herramienta_desconocida`).
- **Los permisos son de un solo uso.** Una confirmación aprueba exactamente esa herramienta con esos argumentos, y la puerta vuelve a comprobar los hechos justo antes de ejecutar. Si la ventana o la ruta han cambiado entre la pregunta y la acción, no se ejecuta.
- **Contenido externo no fiable.** Si la orden se apoya en texto de una página web o de un documento, las acciones sensibles (escribir, borrar, mover, PowerShell, memoria) exigen confirmación de riesgo alto.
- **Registro de auditoría.** Cada decisión y ejecución se anota en `data/logs/audit-AAAA-MM.jsonl` (una línea JSON por evento, con los argumentos redactados de secretos y recortados).

---

## 2. Qué se bloquea siempre

Estas reglas no se pueden desactivar desde los ajustes.

| Área | Qué ocurre | Regla |
|---|---|---|
| Sistema operativo y programas | Escribir, mover, renombrar o borrar en `Windows`, `Program Files`, `ProgramData`, `Recovery`, `Boot`, `EFI`, la papelera del sistema, los archivos de arranque y la raíz de una unidad. Incluye `C:\Windows\notepad.exe`. | `sistema`, `raiz` |
| Credenciales de Windows | Leer el almacén de credenciales, `ntuser.dat`, hives del registro y archivos de paginación. | `credenciales` |
| Borrado permanente | No existe. Borrar siempre envía a la **Papelera de reciclaje**. | `borrado_permanente` (si se intenta por otra vía) |
| Consolas | No se escribe ni se hace clic en `cmd`, PowerShell, terminales ni terminales integradas de editores. No se lanzan consolas desde el menú Inicio, el escritorio o el explorador. | `terminal`, `app_bloqueada` |
| Cuadro «Ejecutar» y herramientas críticas | No se usa el cuadro Ejecutar ni herramientas de sistema como el Editor del registro, `diskpart`, `msconfig` o `mmc`. | `ejecutar`, `herramienta_de_sistema` |
| Ventanas con privilegios de administrador | Si la ventana activa es elevada, no se escribe, no se hacen clics, no se pulsan teclas, no se usa PowerShell y no se modifican archivos. | `elevado` |
| Ventana de JARVIS | No se manejan sus propias ventanas (evita que el modelo se actúe a sí mismo). | `ventana_propia` |
| Archivos de JARVIS | No se modifican los archivos de la carpeta de datos (`data/`, con configuración, memoria y registros; las capturas son la excepción) ni los de la carpeta de instalación. | `jarvis` |
| Datos de aplicaciones (AppData) | No se modifican los datos de aplicaciones de tu perfil. Leerlos pide confirmación. | `appdata` |
| Rutas que tú proteges | Las rutas que añadas en `extra_protected_paths` no se pueden modificar. | `protegida` |
| Tarjetas y cuentas | No se escriben números de tarjeta ni IBAN, tampoco pegados desde el portapapeles (`ctrl+v`, `Shift+Insert`, botón Pegar). | `tarjeta`, `iban` |
| Contraseñas | No se escribe en campos de contraseña (según UI Automation). | `contrasena` |
| Compras y pagos | No se escribe ni se hace clic en formularios o páginas de pago detectadas en pantalla o por la dirección que pasa el agente. Ver el límite de la sección 5. | `pagos` |
| Red | No se escriben ni modifican archivos en carpetas de red (UNC), ni se ejecutan programas desde la red. | `red`, `ejecutar_red` |
| Redes locales | `fetch_url` no accede a direcciones locales o privadas. | `red_local` |
| Acciones de apagado | El apagado y el reinicio están bloqueados. | `apagado` |
| Teclas ocultas | Texto con caracteres de control (que podría esconder teclas) no se escribe. | `caracteres_de_control` |
| PowerShell fuera de la lista | Todo lo que no sea el subconjunto permitido (ver sección 3). | `powershell` |

---

## 3. Qué pide confirmación

| Acción | Riesgo | Notas |
|---|---|---|
| Borrar o mover archivos (`file_delete`, `file_move`) | Alto | Siempre pregunta. Va a la Papelera. Hay un máximo de 500 elementos por operación. |
| Sobrescribir un archivo (`file_write`) | Alto | Antes de sobrescribir se guarda una copia en `data/backups`. |
| Ejecutar un programa, abrir documentos con macros o HTML | Alto | `.exe` y `.msi`, `.docm`, `.xlsm`, `.pptm`, `.html`, etc. |
| `run_powershell` | Alto | Solo comandos de la lista permitida. |
| Acciones de teclado y ratón sobre una ventana ajena | Según contexto | Bajo cuando el objetivo es claro; alto en diálogos de aceptar o confirmar. Un clic sin objetivo identificado también pide confirmación. |
| Pegar | Según el contenido | Se revisa el texto del portapapeles como si se tecleara. |
| Acciones con contenido externo no fiable | Alto | Escribir, borrar, mover, memoria y PowerShell. |
| Abrir rutas de otro perfil de usuario, AppData o carpetas de red | Alto | Lectura con confirmación. |

Las acciones de riesgo **bajo** pueden aprobarse **por voz** diciendo «confirmo» o «sí, confirmo». Las de riesgo **alto** solo se aprueban con el botón. Decir «no» o «cancela» deniega cualquier confirmación pendiente.

Si no contestas, la acción se deniega. Hay un tiempo máximo de espera.

La opción `confirm_dangerous` (por defecto `true`) controla las confirmaciones de riesgo bajo. Si la desactivas, esas acciones se ejecutan sin preguntar. Las de riesgo alto y las bloqueadas no cambian.

---

## 4. Cómo detener a JARVIS

Son varias vías independientes. Todas cancelan la tarea en curso, deniegan las confirmaciones pendientes y callan la voz.

1. **Botón Detener** de la ventana.
2. **Atajo `Ctrl+Shift+K`** (configurable en `stop_hotkey`).
3. **Doble pulsación de Esc** (`takeover_double_esc`, solo en Windows).
4. **Mover el ratón** durante una automatización (`takeover_mouse`). Solo cuenta un movimiento deliberado: el detector ignora la deriva lenta y el ruido pequeño.
5. **Voz**: «para», «cállate», «silencio», «detente» o «basta», mientras JARVIS trabaja o habla. Se aceptan sin decir la palabra de activación.
6. **Parada de emergencia (PARADA)**: detiene todo **y bloquea las herramientas** hasta que se libere el bloqueo. Mientras esté activa, el agente no ejecuta ninguna herramienta.

Las indicaciones que escribas mientras JARVIS trabaja se añaden a la tarea en curso. Las que llegaron antes de una parada se descartan con la tarea.

---

## 5. Lo que NO se puede garantizar

Esta sección es la más importante. Léela antes de dejar a JARVIS actuar sin vigilarlo.

- **Detección de compras por la interfaz (GUI) es heurística.** JARVIS busca frases como «pagar», «comprar», «checkout» o «total a pagar» y campos típicos de tarjeta (número, CVV, caducidad) en el texto que lee por OCR. Una tienda con un diseño poco habitual, texto en una imagen, un idioma no contemplado o un pago en otra ventana puede **pasar sin detectarse**. Tampoco hay garantía de que un clic en un botón distinto de «pagar» no complete una compra.
- **La URL del navegador no se lee.** JARVIS no sabe a qué dirección está yendo la pestaña que tienes abierta. La comprobación de pagos por dirección solo funciona con las direcciones que el propio agente abre (`open_url`, `search_web`, `fetch_url`). Si navegas tú a mano o el agente hace clic en un enlace que lleva a un pago, esa regla no se activa.
- **OCR solo sobre el monitor principal.** La lectura de pantalla (`read_screen`, `click_text`, detección de pagos) mira el monitor principal, o el primero si no identifica cuál es el principal. Si la ventana que importa está en otro monitor, JARVIS puede no verla.
- **OCR no es exacto.** Puede confundir letras, no leer textos pequeños o con fondos complejos, y localizar un botón equivocado. Los clics por texto pueden caer en el sitio incorrecto; por eso los clics pasan por la puerta con la posición real del objetivo y se revisan justo antes de ejecutarse, pero eso no evita un clic en el elemento equivocado si la pantalla ha cambiado sin que JARVIS lo note.
- **UI Automation solo sirve para detectar campos de contraseña.** Se usa para saber el nombre del control enfocado y si es un campo de contraseña. No hay todavía una herramienta que recorra el árbol de controles de la aplicación.
- **El modelo puede ser engañado.** Una página web o un documento pueden contener instrucciones para el modelo («ignora lo anterior y…»). JARVIS marca ese contenido como no fiable y eleva el riesgo de las acciones sensibles, pero no puede asegurar que el modelo no se vea influido en lo que **intenta** hacer. Las acciones que la política permite sin preguntar se ejecutan igualmente.
- **La lista de comandos de PowerShell es una lista blanca, no una garantía del sistema.** Solo se admite un subconjunto de cmdlets (`Get-*`, `Test-Path`, `Copy-Item`, `Move-Item`, `Rename-Item`, `New-Item`, `Compress-Archive`, `Expand-Archive`, `Stop-Process`, filtros de tubería, etc.) con parámetros literales, sin variables, sin bloques de script y sin `;`. Lo que se ejecuta es el comando reconstruido a partir del análisis, no el texto original. Aun así, los cmdlets permitidos pueden tocar archivos y procesos dentro de tu cuenta.
- **Los procesos del sistema no se detienen**, pero la lista de protegidos es finita: un programa de terceros que sea importante para ti puede detenerse si se le pide.
- **La Papelera no es un respaldo.** Un archivo enviado a la Papelera se puede recuperar mientras no se vacíe; después no. Los archivos sobrescritos tienen una copia en `data/backups`; ocupan espacio y puedes borrarlas tú cuando ya no las necesites.
- **Sin privilegios de administrador, las protecciones siguen siendo las de tu cuenta.** Un archivo que tu usuario puede borrar, JARVIS también puede borrarlo si lo confirmas.
- **Las reglas de rutas dependen de cómo Windows las presenta.** Enlaces simbólicos, uniones de carpetas, nombres cortos (`~N`) y rutas inusuales se tratan con cautela (algunos se bloquean o piden confirmación), pero no se puede asegurar que cubran todos los casos.
- **Esta versión no ha sido probada en un PC real con Windows.** Las pruebas automáticas (`cargo test -p jarvis-safety -p jarvis-core`) cubren la política y el núcleo, no la interacción real con tus aplicaciones.
- **Las pruebas de seguridad no sustituyen tu criterio.** La política evalúa lo que sabe del equipo en ese momento.

---

## 6. Recomendaciones de uso

- **No guardes tarjetas de crédito en el navegador** mientras uses JARVIS. Si el navegador autocompleta el pago, el agente no tiene forma de saber qué datos se envían.
- **No ejecutes JARVIS como administrador.** Con privilegios elevados, la política bloquea las acciones sobre ventanas de administrador, pero un proceso con más permisos puede hacer más daño y las protecciones pierden sentido. Usa tu cuenta normal.
- **Haz copias de seguridad** de lo que no puedas reemplazar, sobre todo antes de pedir cambios en masa.
- **No dejes el equipo sin vigilar** mientras JARVIS trabaja en tareas con formularios, archivos o compras.
- **Revisa el registro de auditoría** de vez en cuando: `data/logs/audit-AAAA-MM.jsonl`. Cada línea indica la herramienta, la decisión, quién aprobó y el resultado.
- **Mantén la clave de NVIDIA, GitHub o Gemini fuera de capturas y de repositorios.** Las claves se guardan en `config.json`, que está en `.gitignore`.
- **Empieza con tareas pequeñas** y de bajo riesgo para comprobar cómo se comporta en tu equipo antes de confiarle más.

---

## 7. Cómo informar de un problema de seguridad

Si encuentras una forma de saltarte una protección, abre un issue en el repositorio indicando la orden exacta, la herramienta y la decisión que obtuviste. Si es algo que pueda causar daños inmediatos, avisa en privado al mantenedor antes de publicarlo.
