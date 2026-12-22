use jarvis_safety::redact::redact;

#[test]
fn secrets_removed() {
    for (input, secret) in [
        ("clave nvapi-AbC123_xyz789-QQ fin", "AbC123"),
        ("ghp_0123456789abcdefABCDEF", "0123456789"),
        ("github_pat_11ABCDEFG0_abcdefgh", "11ABCDEFG"),
        ("AIzaSyA1234567890abcdefghij", "SyA12345"),
        ("sk-proj-abcdefgh12345678", "abcdefgh"),
        ("Authorization: Bearer abc.def-ghi123456", "abc.def"),
        ("usa bearer zzzzzzzzzzzz1", "zzzzzzzz"),
        ("tarjeta 4111 1111 1111 1111.", "1111"),
        ("IBAN ES91 2100 0418 4502 0005 1332", "0418"),
        ("password=hunter2&x=1", "hunter2"),
        ("Contraseña: \"mi perro azul\"", "perro"),
        ("{\"api_key\": \"q1w2e3\"}", "q1w2e3"),
        ("NVIDIA_API_KEY=abcdef123", "abcdef123"),
        ("postgres://ana:s3creto@db/x", "s3creto"),
        (
            "-----BEGIN RSA PRIVATE KEY-----\nMIIEow\n-----END RSA PRIVATE KEY-----",
            "MIIEow",
        ),
    ] {
        let out = redact(input);
        assert!(!out.contains(secret), "{input} -> {out}");
        assert!(out.contains("[redactado]"), "{input} -> {out}");
    }
}

#[test]
fn ordinary_text_untouched() {
    for s in [
        "Hola, ¿qué tal? 🙂 Son las 10:30.",
        "task-force and risk-assessment-report",
        "max_tokens=500, tokens: 20",
        "palabra clave: zapatos",
        "https://example.com/a?b=1",
        "pedido 1234567890123 y teléfono +34 612 345 678",
        "",
    ] {
        assert_eq!(redact(s), s);
    }
}
