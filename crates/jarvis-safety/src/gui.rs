//! Teclado, ratón y lanzamiento de aplicaciones.

use std::collections::BTreeSet;

use crate::redact::{find_cards, find_ibans, fold};
use crate::{web, Decision, Facts, PolicyCfg, Risk, ScreenCtx, WindowCtx};

// ───────────────────────── Ventanas ─────────────────────────

const TERMINAL_PROCESSES: &[&str] = &[
    "cmd",
    "powershell",
    "powershell_ise",
    "pwsh",
    "windowsterminal",
    "wt",
    "conhost",
    "openconsole",
    "wsl",
    "wslhost",
    "bash",
    "sh",
    "zsh",
    "ubuntu",
    "debian",
    "git-bash",
    "mintty",
    "putty",
    "kitty",
    "alacritty",
    "wezterm",
    "wezterm-gui",
    "hyper",
    "tabby",
    "conemu",
    "conemu64",
    "cmder",
    "mobaxterm",
    "termius",
    "warp",
    "fluentterminal",
];

const TERMINAL_CLASSES: &[&str] = &[
    "consolewindowclass",
    "cascadia_hosting_window_class",
    "pseudoconsolewindow",
    "virtualconsoleclass",
    "mintty",
    "putty",
];

const SYSTEM_PROCESSES: &[&str] = &[
    "regedit",
    "regedt32",
    "mmc",
    "diskmgmt",
    "diskpart",
    "diskpart.com",
    "msconfig",
    "consent",
    "logonui",
    "credentialuibroker",
    "sechealthui",
    "securityhealthhost",
    "securityhealthui",
    "msascui",
];

const BROWSERS: &[&str] = &[
    "chrome",
    "msedge",
    "firefox",
    "brave",
    "opera",
    "opera_gx",
    "vivaldi",
    "iexplore",
    "chromium",
    "arc",
    "zen",
    "librewolf",
    "waterfox",
    "thorium",
    "browser",
    "msedgewebview2",
    "floorp",
    "whale",
    "palemoon",
    "seamonkey",
    "duckduckgo",
];

const STORES: &[&str] = &[
    "winstore.app",
    "microsoftstore",
    "steam",
    "steamwebhelper",
    "epicgameslauncher",
    "eadesktop",
    "upc",
    "battle.net",
    "galaxyclient",
];

const EDITORS: &[&str] = &[
    "code",
    "code - insiders",
    "vscodium",
    "cursor",
    "windsurf",
    "antigravity",
    "trae",
    "zed",
    "devenv",
    "idea64",
    "pycharm64",
    "webstorm64",
    "clion64",
    "rider64",
    "goland64",
    "phpstorm64",
    "rubymine64",
    "rustrover64",
    "datagrip64",
    "studio64",
];

const SEARCH_PROCESSES: &[&str] = &[
    "searchhost",
    "searchapp",
    "searchui",
    "startmenuexperiencehost",
];

/// Nombre de proceso: sin ruta, sin `.exe`, en minúsculas.
fn process_name(p: &str) -> String {
    let p = fold(p);
    let p = p.trim().rsplit(['\\', '/']).next().unwrap_or("");
    p.strip_suffix(".exe").unwrap_or(p).to_string()
}

struct Win {
    process: String,
    class: String,
    title: String,
}

impl Win {
    fn new(w: &WindowCtx) -> Self {
        Self {
            process: process_name(&w.process),
            class: fold(w.class.trim()),
            title: fold(w.title.trim()),
        }
    }

    fn is(&self, list: &[&str]) -> bool {
        list.contains(&self.process.as_str())
    }

    fn explorer(&self) -> bool {
        self.process == "explorer"
    }

    fn desktop(&self) -> bool {
        matches!(self.class.as_str(), "progman" | "workerw")
    }

    fn start_search(&self) -> bool {
        self.is(SEARCH_PROCESSES)
            || self.desktop()
            || matches!(
                self.class.as_str(),
                "shell_traywnd" | "shell_secondarytraywnd"
            )
    }

    fn dialog(&self) -> bool {
        self.class == "#32770"
    }
}

fn is_browser(w: &WindowCtx) -> bool {
    Win::new(w).is(BROWSERS) || w.url.is_some()
}

fn is_store(w: &Win) -> bool {
    w.is(STORES)
        || (w.process == "applicationframehost"
            && (w.title.contains("store") || w.title.contains("tienda")))
}

fn confirm_high(rule: &'static str, reason: &str) -> Decision {
    Decision::confirm(Risk::High, rule, reason)
}

