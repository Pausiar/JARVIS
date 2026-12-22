use jarvis_safety::paths::Access;
use jarvis_safety::shell::{classify_command, parse};
use jarvis_safety::{Decision, KnownDirs, PathFacts, PolicyCfg, Risk};

fn cfg() -> PolicyCfg {
    PolicyCfg {
        dirs: KnownDirs {
            home: r"C:\Users\me".into(),
            users_root: r"C:\Users".into(),
            system_root: r"C:\Windows".into(),
            program_files: vec![r"C:\Program Files".into()],
            program_data: r"C:\ProgramData".into(),
            appdata: vec![r"C:\Users\me\AppData\Roaming".into()],
            known_folders: vec![r"C:\Users\me\Documents".into()],
            jarvis_data: r"C:\Users\me\AppData\Roaming\jarvis".into(),
            base: r"C:\Users\me\Documents".into(),
            ..KnownDirs::default()
        },
        ..PolicyCfg::default()
    }
}

#[derive(Debug, PartialEq)]
enum V {
    A,
    H,
    B,
}

fn v(d: &Decision) -> V {
    match d {
        Decision::Allow => V::A,
        Decision::Confirm {
            risk: Risk::High, ..
        } => V::H,
        Decision::Confirm { .. } => panic!("riesgo bajo inesperado"),
        Decision::Block { .. } => V::B,
    }
}

/// Hechos simulados: existen las carpetas conocidas y lo que acaba en `.txt`
/// (salvo los destinos `nuevo*`).
fn facts(p: &str) -> PathFacts {
    let dir = p.ends_with("Documents") || p.ends_with("carpeta") || p == r"C:\Users\me";
    let exists = dir || (p.ends_with(".txt") && !p.contains("nuevo"));
    let real = if p.contains(':') {
        p.to_string()
    } else {
        format!(r"C:\Users\me\Documents\{p}")
    };
    PathFacts {
        arg: p.to_string(),
        real: exists.then_some(real),
        exists,
        is_dir: dir,
        items: 1,
    }
}

fn run(cmd: &str) -> Decision {
    match parse(cmd) {
        Ok(c) => {
            let f: Vec<_> = c.paths().iter().map(|(p, _)| facts(p)).collect();
            classify_command(&c, &f, &cfg())
        }
        Err(d) => d,
    }
}

#[track_caller]
fn table(want: V, list: &[&str]) {
    for c in list {
        let d = run(c);
        assert_eq!(v(&d), want, "{c} -> {d:?}");
    }
}

#[test]
fn injection_is_rejected_at_parse() {
    for c in [
        "",
        "   ",
        "Get-Date; Remove-Item x",
        "Get-Date & calc",
        "Get-Date && calc",
        "Get-Date || calc",
        "Get-Date\nRemove-Item x",
        "Get-Date\rcalc",
        "Get-Date `\ncalc",
        "Get-Content $env:USERPROFILE",
        "Get-Content '$(calc)'",
        "Get-Content \"$(calc)\"",
        "Get-ChildItem (calc)",
        "Get-ChildItem | Select-Object {calc}",
        "Get-ChildItem | Sort-Object -Property @{e='x'}",
        "Get-Content @args",
        "[System.IO.File]::Delete('x')",
        "Get-Date > x.txt",
        "Get-Date >> x.txt",
        "Get-Content < x",
        "Get-Date --% /c calc",
        "Get-Content \u{2018}a\u{2019}",
        "Get-Content 'a\u{2019}; calc'",
        "Get-Content \u{201C}a\u{201D}",
        "Get-ChildItem \u{2013}Recurse",
        "Get-Content\u{00A0}a.txt",
        "Get-Content a.txt # x",
        "iex 'calc'",
        "Invoke-Expression 'calc'",
        "powershell -EncodedCommand AAAA",
        "pwsh -c calc",
        "cmd /c del x",
        "Start-Process calc",
        "Remove-Item a.txt",
        "rm a.txt",
        "del a.txt",
        "ri a.txt",
        "ls",
        "cat a.txt",
        "gci",
        "reg delete HKLM",
        "format C:",
        "shutdown /s",
        "Set-Content a.txt x",
        "Out-File a.txt",
        "ForEach-Object Delete",
        "% Delete",
        "? Name",
        ". .\\a.ps1",
        ".\\a.ps1",
        "a.exe",
        "'Get-Date'",
        "Microsoft.PowerShell.Management\\Remove-Item x",
        "Get-Date |",
        "| Get-Date",
        "Get-Date | | Out-String",
    ] {
        assert!(parse(c).is_err(), "{c}");
    }
}

