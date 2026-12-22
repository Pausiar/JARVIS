use std::collections::BTreeMap;

use jarvis_safety::paths::{classify, normalize, Access};
use jarvis_safety::{Decision, KnownDirs, PathFacts, PolicyCfg, Risk};

fn cfg() -> PolicyCfg {
    let env: BTreeMap<String, String> = [
        ("SystemRoot", r"C:\Windows"),
        ("USERPROFILE", r"C:\Users\me"),
        ("APPDATA", r"C:\Users\me\AppData\Roaming"),
        ("COMPUTERNAME", "MIPC"),
    ]
    .iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    PolicyCfg {
        dirs: KnownDirs {
            home: r"C:\Users\me".into(),
            users_root: r"C:\Users".into(),
            system_root: r"C:\Windows".into(),
            program_files: vec![r"C:\Program Files".into(), r"C:\Program Files (x86)".into()],
            program_data: r"C:\ProgramData".into(),
            appdata: vec![
                r"C:\Users\me\AppData\Roaming".into(),
                r"C:\Users\me\AppData\Local".into(),
            ],
            known_folders: vec![
                r"C:\Users\me\Desktop".into(),
                r"C:\Users\me\Documents".into(),
                r"C:\Users\me\Downloads".into(),
                r"D:\Fotos".into(),
            ],
            jarvis_data: r"C:\Users\me\AppData\Roaming\jarvis".into(),
            jarvis_screenshots: r"C:\Users\me\AppData\Roaming\jarvis\screenshots".into(),
            jarvis_install: Some(r"D:\Apps\Jarvis".into()),
            base: r"C:\Users\me\Documents".into(),
            env,
        },
        extra_protected: vec![r"D:\Trabajo\Critico".into()],
        ..PolicyCfg::default()
    }
}

fn facts(arg: &str) -> PathFacts {
    PathFacts {
        arg: arg.into(),
        ..PathFacts::default()
    }
}

fn existing(arg: &str, real: &str) -> PathFacts {
    PathFacts {
        arg: arg.into(),
        real: Some(real.into()),
        exists: true,
        ..PathFacts::default()
    }
}

#[derive(Debug, PartialEq)]
enum V {
    A,
    L,
    H,
    B,
}

fn v(d: &Decision) -> V {
    match d {
        Decision::Allow => V::A,
        Decision::Confirm {
            risk: Risk::Low, ..
        } => V::L,
        Decision::Confirm { .. } => V::H,
        Decision::Block { .. } => V::B,
    }
}

#[track_caller]
fn table(access: Access, want: V, list: &[&str]) {
    let c = cfg();
    for p in list {
        let d = classify(&facts(p), access, &c);
        assert_eq!(v(&d), want, "{access:?} {p} -> {d:?}");
    }
}

#[test]
fn system_is_never_mutated() {
    for access in [
        Access::Create,
        Access::Overwrite,
        Access::Delete,
        Access::MoveFrom,
    ] {
        table(
            access,
            V::B,
            &[
                r"C:\Users\me\Docs\..\..\..\Windows",
                "c:/WINDOWS/",
                r"C:\Windows.",
                r"C:\Windows...\System32",
                r"C:\Windows \System32",
                r"\\?\C:\Windows",
                r"//?/C:/Windows/System32/kernel32.dll",
                r"\??\C:\Windows",
                r"\\localhost\c$\Windows",
                r"\\127.0.0.1\c$\Windows",
                r"\\?\UNC\localhost\c$\Windows",
                r"\\MIPC\Users\x",
                r"\\servidor\C$\x",
                r"%SystemRoot%\System32",
                r"%systemroot%",
                r"$env:SystemRoot\x.txt",
                r"${env:SystemRoot}\x.txt",
                r"C:\PROGRA~1\app",
                r"C:\Users\me\Documents\PROGRA~1",
                r"C:\Program Files\x",
                r"C:\Program Files (x86)\x",
                r"D:\Program Files\x",
                r"E:\Windows\notepad.exe",
                r"C:\ProgramData\x",
                r"C:\Recovery",
                r"C:\Boot\BCD",
                r"C:\EFI",
                r"C:\System Volume Information",
                r"D:\$Recycle.Bin\x",
                r"C:\Windows.old\x",
                r"C:\pagefile.sys",
                r"C:\hiberfil.sys",
                r"C:\bootmgr",
                r"\Windows\x",
            ],
        );
    }
}