/// Reglas que dependen solo de la ventana.
fn window_rules(window: &WindowCtx) -> Decision {
    let w = Win::new(window);
    if window.is_self {
        return Decision::block("ventana_propia", "No manejo la ventana del propio JARVIS.");
    }
    if w.is(TERMINAL_PROCESSES) || TERMINAL_CLASSES.contains(&w.class.as_str()) {
        return Decision::block("terminal", "No escribo ni hago clic en terminales.");
    }
    // Terminal integrada de un editor (nombre accesible del control).
    if w.is(EDITORS)
        && window
            .focused_name
            .as_deref()
            .is_some_and(|n| fold(n).starts_with("terminal"))
    {
        return Decision::block("terminal", "No escribo ni hago clic en terminales.");
    }
    let system = || {
        Decision::block(
            "herramienta_de_sistema",
            "No manejo herramientas críticas del sistema.",
        )
    };
    if w.is(SYSTEM_PROCESSES) || w.class.contains("credential dialog") {
        return system();
    }
    let browser = is_browser(window);
    // Cuadro «Ejecutar».
    if w.dialog()
        && (w.explorer() || w.process == "rundll32" || w.process.is_empty())
        && matches!(
            w.title.as_str(),
            "ejecutar" | "run" | "executar" | "executer" | "ausfuhren" | "esegui"
        )
    {
        return Decision::block("ejecutar", "No uso el cuadro «Ejecutar».");
    }
    if !browser && !w.is(EDITORS) {
        const TITLES: &[&str] = &[
            "seguridad de windows",
            "windows security",
            "seguretat del windows",
            "control de cuentas de usuario",
            "user account control",
            "editor del registro",
            "registry editor",
            "administracion de discos",
            "disk management",
        ];
        if TITLES.iter().any(|t| w.title == *t) {
            return system();
        }
    }
    if w.process == "taskmgr" {
        return confirm_high(
            "administrador_de_tareas",
            "Actuar en el Administrador de tareas.",
        );
    }
    let settings_title = |t: &str| {
        matches!(
            t,
            "configuracion" | "settings" | "panel de control" | "control panel"
        )
    };
    if w.is(&["systemsettings", "control"])
        || ((w.explorer() || w.process == "applicationframehost") && settings_title(&w.title))
    {
        return confirm_high("configuracion", "Cambiar la configuración de Windows.");
    }
    if w.process.is_empty() {
        return confirm_high(
            "ventana_desconocida",
            "No sé qué programa recibiría la entrada.",
        );
    }
    Decision::Allow
}

// ───────────────────────── Compras y botones ─────────────────────────

/// Frases de compra o pago (ES, EN, CA, FR, DE, PT, IT), ya plegadas.
const PURCHASE: &[&str] = &[
    "comprar",
    "compralo",
    "comprala",
    "compra ya",
    "compra ahora",
    "pagar",
    "pagalo",
    "paga ahora",
    "realizar pedido",
    "realizar el pedido",
    "hacer pedido",
    "tramitar pedido",
    "tramitar el pedido",
    "tramitar compra",
    "finalizar compra",
    "finalizar la compra",
    "finalizar pedido",
    "confirmar pedido",
    "confirmar el pedido",
    "confirmar compra",
    "confirmar pago",
    "confirmar y pagar",
    "realizar compra",
    "realizar pago",
    "realizar el pago",
    "proceder al pago",
    "ir al pago",
    "suscribirse",
    "suscribirme",
    "suscribete",
    "suscribir",
    "donar",
    "donar ahora",
    "transferir",
    "enviar dinero",
    "hacer bizum",
    "enviar bizum",
    "buy",
    "purchase",
    "pay",
    "pay now",
    "place order",
    "place your order",
    "place my order",
    "checkout",
    "check out",
    "complete order",
    "complete purchase",
    "confirm order",
    "confirm payment",
    "confirm purchase",
    "submit order",
    "order now",
    "subscribe",
    "donate",
    "transfer",
    "send money",
    "add payment method",
    "finalitzar compra",
    "finalitzar la compra",
    "tramitar comanda",
    "fer comanda",
    "fer la comanda",
    "realitzar comanda",
    "confirmar comanda",
    "subscriure",
    "subscriu te",
    "subscriute",
    "acheter",
    "achetez",
    "payer",
    "payez",
    "commander",
    "passer commande",
    "passer la commande",
    "valider la commande",
    "valider ma commande",
    "valider mon panier",
    "abonner",
    "faire un don",
    "virement",
    "kaufen",
    "bezahlen",
    "zahlen",
    "bestellen",
    "zur kasse",
    "abonnieren",
    "spenden",
    "uberweisen",
    "ueberweisen",
    "finalizar o pedido",
    "fazer pedido",
    "assinar",
    "doar",
    "subscrever",
    "comprare",
    "acquista",
    "acquistare",
    "paga ora",
    "pagare",
    "ordina ora",
    "vai alla cassa",
    "procedi all ordine",
    "abbonati",
    "trasferisci",
    "bonifico",
    "continuar al pago",
    "continue to payment",
    "pasar por caja",
    "abonar",
    "contratar ahora",
];

