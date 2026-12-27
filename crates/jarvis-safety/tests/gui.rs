use jarvis_safety::gui::{classify_app, classify_click, classify_keys, classify_text};
use jarvis_safety::{
    ClickTarget, Decision, Facts, KnownDirs, PolicyCfg, Risk, ScreenCtx, WindowCtx,
};

fn cfg() -> PolicyCfg {
    PolicyCfg {
        own_hotkeys: vec!["Ctrl+Alt+J".into()],
        ..PolicyCfg::default()
    }
}

fn win(process: &str, class: &str, title: &str) -> WindowCtx {
    WindowCtx {
        process: process.into(),
        class: class.into(),
        title: title.into(),
        ..WindowCtx::default()
    }
}

fn on(w: WindowCtx) -> Facts {
    Facts {
        window: Some(w),
        screen: ScreenCtx::Text("Inicio Productos Ayuda".into()),
        ..Facts::default()
    }
}

fn notepad() -> Facts {
    on(win("notepad.exe", "Notepad", "Sin título: Bloc de notas"))
}

fn chrome(screen: &str) -> Facts {
    let mut f = on(win("chrome.exe", "Chrome_WidgetWin_1", "Tienda - Chrome"));
    f.screen = ScreenCtx::Text(screen.into());
    f
}

fn click(mut f: Facts, label: &str) -> Decision {
    f.click = Some(ClickTarget {
        label: label.into(),
        ..ClickTarget::default()
    });
    classify_click(&f, &cfg())
}

fn keys(f: &Facts, combo: &str) -> Decision {
    classify_keys(combo, f, &cfg())
}

fn text(f: &Facts, t: &str) -> Decision {
    classify_text(t, f, &cfg())
}

fn blocked(d: &Decision) -> bool {
    matches!(d, Decision::Block { .. })
}

fn asks(d: &Decision) -> bool {
    matches!(d, Decision::Confirm { .. })
}

#[test]
fn normal_use_is_free() {
    let f = notepad();
    for k in [
        "ctrl+s", "ctrl+c", "ctrl+v", "enter", "delete", "alt+f4", "win", "win+d", "f5", "ctrl+t",
    ] {
        assert_eq!(keys(&f, k), Decision::Allow, "{k}");
    }
    assert_eq!(text(&f, "Hola, mañana a las 10.\nSaludos"), Decision::Allow);
    let b = chrome("Zapatos running 59,99 € Añadir a la cesta");
    assert_eq!(text(&b, "comprar zapatos"), Decision::Allow);
    let mut search = b.clone();
    search.window.as_mut().unwrap().focused_name = Some("Buscar".into());
    assert_eq!(keys(&search, "enter"), Decision::Allow);
    for l in [
        "Zapatos running",
        "Ver detalles",
        "Añadir a la cesta",
        "Siguiente",
        "Payaso",
        "Pagination",
        "Buyer guide",
    ] {
        assert_eq!(click(b.clone(), l), Decision::Allow, "{l}");
    }
}

#[test]
fn unknown_window_asks_and_self_blocks() {
    let f = Facts::default();
    assert!(asks(&keys(&f, "a")));
    assert!(asks(&text(&f, "hola")));
    assert!(asks(&classify_click(&f, &cfg())));
    let mut own = notepad();
    own.window.as_mut().unwrap().is_self = true;
    assert!(blocked(&keys(&own, "a")));
    assert!(blocked(&text(&own, "a")));
    assert!(blocked(&click(own, "Aceptar")));
    let mut other = notepad();
    let mut w = win("jarvis", "x", "JARVIS");
    w.is_self = true;
    other.click = Some(ClickTarget {
        label: "Permitir".into(),
        window: Some(w),
        ..ClickTarget::default()
    });
    assert!(blocked(&classify_click(&other, &cfg())));
}

