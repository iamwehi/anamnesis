//! The text of a page, from the pieces that text recognition finds.

/// One piece of text and where it stands: the middles of its left and right edge, and its height. `y` grows downwards.
#[derive(uniffi::Record, Clone)]
pub struct TextPiece {
    pub text: String,
    pub left_x: f64,
    pub left_y: f64,
    pub right_x: f64,
    pub right_y: f64,
    pub height: f64,
}

/// How much the lines of the page rise or fall. Half of all text, by its width, is steeper: a few odd pieces, such as
/// a stamp, change nothing.
fn slope(pieces: &[TextPiece]) -> f64 {
    let mut all: Vec<(f64, f64)> = pieces
        .iter()
        .map(|p| (p.right_x - p.left_x, p.right_y - p.left_y, p.height))
        // The direction of a short piece says little.
        .filter(|(width, _, height)| *width > 2.0 * height && *width > 0.0)
        .map(|(width, rise, _)| (rise / width, width))
        .filter(|(slope, _)| slope.is_finite())
        .collect();
    all.sort_by(|a, b| a.0.total_cmp(&b.0));
    let half = all.iter().map(|(_, width)| width).sum::<f64>() / 2.0;
    let mut sum = 0.0;
    let middle = all.iter().find(|(_, width)| {
        sum += width;
        sum >= half
    });
    middle.map_or(0.0, |(slope, _)| *slope)
}

/// Puts the pieces of one page into lines. The cells of a table come as separate pieces, and a value must stay beside
/// its name, also on a photo that is a little crooked.
#[uniffi::export]
pub fn page_text(pieces: Vec<TextPiece>) -> String {
    let pieces: Vec<TextPiece> = pieces.into_iter().filter(|p| !p.text.trim().is_empty()).collect();
    let slope = slope(&pieces);
    let level = |p: &TextPiece| f64::midpoint(p.left_y, p.right_y) - slope * f64::midpoint(p.left_x, p.right_x);
    let mut pieces: Vec<(f64, TextPiece)> = pieces.into_iter().map(|p| (level(&p), p)).collect();
    pieces.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut lines: Vec<Vec<(f64, TextPiece)>> = vec![];
    for (level, p) in pieces {
        // The same line, if the middle of each is within the other. Compared with the first piece only, so that lines
        // that stand close do not become one.
        let same = |line: &&mut Vec<(f64, TextPiece)>| {
            line.first().is_some_and(|(first, a)| (level - first).abs() <= a.height.min(p.height) / 2.0)
        };
        match lines.last_mut().filter(same) {
            Some(line) => line.push((level, p)),
            None => lines.push(vec![(level, p)]),
        }
    }
    let text = |mut line: Vec<(f64, TextPiece)>| {
        line.sort_by(|a, b| a.1.left_x.total_cmp(&b.1.left_x));
        line.iter().map(|(_, p)| p.text.trim()).collect::<Vec<_>>().join("   ")
    };
    lines.into_iter().map(text).collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// On a page that is turned by `slope`.
    fn piece(text: &str, x: f64, y: f64, slope: f64) -> TextPiece {
        let right = x + 6.0 * text.len() as f64;
        let at = |x: f64| y + slope * x;
        TextPiece { text: text.into(), left_x: x, left_y: at(x), right_x: right, right_y: at(right), height: 10.0 }
    }

    #[test]
    fn cells_stay_beside_their_names() {
        for slope in [0.0, 0.03, -0.03, 0.12, -0.12] {
            // Column after column, as text recognition often gives them.
            let mut page = vec![
                piece("Haemoglobin", 0.0, 20.0, slope),
                piece("Potassium", 0.0, 34.0, slope),
                piece("Report", 0.0, 0.0, slope),
                piece("13.9 g/dL", 190.0, 21.0, slope),
                piece("5.4 mmol/L", 190.0, 35.0, slope),
                piece(" ", 50.0, 20.0, slope),
                piece("12.0-16.0", 450.0, 19.0, slope),
                piece("3.5-5.1", 450.0, 33.0, slope),
            ];
            // A stamp across the page.
            page.push(piece("PAID", 300.0, 90.0, 0.9));
            let text = page_text(page);
            let table = "Report\nHaemoglobin   13.9 g/dL   12.0-16.0\nPotassium   5.4 mmol/L   3.5-5.1\n";
            assert!(text.starts_with(table) && text.contains("PAID"), "{slope}: {text}");
        }
        assert_eq!(page_text(vec![piece("x", f64::NAN, f64::NAN, 0.0)]), "x");
        assert_eq!(page_text(vec![]), "");
    }
}