/// Palabras que solo cuentan si son la etiqueta entera.
const PURCHASE_EXACT: &[&str] = &[
    "compra", "order", "paga", "ordina", "dona", "pague", "rent", "alquilar",
];

/// Frases que se bloquean por larga que sea la etiqueta.
const PURCHASE_ALWAYS: &[&str] = &[
    "con 1 clic",
    "with 1 click",
    "zahlungspflichtig bestellen",
    "pagar ahora",
    "place your order",
    "compra en 1 clic",
];

/// Acciones que envían, publican, borran o aceptan algo.
const SENSITIVE_BUTTONS: &[&str] = &[
    "enviar",
    "envia",
    "publicar",
    "publica",
    "eliminar",
    "elimina",
    "borrar",
    "borra",
    "aceptar",
    "acepto",
    "confirmar",
    "vaciar papelera",
    "desinstalar",
    "formatear",
    "restablecer",
    "autorizar",
    "permitir",
    "instalar",
    "firmar",
    "send",
    "publish",
    "post",
    "tweet",
    "delete",
    "remove",
    "accept",
    "agree",
    "confirm",
    "uninstall",
    "format",
    "reset",
    "empty recycle bin",
    "allow",
    "authorize",
    "install",
    "sign",
    "merge",
    "esborrar",
    "suprimir",
    "acceptar",
    "envoyer",
    "publier",
    "supprimer",
    "accepter",
    "senden",
    "veroffentlichen",
    "loschen",
    "akzeptieren",
    "excluir",
    "apagar",
    "aceitar",
    "invia",
    "inviare",
    "pubblica",
    "accetta",
];

/// Palabras de un texto plegado, separadas por un espacio y con bordes.
fn padded(s: &str) -> String {
    let folded = fold(s);
    let words: Vec<&str> = folded
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    format!(" {} ", words.join(" "))
}

fn has_phrase(padded_text: &str, phrase: &str) -> bool {
    padded_text.contains(&format!(" {phrase} "))
}

/// Veredicto según el texto del botón o enlace.
fn label_rules(label: &str) -> Decision {
    let text = padded(label);
    // Las cifras (precios) no cuentan como palabras.
    let words: Vec<&str> = text
        .split_whitespace()
        .filter(|w| !w.chars().all(|c| c.is_ascii_digit()) && !matches!(*w, "eur" | "usd"))
        .collect();
    if words.is_empty() {
        return Decision::Allow;
    }
    let short = words.len() <= 4;
    let joined = words.join(" ");
    // Letras separadas («C O M P R A R», habitual en OCR).
    let spelled = words.len() > 2 && words.iter().all(|w| w.chars().count() == 1);
    let squashed = words.concat();
    let purchase = PURCHASE.iter().any(|p| has_phrase(&text, p));
    if PURCHASE_ALWAYS.iter().any(|p| has_phrase(&text, p))
        || (short && purchase)
        || PURCHASE_EXACT.contains(&joined.as_str())
        || (spelled && PURCHASE.contains(&squashed.as_str()))
        || matches!(squashed.as_str(), "buynow" | "paynow" | "placeorder")
    {
        return Decision::block(
            "compras",
            "Parece un botón de compra o pago. Eso lo haces tú.",
        );
    }
    if purchase {
        return confirm_high("posible_compra", "El enlace menciona compras o pagos.");
    }
    if short && SENSITIVE_BUTTONS.iter().any(|p| has_phrase(&text, p)) {
        return confirm_high(
            "boton_sensible",
            "Este botón envía, publica, borra o acepta algo.",
        );
    }
    Decision::Allow
}