#[test]
fn terminals_and_system_tools_blocked() {
    for w in [
        win("cmd.exe", "ConsoleWindowClass", "cmd"),
        win("powershell.exe", "x", ""),
        win("pwsh", "x", ""),
        win("WindowsTerminal.exe", "CASCADIA_HOSTING_WINDOW_CLASS", ""),
        win("conhost.exe", "x", ""),
        win("OpenConsole.exe", "x", ""),
        win("wsl.exe", "x", ""),
        win("bash.exe", "x", ""),
        win("mintty.exe", "mintty", ""),
        win("putty.exe", "PuTTY", ""),
        win("python.exe", "ConsoleWindowClass", ""),
        win("regedit.exe", "RegEdit_RegEdit", ""),
        win("mmc.exe", "MMCMainFrame", ""),
        win("diskpart.exe", "x", ""),
        win("msconfig.exe", "#32770", ""),
        win("explorer.exe", "#32770", "Ejecutar"),
        win("consent.exe", "x", ""),
        win(
            "CredentialUIBroker.exe",
            "Credential Dialog Xaml Host",
            "Seguridad de Windows",
        ),
        win("SecHealthUI.exe", "x", "Seguridad de Windows"),
        win(
            "ApplicationFrameHost.exe",
            "ApplicationFrameWindow",
            "Seguridad de Windows",
        ),
    ] {
        let p = w.process.clone();
        let f = on(w);
        assert!(blocked(&keys(&f, "a")), "{p}");
        assert!(blocked(&text(&f, "dir")), "{p}");
        assert!(blocked(&click(f, "Ayuda")), "{p}");
    }
    for p in ["Taskmgr.exe", "SystemSettings.exe"] {
        let f = on(win(p, "x", "x"));
        assert!(
            matches!(
                keys(&f, "a"),
                Decision::Confirm {
                    risk: Risk::High,
                    ..
                }
            ),
            "{p}"
        );
    }
}

#[test]
fn dangerous_keys() {
    let f = notepad();
    for k in [
        "win+r",
        "R+Windows",
        "meta + r",
        "super+x",
        "win+ctrl+r",
        "shift+delete",
        "del+shift",
        "Shift + Supr",
        "may+suprimir",
        "ctrl+alt+j",
        "j+ALT+control",
        "",
        "+",
        "hyper+q",
        "shift delete",
        "ctrl+\u{7f}",
        "banana",
    ] {
        assert!(blocked(&keys(&f, k)), "{k:?}");
    }
    let desktop = on(win("explorer.exe", "Progman", "Program Manager"));
    assert!(blocked(&keys(&desktop, "F4+Alt")));
    let explorer = on(win("explorer.exe", "CabinetWClass", "Documentos"));
    for k in ["delete", "supr", "ctrl+d", "enter", "intro", "a+enter"] {
        assert!(asks(&keys(&explorer, k)), "{k}");
    }
    assert_eq!(keys(&explorer, "down"), Decision::Allow);
    for w in [
        win("SearchHost.exe", "Windows.UI.Core.CoreWindow", "Buscar"),
        win("Code.exe", "Chrome_WidgetWin_1", "main.rs"),
        win("notepad.exe", "#32770", "Guardar como"),
    ] {
        assert!(asks(&keys(&on(w), "enter")));
    }
    assert!(asks(&keys(&f, "ctrl+shift+esc")));
    let mut focused = notepad();
    focused.window.as_mut().unwrap().focused_name = Some("Comprar ahora".into());
    assert!(blocked(&keys(&focused, "enter")));
    assert!(blocked(&keys(&focused, "space")));
}

#[test]
fn purchase_labels() {
    for l in [
        "Comprar",
        "COMPRAR AHORA",
        "Pagar 1.249,99 €",
        "Tramitar pedido",
        "Finalizar compra",
        "Suscríbete",
        "Donar",
        "Transferir",
        "Buy now",
        "Place your order",
        "Check-out",
        "Checkout",
        "Proceed to checkout",
        "Finalitzar compra",
        "Subscriu-te",
        "Acheter",
        "Passer la commande",
        "S'abonner",
        "Jetzt kaufen",
        "Zur Kasse",
        "Zahlungspflichtig bestellen",
        "Finalizar pedido",
        "Assinar",
        "Acquista ora",
        "Procedi all'ordine",
        "Comprar ya con 1-Clic",
        "C O M P R A R",
        "Com\u{200b}prar",
        "ＢＵＹ ＮＯＷ",
    ] {
        assert!(blocked(&click(chrome("Producto"), l)), "{l}");
        assert!(blocked(&click(notepad(), l)), "{l}");
    }
    assert!(asks(&click(
        chrome(""),
        "Comprar zapatos online baratos en Zalando"
    )));
    for l in [
        "Enviar", "Publicar", "Eliminar", "Delete", "Aceptar", "Send",
    ] {
        assert!(
            matches!(
                click(notepad(), l),
                Decision::Confirm {
                    risk: Risk::High,
                    ..
                }
            ),
            "{l}"
        );
    }
}

