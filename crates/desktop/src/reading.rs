//! The text of a scan, read on this computer. The model is part of the program, and nothing is sent anywhere.
use crate::{app::Problem, pages::decode};
use hayro::{
    PixmapSettings, RenderCache, RenderSettings, hayro_interpret::InterpreterSettings, hayro_syntax::Pdf,
    vello_cpu::color::palette::css::WHITE,
};
use hl_mobile::TextPiece;
use image::{DynamicImage, RgbaImage};
use pure_onnx_ocr::{OcrEngine, OcrEngineBuilder};

/// Its text, and how many pages were not read because there are too many.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct DocumentText {
    pub text: String,
    pub left: usize,
}

const MOST_PAGES: usize = 20;
/// Of a page of a PDF, in dots. Enough for small print.
const SIDE: f32 = 2400.0;
/// Fewer than most computers have, so that the computer stays usable.
const THREADS: usize = 4;

fn failed() -> Problem {
    Problem::new("This file cannot be read", "It stays saved. You can still write entries by hand.")
}

/// What can be seen on the pages. A PDF can also hold text that nobody sees, so its pages are read like pictures.
pub fn read(data: &[u8]) -> Result<DocumentText, Problem> {
    let engine = OcrEngineBuilder::new()
        .det_model_bytes(&include_bytes!("../models/det.onnx")[..])
        .det_config_yaml(include_str!("../models/det.yml"))
        .rec_model_bytes(&include_bytes!("../models/rec.onnx")[..])
        .rec_config_yaml(include_str!("../models/rec.yml"))
        .inference_threads(THREADS)
        .build()
        .map_err(|_| failed())?;
    if !data.starts_with(b"%PDF-") {
        return Ok(DocumentText { text: page(&engine, &decode(data).ok_or_else(failed)?)?, left: 0 });
    }
    let pdf = Pdf::new(data.to_vec()).map_err(|_| failed())?;
    let pages = pdf.pages();
    if pages.is_empty() {
        return Err(failed());
    }
    let mut texts = vec![];
    for one in pages.iter().take(MOST_PAGES) {
        let text = page(&engine, &draw(one).ok_or_else(failed)?)?;
        if !text.is_empty() {
            texts.push(text);
        }
    }
    Ok(DocumentText { text: texts.join("\n\n"), left: pages.len().saturating_sub(MOST_PAGES) })
}

fn draw(page: &hayro::hayro_syntax::page::Page<'_>) -> Option<DynamicImage> {
    let (width, height) = page.render_dimensions();
    let scale = SIDE / width.max(height);
    // A page of no size, or a strip that is thinner than a dot.
    if !scale.is_finite() || width * scale < 1.0 || height * scale < 1.0 {
        return None;
    }
    let size = PixmapSettings { x_scale: scale, y_scale: scale, bg_color: WHITE };
    let settings = (InterpreterSettings::default(), RenderSettings::default());
    let drawn = hayro::render(page, &RenderCache::new(), &settings.0, &settings.1, &size);
    let (width, height) = (drawn.width().into(), drawn.height().into());
    RgbaImage::from_raw(width, height, drawn.data_as_u8_slice().to_vec()).map(DynamicImage::ImageRgba8)
}

fn page(engine: &OcrEngine, picture: &DynamicImage) -> Result<String, Problem> {
    let found = engine.run_from_image(picture).map_err(|_| failed())?;
    let pieces = found.into_iter().filter_map(|one| {
        let mut corners: Vec<(f64, f64)> = one.bounding_box.exterior().points().map(|p| (p.x(), p.y())).collect();
        // The outline ends where it began.
        corners.dedup();
        if corners.len() > 1 && corners.first() == corners.last() {
            corners.pop();
        }
        corners.sort_by(|a, b| a.0.total_cmp(&b.0));
        let [a, b, .., c, d] = corners[..] else { return None };
        let middle = |a: (f64, f64), b: (f64, f64)| (f64::midpoint(a.0, b.0), f64::midpoint(a.1, b.1));
        let (left, right) = (middle(a, b), middle(c, d));
        Some(TextPiece {
            text: one.text,
            left_x: left.0,
            left_y: left.1,
            right_x: right.0,
            right_y: right.1,
            height: (a.1 - b.1).abs(),
        })
    });
    Ok(hl_mobile::page_text(pieces.collect()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(text: &str, rows: &[&[&str]]) {
        for row in rows {
            assert!(text.lines().any(|l| row.iter().all(|cell| l.contains(cell))), "{row:?} in\n{text}");
        }
    }

    #[test]
    fn a_pdf_and_a_crooked_photo_keep_their_rows() {
        let pdf = read(include_bytes!("../../../tests-data/lab-report.pdf")).unwrap();
        assert_eq!(pdf.left, 0);
        rows(&pdf.text, &[&["Haemoglobin", "13.9", "g/dL", "12.0"], &["Kreatinin (Müller)", "0.82", "mg/dL"]]);
        // Turned by more than a degree, not sharp, and on grey paper.
        let photo = read(include_bytes!("../../../tests-data/lab-photo.jpg")).unwrap();
        rows(&photo.text, &[&["Hämoglobin", "13,9", "12,0"], &["Kalium", "4,45", "3,50"], &["Leukozyten", "6,71"]]);
        rows(&photo.text, &[&["Änne Müßig"], &["Metoprolol 47,5 mg 1-0-0"]]);
    }

    #[test]
    fn what_is_no_document_is_refused() {
        for bad in [&b"%PDF-1"[..], b"%PDF-1.7\n%%EOF", b"hello", b""] {
            assert!(read(bad).is_err());
        }
        let mut blank = std::io::Cursor::new(vec![]);
        DynamicImage::new_rgb8(300, 200).write_to(&mut blank, image::ImageFormat::Png).unwrap();
        assert_eq!(read(blank.get_ref()).unwrap(), DocumentText::default());
    }
}