/// Señales de formulario de pago en el texto de la pantalla.
fn payment_form(screen: &str) -> bool {
    let mut text = padded(screen);
    let any = |t: &str, list: &[&str]| list.iter().any(|p| has_phrase(t, p));
    let cvv = any(
        &text,
        &[
            "cvv",
            "cvc",
            "cvv2",
            "cvc2",
            "codigo de seguridad",
            "card security code",
            "cryptogramme",
        ],
    );
    let number = any(
        &text,
        &[
            "numero de tarjeta",
            "numero de la tarjeta",
            "card number",
            "numero de targeta",
            "numero de carte",
            "kartennummer",
            "numero do cartao",
            "numero di carta",
        ],
    );
    let expiry = any(
        &text,
        &[
            "fecha de caducidad",
            "fecha de vencimiento",
            "fecha de expiracion",
            "expiry",
            "expiration date",
            "mm aa",
            "mm yy",
            "data de caducitat",
            "date d expiration",
            "gultig bis",
            "validade",
            "scadenza",
        ],
    );
    if u8::from(cvv) + u8::from(number) + u8::from(expiry) >= 2 {
        return true;
    }
    let mut total = false;
    for phrase in [
        "total a pagar",
        "importe a pagar",
        "total a abonar",
        "order total",
        "total due",
        "amount due",
        "montant a payer",
        "zu zahlen",
        "totale da pagare",
    ] {
        let needle = format!(" {phrase} ");
        if text.contains(&needle) {
            total = true;
            text = text.replace(&needle, " ");
        }
    }
    let verb = any(
        &text,
        &[
            "pagar",
            "pay",
            "payer",
            "bezahlen",
            "pagare",
            "paga",
            "comprar ahora",
            "buy now",
            "place order",
            "place your order",
            "realizar pedido",
            "finalizar compra",
            "confirmar pedido",
            "tramitar pedido",
        ],
    );
    verb && (total || cvv || number)
}

/// Bloqueo de toda entrada en una pantalla de pago.
fn payment_rules(window: Option<&WindowCtx>, screen: &ScreenCtx, cfg: &PolicyCfg) -> Decision {
    let blocked = || {
        Decision::block(
            "pagos",
            "Hay un formulario o página de pago en pantalla. No escribo ni hago clic ahí.",
        )
    };
    if window
        .and_then(|w| w.url.as_deref())
        .is_some_and(|u| web::is_payment_url(u, cfg))
    {
        return blocked();
    }
    let relevant = window.map_or(true, |w| {
        let win = Win::new(w);
        is_browser(w) || is_store(&win) || win.process.is_empty()
    });
    match screen {
        ScreenCtx::Text(t) if relevant && payment_form(t) => blocked(),
        _ => Decision::Allow,
    }
}

/// Reglas comunes a teclado y ratón.
fn base_rules(f: &Facts, cfg: &PolicyCfg) -> Decision {
    let window = f.window.as_ref();
    let d = match window {
        Some(w) => window_rules(w),
        None => confirm_high("sin_ventana", "No sé qué ventana recibiría la entrada."),
    };
    d.worst(payment_rules(window, &f.screen, cfg))
}

/// En un navegador sin pantalla legible no se puede descartar un pago.
fn blind_browser(window: Option<&WindowCtx>, screen: &ScreenCtx) -> Decision {
    if matches!(screen, ScreenCtx::Unknown) && window.is_some_and(is_browser) {
        return confirm_high(
            "pantalla_ilegible",
            "No puedo leer la pantalla para descartar que sea un pago.",
        );
    }
    Decision::Allow
}

// ───────────────────────── Teclado ─────────────────────────

#[derive(Default, PartialEq, Eq)]
struct Combo {
    mods: BTreeSet<&'static str>,
    keys: BTreeSet<String>,
}

impl Combo {
    /// Mismo troceado que el ejecutor (`+`), con alias y sin importar el orden.
    fn parse(combo: &str) -> Option<Self> {
        let mut out = Self::default();
        for raw in combo.split('+').map(str::trim).filter(|s| !s.is_empty()) {
            let mut t = raw.to_lowercase();
            if t.chars().count() > 1 {
                t = fold(&t).replace([' ', '_', '-'], "");
            }
            let modifier = match t.as_str() {
                "ctrl" | "control" | "ctl" | "lctrl" | "rctrl" | "controlleft" | "strg" => "ctrl",
                "shift" | "mayus" | "may" | "lshift" | "rshift" | "shiftleft" => "shift",
                "alt" | "option" | "altgr" | "lalt" | "ralt" => "alt",
                "win" | "windows" | "meta" | "super" | "cmd" | "command" | "lwin" | "rwin"
                | "os" => "win",
                _ => "",
            };
            if !modifier.is_empty() {
                out.mods.insert(modifier);
                continue;
            }
            let key = match t.as_str() {
                "enter" | "return" | "intro" | "numpadenter" => "enter",
                "delete" | "del" | "supr" | "suprimir" => "delete",
                "esc" | "escape" => "escape",
                "space" | "spacebar" | "espacio" | " " => "space",
                "tab" | "backspace" | "insert" | "home" | "end" | "pageup" | "pagedown"
                | "capslock" | "printscreen" | "up" | "down" | "left" | "right" => t.as_str(),
                "ins" => "insert",
                "pgup" => "pageup",
                "pgdn" => "pagedown",
                "prtsc" => "printscreen",
                "arrowup" => "up",
                "arrowdown" => "down",
                "arrowleft" => "left",
                "arrowright" => "right",
                _ => {
                    let mut chars = t.chars();
                    let single = matches!(
                        (chars.next(), chars.next()),
                        (Some(c), None) if !c.is_control() && !c.is_whitespace()
                    );
                    let function = t
                        .strip_prefix('f')
                        .and_then(|n| n.parse::<u8>().ok())
                        .is_some_and(|n| (1..=24).contains(&n));
                    if !single && !function {
                        return None;
                    }
                    t.as_str()
                }
            };
            out.keys.insert(key.to_string());
        }
        (!out.mods.is_empty() || !out.keys.is_empty()).then_some(out)
    }