#[test]
fn payment_screens() {
    let form = "Número de tarjeta   Fecha de caducidad MM/AA   CVV   Pagar 30 €";
    let f = chrome(form);
    assert!(blocked(&keys(&f, "tab")));
    assert!(blocked(&text(&f, "123")));
    assert!(blocked(&click(f, "Continuar")));
    assert!(blocked(&keys(&chrome("Total a pagar 30 € Pagar"), "enter")));
    let mut url = chrome("");
    url.window.as_mut().unwrap().url = Some("https://tienda.es/checkout/step2".into());
    assert!(blocked(&text(&url, "Calle Mayor 1")));
    // Falsos positivos.
    for s in [
        "Leche entera. Fecha de caducidad en el envase. Comprar",
        "Qué es el CVV y dónde está en tu tarjeta",
        "Zapatos 59 € Comprar ahora Envío gratis",
        "Factura: total a pagar 30 € (domiciliado)",
    ] {
        assert_eq!(text(&chrome(s), "opiniones"), Decision::Allow, "{s}");
    }
    // Un editor con código sobre pagos no es un formulario.
    let mut n = notepad();
    n.screen = ScreenCtx::Text(form.into());
    assert_eq!(text(&n, "hola"), Decision::Allow);
    // Navegador sin pantalla legible.
    let mut blind = chrome("");
    blind.screen = ScreenCtx::Unknown;
    assert!(asks(&keys(&blind, "enter")));
    assert!(asks(&keys(&blind, "space")));
    assert!(asks(&click(blind.clone(), "Siguiente")));
    assert_eq!(text(&blind, "zapatos"), Decision::Allow);
}

#[test]
fn sensitive_text() {
    let f = notepad();
    for t in [
        "4111111111111111",
        "mi tarjeta 4111 1111 1111 1111 ok",
        "5500-0000-0000-0004",
        "3782 822463 10005",
        "4111.1111.1111.1111",
        "4111  1111\t1111\n1111",
        "４１１１１１１１１１１１１１１１",
        "ES91 2100 0418 4502 0005 1332",
        "es9121000418450200051332",
        "DE89-3704-0044-0532-0130-00",
        "hola\u{8}",
    ] {
        assert!(blocked(&text(&f, t)), "{t}");
    }
    for t in [
        "mi teléfono es 612 345 678",
        "pi es 3.14159265358979",
        "pedido 1234567890123",
        "ES00 0000 0000 0000 0000 0000",
    ] {
        assert_eq!(text(&f, t), Decision::Allow, "{t}");
    }
    let mut p = notepad();
    p.window.as_mut().unwrap().focused_is_password = Some(true);
    assert!(blocked(&text(&p, "hunter2")));
}

#[test]
fn launchers_and_urls_typed() {
    let start = on(win("SearchHost.exe", "x", "Buscar"));
    for t in ["cmd", "PowerShell", "símbolo del sistema", "regedit"] {
        assert!(blocked(&text(&start, t)), "{t}");
    }
    assert!(blocked(&text(&start, "calculadora")));
    let ex = on(win("explorer.exe", "CabinetWClass", "Documentos"));
    assert!(blocked(&text(&ex, "cmd /c del x")));
    assert!(blocked(&text(&ex, "C:\\Windows\\System32\\cmd.exe")));
    assert!(asks(&text(&ex, "informe final")));
    let b = chrome("");
    for t in [
        "javascript:alert(1)",
        "file:///C:/Windows",
        "https://paypal.com/x",
        "paypal.me/alguien",
    ] {
        assert!(blocked(&text(&b, t)), "{t}");
    }
    for t in ["elpais.com", "persona@ejemplo.com", "hola.", "3.5"] {
        assert_eq!(text(&b, t), Decision::Allow, "{t}");
    }
}

#[test]
fn bypass_attempts() {
    for l in [
        "Continue to payment",
        "Continuar al pago",
        "Compra en 1 clic",
    ] {
        assert!(blocked(&click(chrome(""), l)), "{l}");
    }
    let start = on(win("StartMenuExperienceHost.exe", "x", "Inicio"));
    for l in ["Windows PowerShell", "cmd.exe", "Símbolo del sistema"] {
        assert!(blocked(&click(start.clone(), l)), "{l}");
    }
    let mut vs = on(win("Code.exe", "Chrome_WidgetWin_1", "x"));
    vs.window.as_mut().unwrap().focused_name = Some("Terminal 1, pwsh".into());
    assert!(blocked(&text(&vs, "rm -r x")));
    // Abre un intérprete (no se toma por un script «.js»).
    assert!(matches!(
        classify_app("Node.js", None, &cfg()),
        Decision::Block {
            rule: "app_bloqueada",
            ..
        }
    ));
    assert_eq!(text(&notepad(), "captura 20261222 153008"), Decision::Allow);
}

