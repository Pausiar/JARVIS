# Seguridad de J.A.R.V.I.S.

Este documento describe qué protege JARVIS, cómo lo hace y, sobre todo, **qué no puede garantizar**. Está escrito a partir del código de la versión 1.2.1. Si algo aquí no coincide con lo que ves en tu equipo, toma el código como referencia y avísanos.

> **Todo lo que sigue es «en la medida de lo posible», no una garantía.** Las palabras «bloquear» y «siempre» describen lo que hace la política cuando reconoce la situación; reconocerla depende de lo que Windows, el OCR y UI Automation dejan ver.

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

Estas reglas no se pueden desactivar desde los ajustes. Se aplican a las situaciones que la política reconoce (ver los límites en la sección 5).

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
| Red | Las herramientas de archivos rechazan las rutas de red (UNC) sin llegar a consultarlas, para no enviar tus credenciales a un servidor ajeno. No se ejecutan programas desde la red. | `red`, `ejecutar_red` |
| Inicio y búsqueda de Windows | No se escribe, ni se pulsan teclas sueltas, ni se pega en el menú Inicio, la búsqueda o la barra de tareas. Para abrir programas se usa `open_app`. | `inicio_busqueda` |
| Intérpretes | Python, IDLE, Node, R, RStudio y MATLAB se tratan como consolas: ni se abren ni se manejan. | `terminal`, `app_bloqueada` |
| Herramientas de desarrollo | En navegadores: `F12`, `Ctrl+Shift+I/J/K/C`, ventanas o campos de DevTools o consola, e «Inspeccionar». También direcciones `javascript:`, `data:` y `vbscript:`. | `devtools`, `esquema_no_permitido` |
| Tabuladores en formularios | `type_text` con tabuladores en navegadores, tiendas, cuadros de diálogo o programas sin identificar. | `tabulador` |
| Redes locales | `fetch_url` no accede a direcciones locales o privadas. | `red_local` |
| Acciones de apagado | El apagado y el reinicio están bloqueados. | `apagado` |
| Teclas ocultas | Texto con caracteres de control (que podría esconder teclas) no se escribe. | `caracteres_de_control` |
| PowerShell fuera de la lista | Todo lo que no sea el subconjunto permitido (ver sección 3). | `powershell` |

---

## 3. Qué pide confirmación

| Acción | Riesgo | Notas |
|---|---|---|
| Borrar o mover archivos (`file_delete`, `file_move`) | Alto | Siempre pregunta. Va a la Papelera. Hay un máximo de 500 elementos por operación. |
| Explorador y escritorio | Alto | Solo son libres las flechas, Inicio/Fin, RePág/AvPág, Tab, Esc, Retroceso, `Ctrl+C/L/F/N`, `Alt+flechas`, `Alt+Tab` y la tecla Windows. Cualquier otra tecla y cualquier texto preguntan. |
| Cuadros de diálogo | Alto | Intro; letras, `Alt+letra`, espacio o texto si no consta que haya un campo de texto enfocado; clics en Guardar, Reemplazar o Abrir. Las rutas tecleadas pasan por las mismas reglas que los archivos. |
| Clics en Inicio o la búsqueda | Alto | Todos. |
| Intro o espacio en una página sin saber qué está enfocado | Alto | La pregunta muestra el nombre y el valor del control enfocado cuando se conocen. |
| Compilar, ejecutar o depurar en un editor | Alto | `F5`–`F11`, `Ctrl+Shift+B`, botones Run/Debug/Ejecutar. |
| Posibles suscripciones | Alto | «Suscribirse», «Subscribe», «Transferir archivos» y frases de tres o más palabras que solo mencionan pagar o comprar. |
| Borrar o desinstalar, o cambios de cuenta | Alto | Sea cual sea la longitud del botón. |
| Archivos de configuración | Alto | Crear archivos o carpetas que empiezan por punto en tu carpeta personal, cualquier cosa en `.vscode` y guiones `.ahk`/`.au3`. |
| Sobrescribir un archivo (`file_write`) | Alto | Antes de sobrescribir se guarda una copia en `data/backups`. |
| Ejecutar un programa, abrir documentos con macros o HTML | Alto | `.exe` y `.msi`, `.docm`, `.xlsm`, `.pptm`, `.html`, etc. |
| `run_powershell` | Alto | Solo comandos de la lista permitida. |
| Acciones de teclado y ratón sobre una ventana ajena | Según contexto | Bajo cuando el objetivo es claro; alto en diálogos de aceptar o confirmar. Un clic sin objetivo identificado también pide confirmación. |
| Pegar | Según el contenido | Se revisa el texto del portapapeles como si se tecleara. |
| Acciones con contenido externo no fiable | Alto | Escribir, borrar, mover, memoria y PowerShell. |
| Abrir rutas de otro perfil de usuario, AppData o carpetas de red | Alto | Lectura con confirmación. |

El contenido no fiable y los datos privados leídos siguen contando durante los **diez turnos siguientes** de la conversación. Tener recuerdos guardados cuenta como manejar datos privados, porque van en el contexto del modelo.