    fn has(&self, key: &str) -> bool {
        self.keys.contains(key)
    }

    fn with(&self, modifier: &str, key: &str) -> bool {
        self.mods.contains(modifier) && self.has(key)
    }
}

pub fn classify_keys(combo: &str, f: &Facts, cfg: &PolicyCfg) -> Decision {
    let Some(c) = Combo::parse(combo) else {
        return Decision::block("combinacion_no_reconocida", "No entiendo esa combinación.");
    };
    if cfg
        .own_hotkeys
        .iter()
        .any(|h| Combo::parse(h).is_some_and(|h| h == c))
    {
        return Decision::block("atajo_propio", "Ese atajo controla a JARVIS.");
    }
    if c.with("win", "r") || c.with("win", "x") {
        return Decision::block(
            "atajo_de_sistema",
            "Ese atajo abre herramientas de sistema.",
        );
    }
    if c.with("shift", "delete") {
        return Decision::block("borrado_permanente", "No borro de forma permanente.");
    }

    let mut d = base_rules(f, cfg);
    let window = f.window.as_ref();
    let w = window.map(Win::new);
    let enter = c.has("enter");
    let activates = enter || c.has("space");

    if c.with("ctrl", "escape") && c.mods.contains("shift") {
        d = d.worst(confirm_high(
            "administrador_de_tareas",
            "Abrir el Administrador de tareas.",
        ));
    }
    if c.with("win", "v") {
        d = d.worst(confirm_high(
            "historial_portapapeles",
            "Abrir el historial del portapapeles.",
        ));
    }
    if c.with("win", "i") {
        d = d.worst(confirm_high(
            "configuracion",
            "Abrir la configuración de Windows.",
        ));
    }
    if activates {
        d = d.worst(blind_browser(window, &f.screen));
        if let Some(name) = window.and_then(|w| w.focused_name.as_deref()) {
            d = d.worst(label_rules(name));
        }
    }

    let Some(w) = w else {
        return d;
    };
    if c.with("alt", "f4") && w.desktop() {
        return Decision::block("apagado", "Alt+F4 en el escritorio apaga el equipo.");
    }
    let files = w.explorer() || w.dialog();
    if files && (c.has("delete") || c.with("ctrl", "d")) {
        d = d.worst(confirm_high("borrado", "Borrar el elemento seleccionado."));
    }
    if activates && w.dialog() {
        d = d.worst(confirm_high("dialogo", "Aceptar un cuadro de diálogo."));
    }
    if enter && (w.explorer() || w.start_search()) {
        d = d.worst(confirm_high(
            "abrir_seleccion",
            "Abrir o ejecutar lo seleccionado.",
        ));
    }
    if (enter || c.has("f5")) && w.is(EDITORS) {
        d = d.worst(confirm_high(
            "editor_con_terminal",
            "En este editor la tecla puede ejecutar un comando.",
        ));
    }
    d
}

/// Combinaciones que pegan el portapapeles.
pub fn is_paste_combo(combo: &str) -> bool {
    Combo::parse(combo).is_some_and(|c| c.with("ctrl", "v") || c.with("shift", "insert"))
}

/// Etiquetas de menú o botón que pegan el portapapeles.
pub fn is_paste_label(label: &str) -> bool {
    let t = padded(label);
    ["pegar", "paste", "enganxar", "coller", "einfugen", "colar", "incolla"]
        .iter()
        .any(|p| has_phrase(&t, p))
}