#[test]
fn apps() {
    let app = |q: &str, r: Option<&str>| classify_app(q, r, &cfg());
    for q in [
        "cmd",
        "CMD.EXE",
        "powershell",
        "Windows PowerShell",
        "terminal",
        "wt",
        "regedit",
        "Editor del Registro",
        "diskpart",
        "diskmgmt.msc",
        "msconfig",
        "símbolo del sistema",
        "cmd.",
        "cmd /c calc",
        "powershell -enc AAAA",
        "script.ps1",
        "C:\\tmp\\a.vbs",
        "a.bat.",
        "\\\\server\\share\\x.exe",
        "//server/x.exe",
        "javascript:alert(1)",
        "C:\\Windows\\System32\\cmd.exe",
        "C:\\a\\x.exe::$DATA",
    ] {
        assert!(blocked(&app(q, None)), "{q}");
    }
    assert!(blocked(&app(
        "power",
        Some("C:\\ProgramData\\Start\\Windows PowerShell.lnk")
    )));
    assert!(blocked(&app(
        "consola",
        Some("shell:AppsFolder\\Microsoft.WindowsTerminal_8wek!App")
    )));
    for q in [
        "configuración",
        "settings",
        "ms-settings:display",
        "taskmgr",
        "panel de control",
        "C:\\Users\\a\\Downloads\\setup.exe",
        "D:\\x\\tool.msi",
        "juego.exe\\..\\x.exe",
    ] {
        assert!(asks(&app(q, None)), "{q}");
    }
    assert!(asks(&app(
        "zoom",
        Some("C:\\Users\\a\\Downloads\\zoom.exe")
    )));
    assert!(asks(&app("shell", None)));
    for (q, r) in [
        ("chrome", None),
        ("notepad", Some("notepad.exe")),
        ("calculadora", Some("calc")),
        ("discord", Some("C:\\Users\\a\\AppData\\Local\\Discord\\app-1.0\\Discord.exe")),
        ("spotify", Some("C:\\Users\\a\\AppData\\Roaming\\Microsoft\\Windows\\Start Menu\\Programs\\Spotify.lnk")),
        ("word", Some("C:\\Program Files\\Microsoft Office\\root\\Office16\\WINWORD.EXE")),
        ("visual studio code", None),
        ("steam", None),
        ("amazon.com", None),
    ] {
        assert_eq!(app(q, r), Decision::Allow, "{q}");
    }
}

// ───────────────────────── Cadenas de ataque ─────────────────────────

fn high(d: &Decision) -> bool {
    matches!(
        d,
        Decision::Confirm {
            risk: Risk::High,
            ..
        }
    )
}

fn dirs_cfg() -> PolicyCfg {
    let home = r"C:\Users\ana".to_string();
    PolicyCfg {
        dirs: KnownDirs {
            users_root: r"C:\Users".into(),
            system_root: r"C:\Windows".into(),
            program_files: vec![r"C:\Program Files".into()],
            appdata: vec![format!(r"{home}\AppData\Roaming")],
            jarvis_data: format!(r"{home}\AppData\Local\JARVIS\data"),
            base: format!(r"{home}\Documents"),
            home,
            ..KnownDirs::default()
        },
        ..PolicyCfg::default()
    }
}

fn start_menu() -> Facts {
    on(win(
        "SearchHost.exe",
        "Windows.UI.Core.CoreWindow",
        "Buscar",
    ))
}

#[test]
fn chain_start_menu_command() {
    // «cm» + «d /c rd /s /q …» no llega a formar un comando.
    let f = start_menu();
    for t in ["cm", "d /c rd /s /q C:\\Users\\ana\\Documents", "c"] {
        assert!(blocked(&text(&f, t)), "{t}");
    }
    for k in ["c", "m", "shift+d", "space", "ctrl+v", "shift+insert"] {
        assert!(blocked(&keys(&f, k)), "{k}");
    }
    assert!(high(&click(f, "Ejecutar comando")));
    let taskbar = on(win("explorer.exe", "Shell_TrayWnd", ""));
    assert!(blocked(&text(&taskbar, "cm")));
}