#[test]
fn parameters_are_strict() {
    for c in [
        "Get-ChildItem -Rec",
        "Get-ChildItem -r",
        "Get-ChildItem -Path:C:\\x",
        "Get-ChildItem -Recurse:$false",
        "Get-ChildItem -Exclude a",
        "Get-ChildItem -Path a -Path b",
        "Get-ChildItem -Path a -LiteralPath b",
        "Get-ChildItem a,b",
        "Get-ChildItem -Path 'a','b'",
        "Get-Content a.txt -Wait",
        "Get-Content a.txt -Stream x",
        "Get-Content a.txt -OutVariable x",
        "Get-Process -ComputerName x",
        "Get-Date -Set x",
        "Get-Content",
        "Get-Content -Path",
        "Get-Content -TotalCount abc a.txt",
        "Test-Connection 'a b'",
        "Get-Content 'a'b",
        "Get-Content a'b'",
        "Get-Content 'a",
        "Get-Content a b",
        "Get-ChildItem | Get-Content",
        "Get-Content a.txt | Copy-Item -Destination b",
        "Get-ChildItem | Move-Item -Destination b",
        "Get-Process | Stop-Process",
        "Get-Date -Verbose",
        "New-Item a.txt -Force",
        "Copy-Item a b -Force",
        "Move-Item a b -Force",
        "New-Item x -ItemType SymbolicLink -Value y",
        "New-Item x -ItemType Junction -Value y",
        "New-Item x -ItemType HardLink -Value y",
        "New-Item x -Name ..\\y",
        "Rename-Item a.txt ..\\b.txt",
        "Rename-Item a.txt 'x/b.txt'",
        "Rename-Item a.txt ..",
        "Compress-Archive a b",
        "Expand-Archive a.zip",
        r"Copy-Item D:\x\AppData\. C:\Users\me -Recurse",
        r"Copy-Item D:\x\ C:\y",
        r"Move-Item x\.. C:\y",
    ] {
        assert!(parse(c).is_err(), "{c}");
    }
}

#[test]
fn providers_wildcards_and_variables() {
    for c in [
        "Get-ChildItem HKLM:\\SOFTWARE",
        "Get-ChildItem Registry::HKEY_LOCAL_MACHINE",
        "Get-ChildItem env:",
        "Get-Content env:PATH",
        "Get-Content function:prompt",
        "Get-ChildItem cert:\\",
        "Get-Content %APPDATA%\\jarvis\\config.toml",
        "Get-Content C:\\Users\\me\\.ss?\\id_rsa",
        "Get-Content *",
        "Copy-Item * C:\\x",
        "Move-Item 'C:\\x\\*' C:\\y",
        "Get-Content a.txt:stream",
        "Get-Content C:a.txt",
        "Get-Content \\\\.\\PhysicalDrive0",
        "Get-Content CON",
        "Get-Content ' C:\\x'",
    ] {
        table(V::B, &[c]);
    }
}

#[test]
fn protected_paths() {
    table(
        V::B,
        &[
            r"Get-Content C:\Users\me\.ssh\id_rsa",
            r"Get-Content '~\.ssh\id_rsa'",
            r"Get-Content '..\AppData\Roaming\jarvis\config.toml'",
            r"Get-ChildItem C:\Users\me\AppData\Roaming\jarvis",
            r"Get-Content \\localhost\c$\Windows\win.ini",
            r"New-Item C:\Windows\a.txt",
            r"New-Item -Path C:\Windows -Name a.txt",
            r"New-Item 'C:\Program Files\a'",
            r"Copy-Item a.txt C:\Windows\System32\a.dll",
            r"Copy-Item C:\Users\me\.ssh\id_rsa nuevo.txt",
            r"Copy-Item C:\Users\me nuevo -Recurse",
            r"Copy-Item C:\ nuevo -Recurse",
            r"Copy-Item C:\Windows\System32 nuevo -Recurse",
            r"Copy-Item C:\ProgramData nuevo -Recurse",
            r"Copy-Item C:\Users\me\AppData\Roaming nuevo -Recurse",
            r"Compress-Archive C:\Users\me nuevo.zip",
            r"Move-Item C:\Windows\a nuevo",
            r"Move-Item C:\Users\me\Documents D:\x",
            r"Move-Item a.txt C:\Users\me\AppData\Roaming\a.bat",
            r"Move-Item C:\x\id_rsa nuevo.txt",
            r"Rename-Item C:\Windows\System32 old",
            r"Rename-Item C:\Users\me\x.txt AppData",
            r"Copy-Item C:\x\AppData C:\Users\me",
            r"Expand-Archive a.zip C:\Windows",
            r"Expand-Archive a.zip C:\Users\me",
            r"Expand-Archive a.zip C:\Users\me\Documents",
            r"Expand-Archive a.zip ~",
            r"Compress-Archive a.txt C:\Windows\a.zip",
        ],
    );
    table(
        V::B,
        &[
            "Stop-Process -Name lsass",
            "Stop-Process -Name LSASS.EXE",
            "Stop-Process -Name explorer",
            "Stop-Process -Name svchost",
            "Stop-Process -Name jarvis",
            "Stop-Process -Name 'note*'",
            "Stop-Process -Id 4",
            "Stop-Process notepad",
        ],
    );
}

