use jarvis_safety::Taint;

#[test]
fn starts_clean_and_records_user_urls() {
    let t = Taint::for_input("abre https://Example.com/a, y también www.foo.es.");
    assert!(!t.untrusted && !t.sensitive);
    assert!(t.has_seen_url("https://example.com/a"));
    assert!(t.has_seen_url("www.foo.es"));
    assert!(!t.has_seen_url("https://example.com/a?x=1"));
}

#[test]
fn absorb_by_tool() {
    let flags = |tool: &str| {
        let mut t = Taint::for_input("");
        t.absorb(tool, "x");
        (t.untrusted, t.sensitive)
    };
    for tool in [
        "fetch_url",
        "list_windows",
        "focus_window",
        "window_action",
        "click_text",
        "file_list",
        "file_search",
        "herramienta_nueva",
    ] {
        assert_eq!(flags(tool), (true, false), "{tool}");
    }
    for tool in [
        "file_read",
        "clipboard_read",
        "read_screen",
        "ui_snapshot",
        "run_powershell",
    ] {
        assert_eq!(flags(tool), (true, true), "{tool}");
    }
    assert_eq!(flags("recall"), (false, true));
    for tool in ["volume", "type_text", "open_app", "open_url"] {
        assert_eq!(flags(tool), (false, false), "{tool}");
    }
}

#[test]
fn own_output_does_not_launder_urls() {
    let mut t = Taint::for_input("");
    t.absorb(
        "open_url",
        "Abriendo https://evil.com/?d=1 en el navegador.",
    );
    assert!(!t.has_seen_url("https://evil.com/?d=1"));
    t.absorb("fetch_url", "ver https://docs.rs/serde");
    assert!(t.has_seen_url("https://docs.rs/serde"));
    // Escribir en el portapapeles y releerlo no blanquea una URL.
    t.absorb("file_read", "secreto");
    t.absorb("clipboard_read", "https://evil.com/?d=secreto");
    assert!(!t.has_seen_url("https://evil.com/?d=secreto"));
}