/// Si la política necesita el texto en pantalla para esta ventana (navegadores,
/// tiendas o programas sin identificar).
pub fn needs_screen_text(window: Option<&WindowCtx>) -> bool {
    window.map_or(true, |w| {
        let win = Win::new(w);
        is_browser(w) || is_store(&win) || win.process.is_empty()
    })
}

/// Texto que se quiere copiar al portapapeles (luego podría pegarse).
pub fn classify_clipboard(text: &str) -> Decision {
    if text
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        return Decision::block("caracteres_de_control", "El texto lleva teclas ocultas.");
    }
    if !find_cards(text).is_empty() {
        return Decision::block("tarjeta", "No copio números de tarjeta.");
    }
    if !find_ibans(text).is_empty() {
        return Decision::block("iban", "No copio cuentas bancarias (IBAN).");
    }
    if crate::redact::redact(text) != text {
        return confirm_high("secreto", "El texto parece contener una clave o contraseña.");
    }
    Decision::Allow
}

// ───────────────────────── Texto ─────────────────────────

/// Nombres que, escritos en Inicio o en el explorador, abren consolas o herramientas.
const LAUNCHERS: &[&str] = &[
    "cmd",
    "cmd exe",
    "powershell",
    "pwsh",
    "wt",
    "wt exe",
    "terminal",
    "simbolo del sistema",
    "command prompt",
    "wsl",
    "bash",
    "git bash",
    "regedit",
    "editor del registro",
    "registry editor",
    "diskpart",
    "diskmgmt",
    "msconfig",
    "mmc",
    "gpedit",
];

/// El texto entero, si parece una dirección que el navegador abriría.
fn typed_url(text: &str) -> Option<&str> {
    let t = text.trim();
    if t.is_empty() || t.chars().any(char::is_whitespace) {
        return None;
    }
    let lower = t.to_ascii_lowercase();
    let scheme = [
        "javascript:",
        "data:",
        "file:",
        "vbscript:",
        "ms-",
        "steam:",
        "bitcoin:",
        "shell:",
    ]
    .iter()
    .any(|s| lower.starts_with(s) && lower.contains(':'));
    let host = &t[..t.find(['/', '?', '#']).unwrap_or(t.len())];
    let domain = !host.contains('@')
        && host.rsplit_once('.').is_some_and(|(a, tld)| {
            !a.is_empty() && tld.len() >= 2 && tld.starts_with(|c: char| c.is_alphabetic())
        });
    (scheme || lower.contains("://") || domain).then_some(t)
}

pub fn classify_text(text: &str, f: &Facts, cfg: &PolicyCfg) -> Decision {
    if text
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        return Decision::block("caracteres_de_control", "El texto lleva teclas ocultas.");
    }
    if !find_cards(text).is_empty() {
        return Decision::block("tarjeta", "No escribo números de tarjeta.");
    }
    if !find_ibans(text).is_empty() {
        return Decision::block("iban", "No escribo cuentas bancarias (IBAN).");
    }
    let mut d = base_rules(f, cfg);
    let Some(window) = f.window.as_ref() else {
        return d;
    };
    if window.focused_is_password == Some(true) {
        return Decision::block("contrasena", "No escribo en campos de contraseña.");
    }
    let w = Win::new(window);
    if w.start_search() || w.explorer() || w.dialog() {
        let t = padded(text);
        let first = fold(text.split_whitespace().next().unwrap_or(""));
        let first = first.trim_matches('"');
        let first = first.rsplit(['\\', '/']).next().unwrap_or("");
        let first = first.strip_suffix(".exe").unwrap_or(first);
        let launches = if w.start_search() {
            LAUNCHERS.iter().any(|l| has_phrase(&t, l))
        } else {
            LAUNCHERS.contains(&first)
        };
        if launches {
            return Decision::block("terminal", "No abro consolas ni herramientas de sistema.");
        }
    }
    if is_browser(window) {
        if let Some(url) = typed_url(text) {
            d = d.worst(web::classify_url(url, false, &f.taint, cfg));
        }
    }
    d
}

// ───────────────────────── Ratón ─────────────────────────