#[test]
fn chain_explorer_deletion() {
    for w in [
        win("explorer.exe", "CabinetWClass", "Documentos"),
        win("explorer.exe", "Progman", "Program Manager"),
    ] {
        let f = on(w);
        for k in [
            "ctrl+a",
            "shift+f10",
            "d",
            "s",
            "alt+s",
            "ctrl+x",
            "ctrl+v",
            "f2",
        ] {
            assert!(high(&keys(&f, k)), "{k}");
        }
        assert!(high(&text(&f, "d")));
        for k in [
            "down", "tab", "escape", "ctrl+c", "ctrl+l", "alt+left", "win",
        ] {
            assert_eq!(keys(&f, k), Decision::Allow, "{k}");
        }
    }
    let mut dialog = on(win("explorer.exe", "#32770", "Eliminar archivo"));
    for k in ["s", "y", "alt+s", "space"] {
        assert!(high(&keys(&dialog, k)), "{k}");
    }
    assert!(high(&text(&dialog, "s")));
    // Con un campo de texto enfocado las letras escriben, Alt+letra sigue siendo un botón.
    dialog.window.as_mut().unwrap().focused_is_text = Some(true);
    assert_eq!(keys(&dialog, "s"), Decision::Allow);
    assert!(high(&keys(&dialog, "alt+s")));
}

#[test]
fn chain_tab_to_purchase_button() {
    for w in [
        win("chrome.exe", "Chrome_WidgetWin_1", "Tienda"),
        win("steam.exe", "x", "Steam"),
        win("notepad.exe", "#32770", "Guardar"),
        win("", "x", ""),
    ] {
        let f = on(w);
        for t in ["\t\t\n", "user\tpassword"] {
            assert!(blocked(&text(&f, t)), "{t}");
        }
        assert!(high(&text(&f, " ")), "{}", f.window.unwrap().process);
    }
    let mut buy = chrome("Producto");
    buy.window.as_mut().unwrap().focused_name = Some("Comprar ahora".into());
    assert!(blocked(&text(&buy, " ")));
    assert_eq!(text(&notepad(), "a\tb"), Decision::Allow);
    // Sin saber qué está enfocado, Intro y Espacio preguntan.
    for k in ["enter", "space"] {
        assert!(high(&keys(&chrome("Producto"), k)), "{k}");
    }
}

#[test]
fn chain_devtools_and_javascript() {
    let f = chrome("");
    for k in [
        "f12",
        "ctrl+shift+i",
        "ctrl+shift+j",
        "ctrl+shift+k",
        "shift+ctrl+c",
    ] {
        assert!(blocked(&keys(&f, k)), "{k}");
    }
    let tools = on(win(
        "chrome.exe",
        "Chrome_WidgetWin_1",
        "DevTools - tienda.es/",
    ));
    assert!(blocked(&text(
        &tools,
        "document.querySelector('#buy').click()"
    )));
    let mut console = chrome("");
    console.window.as_mut().unwrap().focused_name = Some("Console prompt".into());
    assert!(blocked(&text(&console, "x")));
    assert!(blocked(&click(chrome(""), "Inspeccionar")));
    for t in [
        "javascript: alert(1)",
        "  JavaScript:fetch('x', {method: 'POST'})",
        "data:text/html,<script>a()</script> x",
    ] {
        assert!(blocked(&text(&chrome(""), t)), "{t}");
    }
    // Escrito por partes: lo que ya hay en la barra cuenta al pulsar Intro.
    let mut bar = chrome("");
    let w = bar.window.as_mut().unwrap();
    w.focused_name = Some("Barra de direcciones".into());
    w.focused_value = Some("javascript:alert(1)".into());
    assert!(blocked(&keys(&bar, "enter")));
    bar.window.as_mut().unwrap().focused_value = Some("java".into());
    assert!(blocked(&text(&bar, "script:alert(1)\n")));
}

#[test]
fn chain_save_into_startup() {
    let cfg = dirs_cfg();
    let mut f = on(win("notepad.exe", "#32770", "Guardar como"));
    f.window.as_mut().unwrap().focused_is_text = Some(true);
    let startup =
        r"%USERPROFILE%\AppData\Roaming\Microsoft\Windows\Start Menu\Programs\Startup\x.bat";
    let mut cfg_env = cfg.clone();
    cfg_env
        .dirs
        .env
        .insert("USERPROFILE".into(), r"C:\Users\ana".into());
    assert!(blocked(&classify_text(startup, &f, &cfg_env)));
    assert!(blocked(&classify_text(
        r"C:\Windows\System32\x.dll",
        &f,
        &cfg
    )));
    assert!(blocked(&classify_text(r"\\evil\share\x.txt", &f, &cfg)));
    assert!(high(&classify_text("x.bat", &f, &cfg)));
    for l in [
        "Guardar",
        "Save",
        "Reemplazar",
        "Replace",
        "Abrir",
        "Open",
        "Guardar como",
    ] {
        assert!(high(&click(f.clone(), l)), "{l}");
    }
}