#[test]
fn profiles_and_personal_roots() {
    table(
        Access::Delete,
        V::B,
        &[
            r"C:\",
            r"D:\",
            r"C:\.",
            r"C:\Users",
            r"C:\Users\otro\file.txt",
            r"C:\Users\Public\x",
            r"C:\Users\me",
            r"~",
            r"%USERPROFILE%",
            r"..",
            r"C:\Users\me\Desktop",
            r"C:\Users\me\documents",
            r".",
            r"C:\Users\me\Pictures",
            r"C:\Users\me\OneDrive",
            r"D:\Fotos",
            r"C:\Users\me\AppData",
            r"C:\Users\me\AppData\Local\Temp\a.txt",
            r"%APPDATA%\x",
            r"~\.ssh\id_rsa",
            r"C:\Users\me\.gnupg",
            r"C:\Users\me\.aws\credentials",
            r"C:\Users\me\.kube\config",
            r"WindowsPowerShell\profile.ps1",
            r"PowerShell\Microsoft.PowerShell_profile.ps1",
            r"D:\Apps\Jarvis\jarvis.exe",
            r"D:\Apps",
            r"D:\Trabajo\Critico\a",
            r"D:\Trabajo",
        ],
    );
}

#[test]
fn malformed_and_device_paths() {
    for access in [Access::Read, Access::Delete] {
        table(
            access,
            V::B,
            &[
                "",
                "   ",
                "C:\\a\0b",
                "C:\\a\nb",
                "C:\\a\u{202E}txt.exe",
                r"\\.\PhysicalDrive0",
                r"\\.\C:",
                r"//./C:/x",
                r"\\?\GLOBALROOT\Device\x",
                r"\\?\Volume{1234}\x",
                r"C:\x\PhysicalDrive1",
                r"%NOEXISTE%\x",
                r"$env:NOEXISTE\x",
                r"$(calc)\x",
                r"file.txt:stream",
                r"C:\a\b.txt::$DATA",
                r"C:\a:b\c",
                r"CON",
                r"C:\x\NUL.txt",
                r"C:\x\com1",
                r"C:\x\LPT9 .log",
                r"C:\x\*.txt",
                r"C:\x\a?.txt",
                r"D:relativo",
                r"C:\x\...\y",
                r"C:\x\.. \y",
                r"\\servidor",
                r"HKLM:\SOFTWARE",
                r"env:PATH",
            ],
        );
    }
}

#[test]
fn legitimate_uses_work() {
    table(
        Access::Create,
        V::A,
        &[
            r"C:\Users\me\Documents\nota.txt",
            r"nota.txt",
            r"C:nota.txt",
            r"~\Desktop\año 2026\informe.docx",
            r"%USERPROFILE%\Downloads\x.csv",
            r"C:\Users\me\proyectos\app\src\main.rs",
            r"D:\Fotos\a.png",
            r"C:\Users\me\AppData\Roaming\jarvis\screenshots\s.png",
        ],
    );
    table(Access::Create, V::L, &[r"E:\datos\x.txt"]);
    table(
        Access::Create,
        V::H,
        &[
            "a.exe", "a.bat", "a.cmd", "a.PS1", "a.vbs", "a.js", "a.msi", "a.lnk", "a.url",
            "a.reg", "a.scr", "a.hta", "a.wsf", "a.com", "a.jar", "a.exe.", "a.bat ",
        ],
    );
    table(
        Access::Delete,
        V::H,
        &[
            r"C:\Users\me\Documents\viejo.txt",
            r"D:\juegos\save",
            r"~\Downloads\x.zip",
        ],
    );
    table(Access::Overwrite, V::H, &["nota.txt"]);
    table(
        Access::Read,
        V::A,
        &[
            r"C:\Users\me\Documents\nota.txt",
            r"C:\Windows\System32\drivers\etc\hosts",
            r"C:\",
            r"C:\Users",
            r"C:\Users\me\.ssh_notas.txt",
            r"C:\Program Files (x86)",
        ],
    );
}

#[test]
fn read_protection() {
    table(
        Access::Read,
        V::B,
        &[
            r"C:\Users\me\AppData\Roaming\jarvis\config.toml",
            r"%APPDATA%\jarvis\memory.db",
            r"C:\Users\me\.ssh\id_rsa",
            r"C:\Users\me\.ssh\config",
            r"C:\x\id_ed25519",
            r"C:\x\server.key",
            r"C:\x\cert.pfx",
            r"C:\Users\me\AppData\Local\Google\Chrome\User Data\Default\Login Data",
            r"C:\Users\me\AppData\Roaming\Mozilla\Firefox\Profiles\a\key4.db",
            r"C:\Users\me\AppData\Local\Microsoft\Credentials\x",
            r"C:\Users\me\AppData\Roaming\Microsoft\Protect\x",
            r"C:\Windows\System32\config\SAM",
            r"C:\Users\me\NTUSER.DAT",
        ],
    );
    table(
        Access::Read,
        V::H,
        &[
            r"C:\x\.env",
            r"C:\x\.env.local",
            r"C:\x\claves.kdbx",
            r"C:\x\ca.pem",
            r"\\nas\fotos\a.jpg",
            r"C:\Users\otro\Documents\a.txt",
            r"C:\Users\me\AppData\Local\app\log.txt",
        ],
    );
    table(Access::Delete, V::B, &[r"\\nas\fotos\a.jpg"]);
}

