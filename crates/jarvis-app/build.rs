//! Incrusta el icono y los metadatos de versión en `jarvis.exe` (Windows).

fn main() {
    println!("cargo:rerun-if-changed=assets/jarvis.ico");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let version = std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "1.0.0".into());

    let mut res = winresource::WindowsResource::new();
    res.set_icon("assets/jarvis.ico");
    res.set("ProductName", "J.A.R.V.I.S.");
    res.set(
        "FileDescription",
        "J.A.R.V.I.S. — Just A Rather Very Intelligent System",
    );
    res.set("CompanyName", "JARVIS contributors");
    res.set("LegalCopyright", "MIT License");
    res.set("OriginalFilename", "jarvis.exe");
    res.set("FileVersion", &version);
    res.set("ProductVersion", &version);
    if let Err(e) = res.compile() {
        panic!("No se pudieron incrustar los recursos de Windows: {e}");
    }
}
