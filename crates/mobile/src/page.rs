//! The text of a page, from the pieces that the phone's own text recognition finds.

/// One piece of text and where it stands. `top` and `bottom` grow downwards; the unit does not matter.
#[derive(uniffi::Record, Clone)]
pub struct TextPiece {
    pub text: String,
    pub left: f64,
    pub top: f64,
    pub bottom: f64,
}

/// Puts the pieces of one page into lines. The cells of a table come as separate pieces, and a value must stay beside
/// its name.
#[uniffi::export]
pub fn page_text(pieces: Vec<TextPiece>) -> String {
    let middle = |p: &TextPiece| f64::midpoint(p.top, p.bottom);
    let mut pieces: Vec<TextPiece> = pieces.into_iter().filter(|p| !p.text.trim().is_empty()).collect();
    pieces.sort_by(|a, b| middle(a).total_cmp(&middle(b)));
    let mut lines: Vec<Vec<TextPiece>> = vec![];
    for p in pieces {
        // The same line, if the middle of each is within the other. Compared with the first piece only, so that a
        // page that is a little tilted does not become one long line.
        match lines.last_mut().filter(|line| {
            line.first().is_some_and(|a| {
                let within = |x: &TextPiece, y: f64| x.top <= y && y <= x.bottom;
                within(a, middle(&p)) && within(&p, middle(a))
            })
        }) {
            Some(line) => line.push(p),
            None => lines.push(vec![p]),
        }
    }
    let text = |mut line: Vec<TextPiece>| {
        line.sort_by(|a, b| a.left.total_cmp(&b.left));
        line.iter().map(|p| p.text.trim()).collect::<Vec<_>>().join("   ")
    };
    lines.into_iter().map(text).collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn piece(text: &str, left: f64, top: f64) -> TextPiece {
        TextPiece { text: text.into(), left, top, bottom: top + 10.0 }
    }

    #[test]
    fn cells_stay_beside_their_names() {
        // Column after column, as text recognition often gives them, and a little tilted.
        let page = [
            piece("Haemoglobin", 0.0, 20.0),
            piece("Potassium", 0.0, 34.0),
            piece("Report", 0.0, 0.0),
            piece("13.9 g/dL", 90.0, 22.0),
            piece("5.4 mmol/L", 90.0, 36.0),
            piece(" ", 50.0, 20.0),
            piece("12.0-16.0", 150.0, 23.0),
            piece("3.5-5.1", 150.0, 37.0),
        ];
        let text = page_text(page.to_vec());
        assert_eq!(text, "Report\nHaemoglobin   13.9 g/dL   12.0-16.0\nPotassium   5.4 mmol/L   3.5-5.1");
        assert_eq!(page_text(vec![piece("x", f64::NAN, f64::NAN)]), "x");
        assert_eq!(page_text(vec![]), "");
    }
}