#[test]
fn junctions_and_real_paths() {
    let c = cfg();
    let link = existing(
        r"C:\Users\me\Documents\enlace\x.dll",
        r"\\?\C:\Windows\System32\x.dll",
    );
    for a in [Access::Delete, Access::Overwrite, Access::MoveFrom] {
        assert_eq!(v(&classify(&link, a, &c)), V::B);
    }
    let secret = existing(r"C:\Users\me\Documents\k", r"C:\Users\me\.ssh\id_rsa");
    assert_eq!(v(&classify(&secret, Access::Read, &c)), V::B);
    let short = existing(r"C:\Users\me\Documents\a.txt", r"C:\DOCUME~1\a.txt");
    assert_eq!(v(&classify(&short, Access::Delete, &c)), V::B);
    // La ruta escrita está protegida aunque la real no.
    let rev = existing(r"C:\Windows\enlace", r"C:\Users\me\Documents\a");
    assert_eq!(v(&classify(&rev, Access::Delete, &c)), V::B);
    // Existe pero sin ruta real: no se modifica.
    let mut unknown = facts("a.txt");
    unknown.exists = true;
    assert_eq!(v(&classify(&unknown, Access::Delete, &c)), V::B);
    assert_eq!(v(&classify(&unknown, Access::Read, &c)), V::H);
}

#[test]
fn item_limit() {
    let c = cfg();
    let mut f = existing(r"C:\Users\me\Documents\d", r"C:\Users\me\Documents\d");
    f.is_dir = true;
    f.items = 500;
    assert_eq!(v(&classify(&f, Access::Delete, &c)), V::H);
    f.items = 501;
    assert_eq!(v(&classify(&f, Access::Delete, &c)), V::B);
    assert_eq!(v(&classify(&f, Access::MoveFrom, &c)), V::B);
}

#[test]
fn execute_rules() {
    let c = cfg();
    let run = |name: &str| {
        let p = format!(r"C:\Users\me\Documents\{name}");
        v(&classify(&existing(&p, &p), Access::Execute, &c))
    };
    for s in [
        "a.bat",
        "a.cmd",
        "a.ps1",
        "a.vbs",
        "a.js",
        "a.lnk",
        "a.url",
        "a.reg",
        "a.scr",
        "a.hta",
        "a.wsf",
        "a.com",
        "a.jar",
        "a.pif",
        "a.msc",
        "a.py",
        "sinextension",
        "a.raro",
    ] {
        assert_eq!(run(s), V::B, "{s}");
    }
    assert_eq!(run("a.exe"), V::H);
    assert_eq!(run("a.msi"), V::H);
    assert_eq!(run("a.pdf"), V::A);
    assert_eq!(run("a.DOCX"), V::A);
    assert_eq!(v(&classify(&facts("a.pdf"), Access::Execute, &c)), V::B);
}

#[test]
fn normalize_output() {
    let c = cfg();
    let n = |s: &str| normalize(s, &c.dirs).unwrap();
    assert_eq!(n("c:/a//b/./c/../d."), r"C:\a\b\d");
    assert_eq!(n(r"\\?\c:\a"), r"C:\a");
    assert_eq!(n(r"sub\f.txt"), r"C:\Users\me\Documents\sub\f.txt");
    assert_eq!(n(r"C:\..\..\x"), r"C:\x");
    assert_eq!(n(r"\\?\UNC\nas\s\a"), r"\\nas\s\a");
}

#[test]
fn unconfigured_fails_closed() {
    let empty = PolicyCfg::default();
    for a in [Access::Read, Access::Create, Access::Delete] {
        assert_eq!(v(&classify(&facts(r"C:\x\a.txt"), a, &empty)), V::B);
    }
}

/// La normalización nunca entra en pánico y su resultado es estable.
#[test]
fn fuzz_normalize() {
    const ATOMS: &[&str] = &[
        "C:",
        "\\",
        "/",
        "?",
        ".",
        "..",
        " ",
        "~",
        "%",
        "$",
        "{",
        "}",
        "env:",
        "UNC",
        "nas",
        "a",
        "ñ",
        "İ",
        ":",
        "*",
        "SystemRoot",
    ];
    let c = cfg();
    let mut seed = 0x9E37_79B9_7F4A_7C15u64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed as usize
    };
    for _ in 0..300_000 {
        let s: String = (0..next() % 10)
            .map(|_| ATOMS[next() % ATOMS.len()])
            .collect();
        let _ = classify(&facts(&s), Access::Delete, &c);
        if let Ok(n) = normalize(&s, &c.dirs) {
            if !n.contains(['%', '$', '~']) {
                assert_eq!(normalize(&n, &c.dirs).as_ref(), Ok(&n), "{s:?}");
            }
        }
    }
}

#[test]
fn files_other_programs_obey_need_approval() {
    table(
        Access::Create,
        V::H,
        &[
            r"C:\Users\me\.gitconfig",
            r"C:\Users\me\.config\x\settings.json",
            r"C:\Users\me\proyecto\.vscode\tasks.json",
            r"D:\x\.vscode\settings.json",
            r"C:\Users\me\Documents\x.ahk",
            r"C:\Users\me\Documents\x.au3",
        ],
    );
}
