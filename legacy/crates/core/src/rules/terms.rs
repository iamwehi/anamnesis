//! Deciding whether two terms name the same active ingredient.
use crate::model::*;

fn plain(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

/// ATC codes shorter than seven characters name a group of medicines, not one substance.
fn names_one_substance(c: &Code) -> bool {
    !c.system.eq_ignore_ascii_case("atc") || c.code.trim().len() == 7
}

/// Same text, or a shared code. Never guesses: "Paracetamol" and "Acetaminophen" match only through a code.
pub(crate) fn same_ingredient(a: &Term, b: &Term) -> bool {
    plain(&a.text) == plain(&b.text)
        || a.codes.iter().filter(|c| names_one_substance(c)).any(|x| {
            b.codes.iter().any(|y| x.system.eq_ignore_ascii_case(&y.system) && x.code.trim().eq_ignore_ascii_case(y.code.trim()))
        })
}

/// Both lists hold the same ingredients in any order.
pub(crate) fn same_ingredients(a: &[Term], b: &[Term]) -> bool {
    let covers = |xs: &[Term], ys: &[Term]| xs.iter().all(|x| ys.iter().any(|y| same_ingredient(x, y)));
    covers(a, b) && covers(b, a)
}