Las acciones de riesgo **bajo** pueden aprobarse **por voz** diciendo «confirmo» o «sí, confirmo». Las de riesgo **alto** solo se aprueban con el botón. Decir «no» o «cancela» deniega cualquier confirmación pendiente.

Si no contestas, la acción se deniega. Hay un tiempo máximo de espera.

La opción `confirm_dangerous` (por defecto `true`) controla las confirmaciones de riesgo bajo. Si la desactivas, esas acciones se ejecutan sin preguntar. Las de riesgo alto y las bloqueadas no cambian.

---

## 4. Cómo detener a JARVIS

Son varias vías independientes. Todas cancelan la tarea en curso, deniegan las confirmaciones pendientes y callan la voz.

1. **Botón Detener** de la ventana.
2. **Atajo `Ctrl+Shift+K`** (configurable en `stop_hotkey`).
3. **Doble pulsación de Esc** (`takeover_double_esc`, solo en Windows).
4. **Mover el ratón** durante una automatización (`takeover_mouse`). Solo cuenta un movimiento deliberado: el detector ignora la deriva lenta y el ruido pequeño. Durante 1,5 s después de aprobar una confirmación el movimiento no cuenta (los clics y Esc sí).
5. **Voz**: «para», «cállate», «silencio», «detente» o «basta», mientras JARVIS trabaja o habla. Se aceptan sin decir la palabra de activación.
6. **Parada de emergencia (PARADA)**: hay que pulsar el botón **dos veces** (la segunda confirmación vale 4 s). Detiene todo **y bloquea las herramientas**; mientras esté activa, el agente no ejecuta ninguna herramienta. Se reactivan con el botón **Reactivar** de la ventana o diciendo o escribiendo «reactivar» (también «desbloquear» o «desbloquear las herramientas»).

Lo que el micrófono capta mientras JARVIS habla (y 0,7 s después) solo sirve para parar o denegar: así una web leída en voz alta no puede darle órdenes. Para pedirle otra cosa, espera a que termine o usa pulsar-para-hablar.

Las indicaciones que escribas mientras JARVIS trabaja se añaden a la tarea en curso. Las que llegaron antes de una parada se descartan con la tarea.

---

## 5. Lo que NO se puede garantizar

Esta sección es la más importante. Léela antes de dejar a JARVIS actuar sin vigilarlo.

- **Detección de compras por la interfaz (GUI) es heurística.** JARVIS busca frases de compra y de resumen de pedido, campos de tarjeta y etiquetas de botón (leídas por OCR y por UI Automation). Una tienda con un diseño poco habitual, texto en una imagen o un idioma no contemplado puede **pasar sin detectarse**. Un botón con un texto neutro («Continuar», un icono) puede completar una compra, sobre todo con la tarjeta guardada.
- **La URL del navegador no se lee.** La comprobación de pagos por dirección solo funciona con las direcciones que el agente abre o escribe. Si la pestaña ya está en una página de pago o un clic lleva a una, esa regla no se activa.
- **OCR de un solo monitor por ventana.** Se lee el monitor donde está el centro de la ventana. Lo que quede en otro monitor no se ve; si no se sabe cuál es, la pantalla cuenta como ilegible.
- **Los navegadores se reconocen por nombre o por el tipo de ventana** (Chromium y Gecko). Esto incluye muchas aplicaciones de escritorio hechas con Electron, que piden más confirmaciones. Otros motores pueden no reconocerse.
- **OCR no es exacto.** Puede confundir letras, no leer textos pequeños y localizar un botón equivocado.
- **UI Automation depende de cada aplicación.** Se usa para el nombre, tipo y valor del control enfocado y el nombre del control bajo el clic. Algunas aplicaciones no informan o informan mal.
- **Cuadros de diálogo modernos.** Las reglas de diálogo se basan en la clase clásica de Windows (`#32770`); los diálogos propios de una aplicación o XAML no la usan.
- **Explorador, Inicio y consolas se reconocen por proceso y clase de ventana.** Lanzadores de terceros, gestores de archivos alternativos, consolas dentro de otras aplicaciones o intérpretes con otro nombre no están cubiertos.
- **Lo que se escribe por partes** solo se vigila en casos concretos (tarjetas dentro del mismo turno, direcciones `javascript:` al pulsar Intro). Un IBAN u otro dato repartido entre varias llamadas o turnos puede pasar.
- **El eco de voz se estima por tiempos.** Altavoces con mucho retardo (Bluetooth) pueden superar el margen.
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

## Controles numerados y cursor (1.3.0)

- `ui_snapshot` solo lee nombres, tipos y posiciones; nunca el contenido de los campos, y las contraseñas salen como «campo de contraseña».
- `click_element` pasa por las mismas reglas de clic que `click_text` (compras, pegar, ventana que cambia).
- `task_done` es una señal interna del agente: no actúa sobre el equipo.
- `draw` arrastra sin preguntar solo en Paint; en cualquier otra ventana pide confirmación de riesgo alto. Se detiene si otra ventana tapa el punto.