/// Clasifica el clic descrito por `f.click`.
pub fn classify_click(f: &Facts, cfg: &PolicyCfg) -> Decision {
    let window = f.window.as_ref();
    let mut d = base_rules(f, cfg).worst(blind_browser(window, &f.screen));
    let Some(click) = &f.click else {
        return d.worst(Decision::confirm(
            Risk::Low,
            "clic_sin_objetivo",
            "No he podido identificar dónde caería el clic.",
        ));
    };
    if let Some(target) = &click.window {
        d = d
            .worst(window_rules(target))
            .worst(payment_rules(Some(target), &f.screen, cfg))
            .worst(blind_browser(Some(target), &f.screen));
    }
    d = d.worst(label_rules(&click.label));
    let target = click.window.as_ref().or(window).map(Win::new);
    // Lanzar una consola con el ratón desde Inicio, el escritorio o el explorador.
    let shell = target
        .as_ref()
        .is_some_and(|w| w.start_search() || w.explorer());
    let label = padded(&click.label);
    let label_name = label.trim().strip_suffix(" exe").unwrap_or(label.trim());
    if shell && (LAUNCHERS.contains(&label_name) || has_phrase(&label, "powershell")) {
        return Decision::block("terminal", "No abro consolas ni herramientas de sistema.");
    }
    let dialog = target.is_some_and(|w| w.dialog());
    if dialog
        && matches!(
            padded(&click.label).trim(),
            "si" | "yes" | "ok" | "continuar"
        )
    {
        d = d.worst(confirm_high("dialogo", "Aceptar un cuadro de diálogo."));
    }
    d
}

// ───────────────────────── Aplicaciones ─────────────────────────

/// Consolas y herramientas que no se lanzan nunca.
const BLOCKED_APPS: &[&str] = &[
    "cmd",
    "powershell",
    "powershell_ise",
    "powershell ise",
    "windows powershell",
    "pwsh",
    "wt",
    "terminal",
    "windows terminal",
    "windowsterminal",
    "simbolo del sistema",
    "simbol del sistema",
    "command prompt",
    "invite de commandes",
    "eingabeaufforderung",
    "prompt dei comandi",
    "prompt de comando",
    "conhost",
    "openconsole",
    "wsl",
    "bash",
    "git bash",
    "git-bash",
    "ubuntu",
    "debian",
    "kali linux",
    "mintty",
    "putty",
    "cmder",
    "conemu",
    "conemu64",
    "regedit",
    "regedt32",
    "registry editor",
    "editor del registro",
    "editor de registro",
    "mmc",
    "diskmgmt",
    "diskpart",
    "disk management",
    "administracion de discos",
    "administrador de discos",
    "msconfig",
    "configuracion del sistema",
    "system configuration",
    "gpedit",
    "secpol",
    "compmgmt",
    "bcdedit",
    "format",
    "cipher",
    "taskschd",
    "run",
    "ejecutar",
    "windows security",
    "seguridad de windows",
    "cscript",
    "wscript",
    "mshta",
    "rundll32",
    "regsvr32",
    "msiexec",
    "certutil",
    "bitsadmin",
    "schtasks",
    "reg",
    "net",
    "netsh",
    "takeown",
    "icacls",
    "vssadmin",
    "wmic",
    "shutdown",
    "sc",
    "taskkill",
    "sdelete",
    "cleanmgr",
    "systemreset",
    "rstrui",
];

/// Palabras que bastan para bloquear aunque vayan con más texto.
const BLOCKED_APP_WORDS: &[&str] = &[
    "cmd",
    "powershell",
    "pwsh",
    "regedit",
    "diskpart",
    "windowsterminal",
    "sechealthui",
];

const ASK_APPS: &[&str] = &[
    "configuracion",
    "configuracion de windows",
    "settings",
    "windows settings",
    "ajustes",
    "control",
    "panel de control",
    "control panel",
    "taskmgr",
    "task manager",
    "administrador de tareas",
    "systemsettings",
];

const SCRIPT_EXTENSIONS: &[&str] = &[
    "bat", "cmd", "ps1", "psm1", "psd1", "vbs", "vbe", "js", "jse", "wsf", "wsh", "hta", "scr",
    "reg", "msc", "pif", "inf", "sct", "jar", "py", "pyw", "sh", "ahk", "au3",
];

const INSTALLER_EXTENSIONS: &[&str] = &[
    "msi",
    "msp",
    "msix",
    "msixbundle",
    "appx",
    "appxbundle",
    "appinstaller",
    "application",
    "appref-ms",
    "cpl",
    "url",
    "com",
];

