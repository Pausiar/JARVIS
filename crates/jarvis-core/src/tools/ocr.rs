//! OCR nativo de Windows (Windows.Media.Ocr). Sin dependencias externas:
//! usa el motor de idioma instalado en Windows 10/11.

use std::path::Path;

#[derive(Clone, Debug)]
pub struct OcrWord {
    pub text: String,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

#[derive(Clone, Debug)]
pub struct OcrLine {
    pub text: String,
    pub words: Vec<OcrWord>,
}

/// Reconoce el texto de una imagen PNG/JPG. `lang` es una etiqueta BCP-47
/// como "es-ES"; si el idioma no está instalado se usa el perfil del usuario.
pub fn recognize_file(path: &Path, lang: &str) -> Result<Vec<OcrLine>, String> {
    recognize_inner(path, lang)
}

#[cfg(windows)]
fn recognize_inner(path: &Path, lang: &str) -> Result<Vec<OcrLine>, String> {
    use windows::core::HSTRING;
    use windows::Globalization::Language;
    use windows::Graphics::Imaging::BitmapDecoder;
    use windows::Media::Ocr::OcrEngine;
    use windows::Storage::{FileAccessMode, StorageFile};
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};

    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);

        let engine = {
            let mut engine = None;
            if !lang.is_empty() {
                if let Ok(language) = Language::CreateLanguage(&HSTRING::from(lang)) {
                    engine = OcrEngine::TryCreateFromLanguage(&language).ok();
                }
            }
            if engine.is_none() {
                engine = OcrEngine::TryCreateFromUserProfileLanguages().ok();
            }
            engine.ok_or_else(|| {
                format!(
                    "Windows OCR no tiene motor para el idioma '{lang}'. Instale el paquete de idioma en Configuración → Idioma."
                )
            })?
        };

        let hpath = HSTRING::from(path.to_string_lossy().as_ref());
        let file = StorageFile::GetFileFromPathAsync(&hpath)
            .map_err(|e| format!("No se pudo abrir la imagen: {e}"))?
            .join()
            .map_err(|e| format!("No se pudo abrir la imagen: {e}"))?;
        let stream = file
            .OpenAsync(FileAccessMode::Read)
            .map_err(|e| format!("No se pudo leer la imagen: {e}"))?
            .join()
            .map_err(|e| format!("No se pudo leer la imagen: {e}"))?;
        let decoder = BitmapDecoder::CreateAsync(&stream)
            .map_err(|e| format!("Imagen no válida: {e}"))?
            .join()
            .map_err(|e| format!("Imagen no válida: {e}"))?;
        let bitmap = decoder
            .GetSoftwareBitmapAsync()
            .map_err(|e| format!("Conversión de imagen fallida: {e}"))?
            .join()
            .map_err(|e| format!("Conversión de imagen fallida: {e}"))?;

        let result = engine
            .RecognizeAsync(&bitmap)
            .map_err(|e| format!("OCR fallido: {e}"))?
            .join()
            .map_err(|e| format!("OCR fallido: {e}"))?;

        let lines_vec = result
            .Lines()
            .map_err(|e| format!("OCR sin líneas: {e}"))?;
        let count = lines_vec.Size().unwrap_or(0);
        let mut out = Vec::with_capacity(count as usize);
        for i in 0..count {
            let line = match lines_vec.GetAt(i) {
                Ok(l) => l,
                Err(_) => continue,
            };
            let text = line.Text().map(|h| h.to_string_lossy()).unwrap_or_default();
            let mut words = Vec::new();
            if let Ok(words_vec) = line.Words() {
                let wcount = words_vec.Size().unwrap_or(0);
                for j in 0..wcount {
                    let w = match words_vec.GetAt(j) {
                        Ok(w) => w,
                        Err(_) => continue,
                    };
                    let wt = w.Text().map(|h| h.to_string_lossy()).unwrap_or_default();
                    let r = w.BoundingRect().unwrap_or_default();
                    words.push(OcrWord {
                        text: wt,
                        x: r.X as i32,
                        y: r.Y as i32,
                        w: r.Width as i32,
                        h: r.Height as i32,
                    });
                }
            }
            out.push(OcrLine { text, words });
        }
        Ok(out)
    }
}

#[cfg(not(windows))]
fn recognize_inner(_path: &Path, _lang: &str) -> Result<Vec<OcrLine>, String> {
    Err("El OCR nativo solo está disponible en Windows".into())
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    #[ignore = "usa una captura real de la pantalla; ejecutar manualmente"]
    fn ocr_reads_primary_screen() {
        let monitors = xcap::Monitor::all().expect("monitores");
        let monitor = monitors
            .iter()
            .find(|m| m.is_primary().unwrap_or(false))
            .or_else(|| monitors.first())
            .expect("monitor");
        let img = monitor.capture_image().expect("captura");
        let dir = std::env::temp_dir().join("jarvis_ocr_test");
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("screen.png");
        img.save(&file).unwrap();
        let result = recognize_file(&file, "es-ES");
        let _ = std::fs::remove_dir_all(&dir);
        let lines = result.expect("OCR");
        assert!(
            !lines.is_empty(),
            "la pantalla debería tener algún texto visible para el OCR"
        );
    }
}
