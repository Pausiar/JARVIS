# Notas de la versión 1.4.0

JARVIS puede dibujar en Paint y crea documentos de Google mucho más rápido.

Lee también [SEGURIDAD.md](SEGURIDAD.md) y las [notas de la 1.3.0](NOTAS-1.3.0.md).

---

## 1. Cambios

- **Dibujar:** la herramienta `draw` arrastra el ratón sobre el lienzo de Paint. Fuera de Paint pide confirmación de riesgo alto, porque arrastrar puede mover o soltar archivos. Se detiene si otra ventana tapa el punto.
- **Documentos de Google:** usa `docs.new`, `sheets.new` y `slides.new` en lugar de navegar por los menús de Drive.

---

## 2. Comprobaciones hechas

- `cargo test --workspace`: todas las pruebas pasan.
- Con el binario release y NVIDIA NIM, en modo texto: dibujo en Paint y documento de Google con un poema (unos 10 s de acciones, antes 22).

**Límites:** el modelo dibuja sin ver el lienzo, así que los dibujos complejos salen muy toscos. No se ha probado por voz.