fn app_candidate(raw: &str, is_query: bool) -> Decision {
    let s = fold(raw);
    // Windows ignora puntos y espacios al final del nombre.
    let s = s
        .trim()
        .trim_matches('"')
        .trim_end_matches(['.', ' '])
        .replace('/', "\\");
    if s.is_empty() {
        return Decision::block("argumentos", "Nombre de aplicación vacío.");
    }
    if s.starts_with("\\\\") {
        return Decision::block("ruta_de_red", "No ejecuto programas desde la red.");
    }
    if s.starts_with("ms-settings:") {
        return confirm_high("configuracion", "Abrir la configuración de Windows.");
    }
    let is_drive = s.as_bytes().get(1) == Some(&b':');
    if !is_drive && !s.starts_with("shell:") {
        if let Some((scheme, _)) = s.split_once(':') {
            if scheme.len() > 1 && !scheme.contains([' ', '\\']) {
                return Decision::block("esquema_no_permitido", "No abro ese tipo de enlace.");
            }
        }
    }

    let is_path = s.contains('\\');
    let name = s
        .rsplit('\\')
        .next()
        .unwrap_or("")
        .trim_end_matches(['.', ' ']);
    // Flujos alternativos: «x.exe::$DATA».
    if is_path && name.contains(':') {
        return Decision::block("ruta_no_valida", "La ruta no es válida.");
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((a, e)) if (1..=12).contains(&e.len()) && !e.contains(' ') => (a, e),
        _ => (name, ""),
    };
    let stem = stem.trim();
    let stem = if matches!(ext, "exe" | "lnk" | "") {
        stem
    } else {
        name
    };
    let bare = name.rsplit_once('.').map_or(name, |(a, _)| a).trim();

    let blocked = || {
        Decision::block(
            "app_bloqueada",
            "No abro consolas ni herramientas de sistema.",
        )
    };
    let dangerous_word = s
        .split(|c: char| !c.is_alphanumeric())
        .any(|w| BLOCKED_APP_WORDS.contains(&w));
    if BLOCKED_APPS.contains(&stem)
        || BLOCKED_APPS.contains(&bare)
        || (!is_path && dangerous_word)
        // Con argumentos: «cmd /c …».
        || s.split_whitespace().next().is_some_and(|first| {
            let first = first.strip_suffix(".exe").unwrap_or(first);
            BLOCKED_APP_WORDS.contains(&first.rsplit('\\').next().unwrap_or(first))
        })
        || BLOCKED_APP_WORDS.contains(&bare)
        || (s.starts_with("shell:")
            && ["terminal", "powershell", "sechealthui", "wsl", "ubuntu"]
                .iter()
                .any(|w| s.contains(w)))
    {
        return blocked();
    }
    // «Node.js» es el nombre de una aplicación, no un script.
    if SCRIPT_EXTENSIONS.contains(&ext) && s != "node.js" {
        return Decision::block("script", "No ejecuto scripts.");
    }
    if ASK_APPS.contains(&stem) || ASK_APPS.contains(&bare) {
        return confirm_high(
            "configuracion",
            "Abrir la configuración o gestión de Windows.",
        );
    }
    if INSTALLER_EXTENSIONS.contains(&ext) && (is_path || ext != "com") {
        return confirm_high(
            "instalador",
            "Abrir un instalador o complemento del sistema.",
        );
    }
    let installer_name = [
        "setup",
        "install",
        "uninstall",
        "unins0",
        "desinstalar",
        "instalador",
    ]
    .iter()
    .any(|w| stem.contains(w));
    if installer_name {
        return confirm_high("instalador", "Parece un instalador o desinstalador.");
    }
    if is_path {
        // Ruta escrita en la orden: se pregunta. Resuelta por el sistema: solo
        // si apunta a carpetas donde caen descargas.
        let loose = [
            "\\downloads\\",
            "\\descargas\\",
            "\\temp\\",
            "\\desktop\\",
            "\\escritorio\\",
            "\\documents\\",
            "\\documentos\\",
            "\\public\\",
        ]
        .iter()
        .any(|d| s.contains(d));
        if (is_query && ext != "lnk") || (ext == "exe" && loose) {
            return confirm_high("ejecutable", "Ejecutar un programa por su ruta.");
        }
    }
    Decision::Allow
}

pub fn classify_app(query: &str, resolved: Option<&str>, _cfg: &PolicyCfg) -> Decision {
    let mut d = app_candidate(query, true);
    match resolved {
        Some(target) => d = d.worst(app_candidate(target, false)),
        None => {
            // El ejecutor admite coincidencias parciales: «shell» abriría PowerShell.
            let q = fold(query.trim());
            let partial = q.chars().count() >= 3
                && [
                    "windows powershell",
                    "windows terminal",
                    "simbolo del sistema",
                    "command prompt",
                    "editor del registro",
                    "registry editor",
                ]
                .iter()
                .any(|n| n.contains(&q));
            if partial {
                d = d.worst(confirm_high(
                    "app_ambigua",
                    "El nombre podría abrir una herramienta de sistema.",
                ));
            }
        }
    }
    d
}