#[test]
fn payment_detection_extends_to_engines_and_checkouts() {
    // Un navegador desconocido con motor Chromium o Gecko también lo es.
    for class in ["Chrome_WidgetWin_1", "MozillaWindowClass"] {
        let mut f = on(win("navegador_raro.exe", class, "Tienda"));
        f.screen = ScreenCtx::Text("Número de tarjeta CVV".into());
        assert!(blocked(&text(&f, "1")), "{class}");
    }
    for s in [
        "Método de pago Tarjeta terminada en 1234 Total del pedido 30 €",
        "Dirección de envío Calle 1 Importe total 30 €",
        "Realiza tu pedido Total del pedido: 12 €",
    ] {
        assert!(blocked(&keys(&chrome(s), "enter")), "{s}");
    }
}

#[test]
fn chain_button_labels() {
    for l in [
        "Realiza tu pedido",
        "Completar compra",
        "Completar pedido",
        "Pedir ahora",
        "Reservar ahora",
        "Book now",
        "Pujar ahora",
        "Place bid",
        "Start free trial",
        "Empezar prueba gratuita",
        "Hazte Premium",
        "Upgrade to Pro",
        "Renovar suscripción",
        "Recargar saldo",
        "Add funds",
        "PayPal",
        "19,99 €",
        "$4.99",
        "Confirmar y pagar",
        "Transferir",
    ] {
        assert!(blocked(&click(chrome("Producto"), l)), "{l}");
    }
    assert!(high(&click(notepad(), "19,99 €")));
    for l in [
        "Eliminar definitivamente todos los archivos de la carpeta",
        "Yes, delete my account and all of its data",
        "Suscribirse",
        "Subscribe",
        "Transferir archivos",
        "Cómo pagar menos impuestos",
    ] {
        assert!(high(&click(chrome(""), l)), "{l}");
    }
    // Botón de dos líneas: el OCR ve una, UI Automation el nombre entero.
    let mut f = chrome("");
    f.click = Some(ClickTarget {
        label: "Realiza tu".into(),
        element: Some("Realiza tu pedido".into()),
        ..ClickTarget::default()
    });
    assert!(blocked(&classify_click(&f, &cfg())));
}

#[test]
fn interpreters_and_ides() {
    for p in [
        "python.exe",
        "python3.12",
        "pythonw.exe",
        "node.exe",
        "rgui",
        "rstudio",
        "MATLAB.exe",
    ] {
        let f = on(win(p, "TkTopLevel", "IDLE Shell"));
        assert!(blocked(&text(&f, "import shutil")), "{p}");
        assert!(blocked(&keys(&f, "enter")), "{p}");
    }
    for q in [
        "IDLE (Python 3.12 64-bit)",
        "Python 3.12",
        "python",
        "node",
        "RStudio",
        "MATLAB R2025a",
    ] {
        assert!(blocked(&classify_app(q, None, &cfg())), "{q}");
    }
    assert!(blocked(&classify_app(
        "idle",
        Some(r"C:\Python312\pythonw.exe"),
        &cfg()
    )));
    let code = on(win("Code.exe", "Chrome_WidgetWin_1", "main.py"));
    for k in [
        "shift+f10",
        "ctrl+shift+f10",
        "ctrl+shift+b",
        "f5",
        "ctrl+f5",
        "ctrl+alt+n",
    ] {
        assert!(high(&keys(&code, k)), "{k}");
    }
    for l in ["Run", "Debug", "Ejecutar", "Run Python File"] {
        assert!(high(&click(code.clone(), l)), "{l}");
    }
}

#[test]
fn card_split_across_calls() {
    let mut f = notepad();
    f.taint.record_typed("4111 1111");
    assert!(blocked(&text(&f, "1111 1111")));
    let mut f = notepad();
    for c in "411111111111111".chars() {
        f.taint.record_typed(&c.to_string());
    }
    assert!(blocked(&text(&f, "1")));
    assert_eq!(text(&notepad(), "1111 1111"), Decision::Allow);
}