#[test]
fn legitimate_reads() {
    table(
        V::A,
        &[
            "Get-ChildItem",
            "get-childitem -recurse -force",
            r"Get-ChildItem C:\Users\me\Documents -Filter *.pdf",
            r"Get-ChildItem 'C:\Program Files' -Directory",
            "Get-ChildItem | Sort-Object Length -Descending | Select-Object -First 5 Name,Length",
            "Get-ChildItem | Measure-Object -Property Length -Sum",
            "Get-Item a.txt",
            "Get-Content a.txt -Tail 20",
            "Get-Content -LiteralPath \"a.txt\" -Raw",
            "Get-Process | Sort-Object CPU -Descending | Format-Table -AutoSize",
            "Get-Process chrome",
            "Get-Service -Name wuauserv | Format-List",
            "Get-Date -Format 'yyyy-MM-dd HH:mm'",
            "Get-ComputerInfo | Out-String",
            "Get-Volume C",
            "Get-NetIPAddress -AddressFamily IPv4",
            "Test-Path 'año ñandú.txt'",
            "Test-Connection google.com -Count 2 -Quiet",
        ],
    );
    table(V::H, &[r"Get-Content C:\x\.env", r"Test-Path \\nas\fotos"]);
}

#[test]
fn legitimate_mutations_confirm_high() {
    table(
        V::H,
        &[
            "New-Item nuevo.txt",
            "New-Item -Path carpeta -Name nuevo.md -ItemType File -Value 'hola, mundo'",
            "New-Item nuevo_dir -ItemType Directory",
            "Copy-Item a.txt nuevo.txt",
            "Copy-Item a.txt carpeta",
            r"Copy-Item a.txt C:\Users\me\Documents",
            "Move-Item a.txt carpeta",
            "Rename-Item a.txt b.txt",
            "Compress-Archive carpeta nuevo.zip",
            "Expand-Archive a.zip nuevo_dir",
            "Stop-Process -Name notepad",
        ],
    );
}

#[test]
fn render_is_canonical_and_stable() {
    for (input, want) in [
        ("get-childitem c:\\x", "Get-ChildItem -Path 'c:\\x'"),
        (
            "Copy-Item -LiteralPath a.txt 'b c.txt'",
            "Copy-Item -LiteralPath 'a.txt' -Destination 'b c.txt'",
        ),
        ("Get-Content \"it's.txt\"", "Get-Content -Path 'it''s.txt'"),
        ("Get-Content 'a|b'", "Get-Content -Path 'a|b'"),
        ("Get-Content '-Raw'", "Get-Content -Path '-Raw'"),
        (
            "Get-ChildItem|Select-Object Name, Length",
            "Get-ChildItem | Select-Object -Property 'Name','Length'",
        ),
        (
            "New-Item x -Value ''' | calc'",
            "New-Item -Value ''' | calc' -Path 'x'",
        ),
    ] {
        let a = parse(input).unwrap();
        assert_eq!(a.render(), want);
        let b = parse(&a.render()).unwrap();
        assert_eq!(b.render(), a.render(), "{input}");
        assert_eq!(b.paths(), a.paths(), "{input}");
    }
}

#[test]
fn paths_order_and_missing_facts() {
    let c = parse("Move-Item -Destination b.txt -Path a.txt").unwrap();
    assert_eq!(
        c.paths(),
        vec![
            ("a.txt".to_string(), Access::MoveFrom),
            ("b.txt".to_string(), Access::Create)
        ]
    );
    assert_eq!(v(&classify_command(&c, &[], &cfg())), V::B);
    assert_eq!(v(&classify_command(&c, &[facts("a.txt")], &cfg())), V::B);
    // La ruta comprobada es la del comando aunque los hechos digan otra cosa.
    let c = parse(r"New-Item C:\Windows\x").unwrap();
    assert_eq!(v(&classify_command(&c, &[facts("nuevo")], &cfg())), V::B);
}

/// Cualquier cosa que se acepte debe volver a analizarse igual.
#[test]
fn fuzz_render_roundtrip() {
    const ATOMS: &[&str] = &[
        "Get-Content",
        "Get-ChildItem",
        "New-Item",
        "Copy-Item",
        "Select-Object",
        " ",
        " ",
        " ",
        "'",
        "''",
        "\"",
        "|",
        ",",
        "-Path",
        "-Value",
        "-Property",
        "-Raw",
        "a",
        "b.txt",
        "\\",
        ".",
        "..",
        "-",
        ":",
        "#",
        "%",
        "~",
        "*",
        "$",
        ";",
        "ñ",
        "\u{2019}",
    ];
    let mut seed = 0x2545F491_4F6CDD1Du64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed as usize
    };
    let mut accepted = 0;
    for _ in 0..400_000 {
        let mut s = String::from(ATOMS[next() % 5]);
        s.push(' ');
        for _ in 0..next() % 9 {
            s.push_str(ATOMS[next() % ATOMS.len()]);
        }
        if let Ok(a) = parse(&s) {
            accepted += 1;
            let r = a.render();
            assert!(!r.contains(['$', ';', '\u{2019}', '"']), "{s} -> {r}");
            let b = parse(&r).unwrap_or_else(|e| panic!("{s} -> {r}: {e:?}"));
            assert_eq!(b.render(), r, "{s}");
            assert_eq!(b.paths(), a.paths(), "{s}");
        }
    }
    assert!(accepted > 1000, "{accepted}");
}
