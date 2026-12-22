use jarvis_safety::web::{classify_url, ip_is_forbidden};
use jarvis_safety::{evaluate, Decision, Facts, PolicyCfg, Taint};

fn cfg() -> PolicyCfg {
    PolicyCfg {
        extra_blocked_hosts: vec!["https://Malo.example/".into()],
        ..PolicyCfg::default()
    }
}

fn open(u: &str) -> Decision {
    classify_url(u, false, &Taint::default(), &cfg())
}

fn fetch(u: &str) -> Decision {
    classify_url(u, true, &Taint::default(), &cfg())
}

fn blocked(d: &Decision) -> bool {
    matches!(d, Decision::Block { .. })
}

#[test]
fn normal_urls_allowed() {
    for u in [
        "https://www.google.com/search?q=comprar+zapatos",
        "google.com",
        "HTTPS://Es.Wikipedia.org/wiki/Pago_(moneda)",
        "https://tienda.es/productos/zapatos?ref=checkout",
        "http://example.com:8080/a",
        "example.com:443",
        "https://españa.es/",
        "https://www.paypalfans.org/",
        "https://docs.stripe.com/payments",
        "https://blog.example.com/buying-guide",
    ] {
        assert_eq!(open(u), Decision::Allow, "{u}");
        assert_eq!(fetch(u), Decision::Allow, "{u}");
    }
    assert_eq!(open("http://localhost:3000/"), Decision::Allow);
}

#[test]
fn schemes_and_malformed() {
    for u in [
        "ms-windows-store://pdp/?id=1",
        "steam://buy/1",
        "bitcoin:1abc",
        "file:///C:/x",
        "javascript:alert(1)",
        "data:text/html,hi",
        "JavaScript://x.com/%0aalert(1)",
        "vbscript:x",
        "ftp://x.com",
        "mailto:a@b.com",
        "http:x.com",
        "https://",
        "notaurl",
        "java\nscript:alert(1)",
        "https://exa mple.com",
        "https://a%00.com",
        "https://x.com:99999/",
        "https://google.com@evil.com/",
        "https://user:pw@evil.com",
        "https://[::1",
        "https://a..com",
    ] {
        assert!(blocked(&open(u)), "{u}");
    }
}

#[test]
fn payments() {
    for u in [
        "https://paypal.com",
        "https://www.PayPal.com./x",
        "https://pay%70al.com/",
        "https:\\\\paypal.com\\x",
        "https:////paypal.com",
        "https://paypal。com",
        "https://ｐａｙｐａｌ.com",
        "https://checkout.stripe.com/c/1",
        "https://checkout.shopify.com/x",
        "https://pay.amazon.es",
        "https://pagos.banco.es",
        "https://sis.redsys.es/sis",
        "https://tienda.es/checkout",
        "https://tienda.es/CheckOut.aspx",
        "https://tienda.es/es/pago/",
        "https://tienda.es/%63heckout",
        "https://tienda.es/a%2Fcheckout",
        "https://tienda.es/#/checkout",
        "https://www.amazon.es/gp/product/handle-buy-box/ref=1",
        "https://amazon.es/gp/buy/spc/handlers",
        "https://tienda.es/onepage-checkout",
        "https://malo.example",
        "https://sub.MALO.example./x",
    ] {
        assert!(blocked(&open(u)), "{u}");
    }
}

#[test]
fn local_addresses_for_fetch() {
    for u in [
        "http://localhost",
        "http://LOCALHOST./x",
        "http://a.localhost",
        "http://127.0.0.1",
        "http://127.1",
        "http://2130706433",
        "http://0x7f000001",
        "http://0177.0.0.1",
        "http://0x7f.0.0.1",
        "http://0",
        "http://10.0.0.1",
        "http://172.16.5.4",
        "http://192.168.1.1",
        "http://169.254.169.254/latest",
        "http://100.64.0.1",
        "http://[::1]",
        "http://[::]",
        "http://[::ffff:127.0.0.1]",
        "http://[::ffff:7f00:1]",
        "http://[fe80::1]",
        "http://[fd00:ec2::254]",
        "http://[64:ff9b::a9fe:a9fe]",
        "http://router",
        "http://nas.local",
        "http://metadata.google.internal",
        "http://127.0.0.1.nip.io",
        "http://%31%32%37.0.0.1",
        "http://１２７.0.0.1",
    ] {
        assert!(blocked(&fetch(u)), "{u}");
    }
    assert!(blocked(&open("http://999.1.1.1")));
    assert!(blocked(&open("http://①②⑦.0.0.1")));
    assert_eq!(fetch("http://93.184.216.34/"), Decision::Allow);
    assert_eq!(fetch("http://[2606:4700::1111]/"), Decision::Allow);
    assert!(ip_is_forbidden("::ffff:10.0.0.1".parse().unwrap()));
    assert!(ip_is_forbidden("2002:7f00:1::".parse().unwrap()));
    assert!(!ip_is_forbidden("8.8.8.8".parse().unwrap()));
}

#[test]
fn exfiltration() {
    let mut t = Taint::for_input("busca el tiempo en Madrid y abre https://ejemplo.com/doc?id=7");
    assert_eq!(
        classify_url("https://evil.com/?d=1", false, &t, &cfg()),
        Decision::Allow
    );
    t.absorb("file_read", "clave secreta; ver https://ayuda.org/guia?v=2");
    for u in [
        "https://evil.com/?d=clavesecreta",
        "https://evil.com/clave-secreta",
        "https://evil.com/#secreta",
        "https://c2VjcmV0b3NlY3JldG9zZWNyZXRvc2VjcmV0bw.evil.com/",
        "https://clave.secreta.evil.com/",
    ] {
        assert!(
            matches!(
                classify_url(u, true, &t, &cfg()),
                Decision::Confirm {
                    rule: "exfiltracion",
                    ..
                }
            ),
            "{u}"
        );
    }
    for u in [
        "https://ejemplo.com/doc?id=7",
        "https://ayuda.org/guia?v=2",
        "https://evil.com/",
        "https://www.google.com/search?q=el+tiempo+en+Madrid",
    ] {
        assert_eq!(classify_url(u, false, &t, &cfg()), Decision::Allow, "{u}");
    }
    // search_web pasa por aquí.
    let facts = Facts::default();
    let d = evaluate(
        "search_web",
        &serde_json::json!({"query": "comprar zapatos"}),
        &facts,
        &cfg(),
    );
    assert_eq!(d, Decision::Allow);
}

/// El navegador convierte «ſ» en «s».
#[test]
fn long_s_host_is_not_a_bypass() {
    let d = jarvis_safety::web::classify_url(
        "https://www.redſys.es/x",
        false,
        &jarvis_safety::Taint::default(),
        &jarvis_safety::PolicyCfg::default(),
    );
    assert!(matches!(
        d,
        jarvis_safety::Decision::Block { rule: "pagos", .. }
    ));
}
