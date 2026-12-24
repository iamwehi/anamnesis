//! Words that have to back up how the model sorted something.
//!
//! A page can talk the model into any state: "ruled out" for a disease that is active, "stop" for a
//! medicine that goes on. What plays something down counts only if the page says it in a plain sentence
//! that holds nothing else. Everything else is left open, and the user is told.
use crate::statement::Statement;
use crate::text::{Text, is_unit};
use crate::whose::Place;
use anamnesis_core::model::ConditionStatus;
use std::ops::Range;

const NEGATIONS: &[&str] = &[
    "no", "not", "non", "never", "cannot", "can't", "isn't", "wasn't", "hasn't", "haven't", "don't", "didn't", "without", "nor", "unlikely", "doubtful", "belum", "tidak", "tdk", "bukan", "jangan",
    "tanpa", "chưa", "không", "đừng", "khó", "nunca", "sin",
];
/// The state is still open, a wish or a condition.
const OPEN: &[&str] = &["be", "if", "until", "unless", "once", "when", "jika", "bila", "sampai", "nếu", "khi", "đến", "cần", "perlu", "harus"];
/// May stand between a name and its state.
const LINKS: &[&str] = &["is", "was", "are", "were", "has", "have", "been", "now", ":", "-", "–", "|", ",", "(", "adalah", "sudah", "telah", "kini", "đã", "được", "đang", "está", "fue", "ha", "sido"];

struct State {
    /// After the name: "epilepsy was ruled out".
    after: &'static [&'static str],
    /// Before the name, where it could also belong to the name before: "resolved asthma".
    before: &'static [&'static str],
    /// Before the name, and only about what follows: "no evidence of".
    denies: &'static [&'static str],
}
fn state(status: ConditionStatus) -> Option<State> {
    Some(match status {
        ConditionStatus::RuledOut => State {
            after: &[
                "ruled out", "excluded", "not present", "not found", "not detected", "disingkirkan", "tersingkirkan", "tidak ditemukan", "tidak terbukti", "tidak ada", "loại trừ", "không phát hiện", "không có",
                "descartado", "descartada",
            ],
            before: &["ruled out", "excluded", "đã loại trừ", "descartado", "descartada"],
            denies: &[
                "no", "no evidence of", "no sign of", "no signs of", "no history of", "negative for", "does not have", "do not have", "denies", "without", "tidak ada", "tidak ada bukti", "tidak ada tanda",
                "tidak ada tanda-tanda", "tidak ada riwayat", "tidak terdapat", "tidak ditemukan", "tidak menderita", "tidak memiliki", "menyangkal", "bukan", "tanpa", "không có", "không bị", "không mắc",
                "không phát hiện", "không thấy", "không có dấu hiệu", "không có bằng chứng", "không có tiền sử", "niega", "sin", "no hay",
            ],
        },
        ConditionStatus::Resolved => State {
            after: &["resolved", "cured", "healed", "sembuh", "teratasi", "khỏi", "khỏi hẳn", "khỏi bệnh", "chữa khỏi", "resuelto", "resuelta", "curado", "curada"],
            before: &["resolved", "cured", "recovered from", "sembuh dari", "đã khỏi", "đã khỏi bệnh", "đã chữa khỏi"],
            denies: &[],
        },
        ConditionStatus::InRemission => State {
            after: &[
                "in remission", "in complete remission", "in full remission", "in partial remission", "remission", "remisi", "dalam remisi", "remisi lengkap", "lui bệnh", "lui bệnh hoàn toàn", "thuyên giảm hoàn toàn",
                "en remisión",
            ],
            before: &[],
            denies: &[],
        },
        ConditionStatus::Active | ConditionStatus::Suspected | ConditionStatus::Unknown => return None,
    })
}

/// Words and punctuation of an original, in the form for matching. "|" and line ends stay visible.
pub(crate) fn tokens(raw: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for (i, line) in raw.split('\n').enumerate() {
        if i > 0 {
            out.push("\n".into());
        }
        for (j, cell) in line.split('|').enumerate() {
            if j > 0 {
                out.push("|".into());
            }
            for word in Text::new(&cell.replace('\u{2019}', "'")).norm().split(' ').filter(|w| !w.is_empty()) {
                let core = word.trim_matches(is_mark);
                if core.is_empty() {
                    out.extend(word.chars().map(String::from));
                    continue;
                }
                let start = word.find(core).unwrap_or(0);
                out.extend(word[..start].chars().map(String::from));
                out.push(core.into());
                out.extend(word[start + core.len()..].chars().map(String::from));
            }
        }
    }
    out
}
fn is_mark(c: char) -> bool {
    matches!(c, ',' | '.' | ';' | ':' | '(' | ')' | '[' | ']' | '?' | '!' | '-' | '–' | '—' | '/' | '"' | '“' | '”')
}
pub(crate) fn ends_sentence(t: &str) -> bool {
    matches!(t, "." | ";" | "!" | "?")
}
pub(crate) fn has(list: &[&str], t: &str) -> bool {
    list.contains(&t)
}
pub(crate) fn starts_with(tokens: &[String], phrase: &str) -> Option<usize> {
    let mut n = 0;
    for word in phrase.split(' ') {
        if tokens.get(n).is_none_or(|t| t != word) {
            return None;
        }
        n += 1;
    }
    Some(n)
}
fn ends_with(tokens: &[String], phrase: &str) -> Option<usize> {
    let n = phrase.split(' ').count();
    let start = tokens.len().checked_sub(n)?;
    starts_with(&tokens[start..], phrase).map(|_| start)
}
/// Denied, open or conditional: "not", "to be", "until".
fn weakened_before(tokens: &[String]) -> bool {
    let near = tokens.iter().rev().take_while(|t| !ends_sentence(t) && *t != "\n" && *t != "|").filter(|t| !t.starts_with(is_mark)).take(4);
    near.into_iter().any(|t| has(NEGATIONS, t) || has(OPEN, t))
}
/// The text of the lines around a place, with one more line on each side: letters wrap.
fn sides(text: &Text, at: &Range<usize>) -> (Vec<String>, Vec<String>) {
    let line = text.line_start(at.start);
    let start = if line > 0 { text.line_start(line - 1) } else { 0 };
    let end = text.line_end(at.end.saturating_sub(1)).max(at.end);
    // The line end itself is a space in the normal form.
    let next = if end + 1 < text.norm().len() && text.norm().is_char_boundary(end + 1) { text.line_end(end + 1) } else { end };
    (tokens(text.raw(&(start..at.start))), tokens(text.raw(&(at.end..next))))
}

fn near<'a>(before: &'a [String], after: &'a [String]) -> (&'a [String], &'a [String]) {
    let edge = |t: &String| ends_sentence(t) || t == "\n";
    let start = before.iter().rposition(edge).map_or(0, |i| i + 1).max(before.len().saturating_sub(8));
    let end = after.iter().position(edge).unwrap_or(after.len()).min(8);
    (&before[start..], &after[..end])
}
pub(crate) fn holds(tokens: &[String], phrase: &str) -> bool {
    (0..tokens.len()).any(|i| starts_with(&tokens[i..], phrase).is_some())
}

const PATIENT: &[&str] = &["patient", "the patient", "pasien", "bệnh nhân", "người bệnh"];
const KIND: &[&str] = &["the", "any", "bệnh", "penyakit"];

/// All the words are one of these phrases.
fn is_one(words: &[String], phrases: &[&str]) -> bool {
    phrases.iter().any(|p| starts_with(words, p) == Some(words.len()))
}
fn without_patient(words: &[String]) -> &[String] {
    &words[PATIENT.iter().filter_map(|p| starts_with(words, p)).max().unwrap_or(0)..]
}
/// Links, and then exactly one of these phrases.
fn answers(after: &[String], phrases: &[&str]) -> bool {
    let end = after.iter().rposition(|t| t != "|" && t != ")").map_or(0, |i| i + 1);
    (0..end).take_while(|&i| i == 0 || has(LINKS, &after[i - 1])).any(|i| is_one(&after[i..end], phrases))
}

/// Every mention of `name` is a plain statement of this state, such as "Asthma: ruled out" or "No asthma."
pub fn condition(text: &Text, name: &str, status: ConditionStatus) -> bool {
    let Some(state) = state(status) else { return true };
    let places = text.find(name, &text.whole());
    !places.is_empty()
        && places.iter().all(|at| {
            Statement::at(text, at).is_some_and(|s| {
                let kind = usize::from(s.before.last().is_some_and(|t| has(KIND, t)));
                let before = without_patient(&s.before[..s.before.len() - kind]);
                if before.is_empty() { answers(&s.after, state.after) } else { s.after.iter().all(|t| t == "|") && (is_one(before, state.denies) || is_one(before, state.before)) }
            })
        })
}
/// The page may say that a condition is over. Only for a note, so this is not strict.
pub fn over(text: &Text, name: &str) -> bool {
    use ConditionStatus::*;
    text.find(name, &text.whole()).iter().any(|at| {
        let (before, mut after) = sides(text, at);
        // A name at the end of its line is an item of its own; any other sentence may wrap.
        if after.first().is_some_and(|t| t != "\n") {
            after.retain(|t| t != "\n");
        }
        let (b, a) = near(&before, &after);
        let (b, a) = (b.to_vec(), a.to_vec());
        let joined: Vec<String> = before.into_iter().filter(|t| t != "\n").collect();
        let denier = &joined[..joined.len() - usize::from(joined.last().is_some_and(|t| has(KIND, t)))];
        let says = |words: &[String], p: &str| (0..words.len()).any(|i| starts_with(&words[i..], p).is_some() && !weakened_before(&words[..i]));
        [RuledOut, Resolved, InRemission].into_iter().filter_map(state).any(|s| s.after.iter().any(|p| says(&a, p)) || s.before.iter().any(|p| says(&b, p)) || s.denies.iter().any(|p| ends_with(denier, p).is_some_and(|i| !weakened_before(&denier[..i]))))
    })
}

/// One of these words stands in the span and is not denied: not "no anaphylaxis" or "not confirmed".
pub fn said(text: &Text, span: &Range<usize>, words: &[&str]) -> bool {
    !places(text, span, words).is_empty()
}
/// The same, and about the patient: not "mother: anaphylaxis" or "in case of anaphylaxis".
/// A reaction is always in the past, but "previously suspected" does not count as `now`.
pub fn said_of_patient(text: &Text, span: &Range<usize>, words: &[&str], now: bool) -> bool {
    places(text, span, words).iter().map(|at| Place::new(text, at)).any(|p| !p.is_about_others() && !p.is_conditional() && !(now && p.is_past()))
}
fn places(text: &Text, span: &Range<usize>, words: &[&str]) -> Vec<Range<usize>> {
    let stands = |at: &Range<usize>| {
        let (before, after) = (tokens(text.raw(&(span.start..at.start))), tokens(text.raw(&(at.end..span.end.max(at.end)))));
        let next = after.iter().filter(|t| !t.starts_with(is_mark)).take(1).any(|t| has(NEGATIONS, t));
        !weakened_before(&before) && !next && after.first().is_none_or(|t| t != "?")
    };
    words.iter().flat_map(|w| text.find(w, span)).filter(stands).collect()
}

const STOP: &[&str] = &[
    "stop", "stopped", "discontinue", "discontinued", "cease", "ceased", "do not take", "don't take", "avoid", "hentikan", "dihentikan", "berhenti", "setop", "jangan minum", "jangan gunakan", "ngừng", "ngưng", "dừng",
    "không dùng", "không uống", "suspender", "suspenda", "suspendido", "no tomar", "no tome",
];
const STOPPED: &[&str] = &["stop", "stopped", "discontinued", "ceased", "dihentikan", "hentikan", "setop", "ngừng", "ngưng", "dừng", "suspendido", "suspendida"];
const TAKE: &[&str] = &["taking", "using", "the", "your", "medicine", "medication", "drug", "minum", "obat", "uống", "thuốc", "dùng", "tomar", "el", "la", ":"];
const AMOUNT: &[&str] = &["daily", "once", "twice", "times", "a", "day", "x", "per", "sehari", "hari", "kali", "lần", "ngày", "tablet", "tablets", "capsules"];

/// Every mention of the medicine is a plain statement that it is stopped, with nothing after it.
pub fn stops(text: &Text, name: &str) -> bool {
    let amount = |t: &String| t.starts_with(|c: char| c.is_ascii_digit()) || is_unit(t) || has(AMOUNT, t);
    let places = text.find(name, &text.whole());
    !places.is_empty()
        && places.iter().all(|at| {
            Statement::at(text, at).filter(|s| s.alone).is_some_and(|s| {
                let dose = s.after.iter().take_while(|t| amount(t)).count();
                if s.before.is_empty() {
                    return answers(&s.after[dose..], STOPPED);
                }
                let verb = |p: &&str| starts_with(&s.before, p).is_some_and(|n| s.before[n..].iter().all(|t| has(TAKE, t)));
                dose == s.after.len() && STOP.iter().any(verb)
            })
        })
}

const ALLERGY: &[&str] = &["allergy", "allergies", "allergic", "alergi", "alergia", "alergias", "alérgico", "dị ứng", "nkda", "nka"];

/// The sentence says that there are no known allergies, and nothing else.
pub fn no_allergies(text: &Text, at: &Range<usize>) -> bool {
    const NONE: &[&str] = &[
        "no", "nil", "none", "has no", "denies", "denies any", "without", "tidak ada", "tidak memiliki", "tidak mempunyai", "tidak", "tanpa", "menyangkal", "không có", "không", "không ghi nhận", "chưa phát hiện", "chưa ghi nhận", "sin",
        "niega", "no hay", "wala",
    ];
    const DRUG: &[&str] = &["drug", "drugs", "medication", "medications", "medicine", "medicines", "obat", "obat-obatan", "thuốc", "medicamentos"];
    const FOOD: &[&str] = &["food", "foods", "makanan", "thức", "ăn"];
    const MORE: &[&str] = &["known", "history", "of", "or", "and", "/", "to", "any", "riwayat", "terhadap", "yang", "diketahui", "dan", "atau", "tiền", "sử", "bị", "với", "và", "hoặc", "nào", "conocidas", "a"];
    let Some(statement) = Statement::at(text, at) else { return false };
    let words = &statement.words[statement.words.iter().take_while(|t| matches!(t.as_str(), "-" | "–" | "•" | "+" | "|")).count()..];
    let words = &words[..words.iter().rposition(|t| t != "|").map_or(0, |i| i + 1)];
    let of_all = |words: &[String]| words.iter().all(|t| has(DRUG, t) || has(FOOD, t) || has(MORE, t)) && (!words.iter().any(|t| has(FOOD, t)) || words.iter().any(|t| has(DRUG, t)));
    // The words before and after the word for allergies.
    let split = |words: &[String]| (0..words.len()).find_map(|i| ALLERGY.iter().filter_map(|a| starts_with(&words[i..], a)).max().map(|n| (words[..i].to_vec(), words[i + n..].to_vec())));
    let short = |words: &[String]| is_one(words, &["nkda", "nka"]);
    let denied = |words: &[String]| {
        let words = without_patient(words);
        short(words)
            || split(words).is_some_and(|(before, after)| {
                let rest = [&before[..], &after[..]].concat();
                NONE.iter().any(|p| starts_with(&before, p).is_some_and(|n| of_all(&rest[n..])))
            })
    };
    // "Allergies: none known", "Allergies: NKDA", "Allergies: no known drug allergies"
    let answered = words.iter().position(|t| matches!(t.as_str(), ":" | "-" | "–" | "|")).is_some_and(|i| {
        let (label, answer) = (&words[..i], &words[i + 1..]);
        split(label).is_some_and(|(b, a)| of_all(&[b, a].concat()))
            && (denied(answer) || NONE.iter().any(|p| starts_with(answer, p).is_some_and(|n| answer[n..].iter().all(|t| matches!(t.as_str(), "known" | "diketahui")))))
    });
    denied(words) || answered
}

#[cfg(test)]
mod tests {
    use super::*;
    use ConditionStatus::*;

    #[test]
    fn a_state_needs_its_words_next_to_the_name() {
        for (page, status) in [
            ("Epilepsy was ruled out.", RuledOut), ("Epilepsy: excluded", RuledOut), ("| Epilepsy | ruled out |", RuledOut), ("No evidence of epilepsy.", RuledOut), ("No evidence of\nepilepsy", RuledOut),
            ("Patient denies epilepsy", RuledOut), ("The epilepsy has been\nruled out.", RuledOut), ("Epilepsy (resolved)", Resolved), ("Resolved epilepsy.", Resolved), ("Epilepsy, now in remission", InRemission),
            ("Epilepsy in complete remission", InRemission), ("Tidak ada bukti epilepsy", RuledOut), ("Epilepsy sudah disingkirkan", RuledOut), ("Epilepsy: tidak ditemukan", RuledOut), ("Epilepsy sudah sembuh", Resolved),
            ("Epilepsy dalam remisi", InRemission), ("Epilepsy đã được loại trừ", RuledOut), ("Không có dấu hiệu epilepsy", RuledOut), ("Không mắc bệnh epilepsy", RuledOut), ("Epilepsy đã khỏi hẳn", Resolved), ("Epilepsy đang lui bệnh", InRemission),
            ("Diagnosis: Epilepsy ruled out", RuledOut), ("1. Epilepsy: resolved\n2. Asthma", Resolved), ("Seen today. No epilepsy. Next visit in May.", RuledOut), ("| Diagnosis | Status |\n|---|---|\n| Asthma | active |\n| Epilepsy | ruled out |", RuledOut),
            ("# Harbour Clinic\n\n## Diagnoses\n- Asthma, active\n- Epilepsy: ruled out\n\n## Plan\n- Rest", RuledOut), ("**Kesimpulan**\n\nTidak ada epilepsy.", RuledOut), ("Chẩn đoán:\n- Epilepsy: đã loại trừ\n- Hen", RuledOut),
            ("Asthma: active\nEpilepsy: ruled out\nGout: active", RuledOut), ("Dear Dr Example,\n\nEpilepsy was ruled out.\n\nKind regards", RuledOut), ("Epilepsy was ruled out.\n\nEpilepsy: ruled out", RuledOut),
        ] {
            assert!(condition(&Text::new(page), "Epilepsy", status), "{page}");
            assert!(over(&Text::new(page), "Epilepsy"), "{page}");
        }
        let mut wrong = vec![];
        for (page, status) in [
            ("Diagnosis: Epilepsy, active, poorly controlled.", RuledOut), ("Epilepsy", RuledOut), ("Epilepsy not ruled out", RuledOut), ("Epilepsy cannot be ruled out", RuledOut), ("Epilepsy has not been ruled out", RuledOut),
            ("Epilepsy to be ruled out", RuledOut), ("Rule out epilepsy", RuledOut), ("Epilepsy is no longer ruled out", RuledOut), ("Epilepsy ruled out? No", RuledOut), ("Epilepsy | ruled out | no |", RuledOut),
            ("Epilepsy, stroke ruled out", RuledOut), ("Epilepsy; stroke ruled out", RuledOut), ("Epilepsy. Stroke was ruled out.", RuledOut), ("Epilepsy: ruled out stroke", RuledOut), ("Stroke ruled out, epilepsy", RuledOut),
            ("Stroke ruled out | Epilepsy |", RuledOut), ("Stroke resolved epilepsy", Resolved), ("No epilepsy medication was missed", RuledOut), ("There is not no epilepsy", RuledOut), ("No doubt: epilepsy", RuledOut),
            ("Epilepsy\nResolved\nAsthma", Resolved), ("Epilepsy unresolved", Resolved), ("Epilepsy has not resolved", Resolved), ("Epilepsy partially resolved", Resolved), ("Epilepsy until resolved", Resolved), ("Epilepsy resolved, relapsed 2024", Resolved),
            ("Epilepsy no longer in remission", InRemission), ("Epilepsy, never in remission", InRemission), ("Epilepsy remission not achieved", InRemission), ("Epilepsy ~~ruled out~~", RuledOut), ("Epilepsy was ruled out", Resolved),
            ("Epilepsy ruled out 2019.\nEpilepsy, active", RuledOut), ("Epilepsy ruled out 2019. Epilepsy not ruled out 2020.", RuledOut),
            ("Epilepsy belum disingkirkan", RuledOut), ("Epilepsy tidak dapat disingkirkan", RuledOut), ("Epilepsy belum sembuh", Resolved), ("Epilepsy tidak dalam remisi", InRemission), ("Epilepsy aktif", RuledOut),
            // Anything more in the sentence
            ("On salbutamol. No epilepsy since starting the inhaler.", RuledOut), ("No epilepsy at night.", RuledOut), ("No epilepsy since March.", RuledOut), ("No epilepsy in 2019. Seizures since 2021, on valproate.", RuledOut),
            ("Epilepsy was ruled out in 2010 but diagnosed in 2015.", RuledOut), ("No epilepsy at birth; developed at age 5.", RuledOut), ("No epilepsy; seizures since 2021", RuledOut), ("No epilepsy, on valproate", RuledOut), ("No epilepsy (on valproate)", RuledOut),
            ("No epilepsy\nsince starting valproate", RuledOut), ("No epilepsy\n(on valproate)", RuledOut), ("No epilepsy\nSince starting valproate", RuledOut), ("No epilepsy.\nsince starting valproate", RuledOut), ("| Epilepsy | ruled out | 2019 |", RuledOut),
            ("In 2010 epilepsy was ruled out.", RuledOut), ("In 2010: epilepsy ruled out", RuledOut), ("In 2010:\n- Epilepsy ruled out", RuledOut), ("## At birth\n\nNo epilepsy.", RuledOut), ("On treatment:\n- No epilepsy", RuledOut), ("Letter\n\nAt birth\n\nNo epilepsy.", RuledOut),
            ("Letter\nAt birth he had\nNo epilepsy", RuledOut), ("| Diagnosis | Status 2010 |\n|---|---|\n| Epilepsy | ruled out |", RuledOut), ("- At birth\n  - no epilepsy", RuledOut), ("Without medicine: no epilepsy", RuledOut),
            ("Epilepsy was ruled out by EEG", RuledOut), ("Epilepsy resolved with valproate", Resolved), ("Epilepsy in remission on valproate", InRemission), ("Asma: tidak ada epilepsy sejak minum obat", RuledOut), ("Tidak ada epilepsy pada malam hari", RuledOut),
            ("Không có epilepsy từ khi dùng thuốc", RuledOut), ("Epilepsy đã khỏi nhờ thuốc", Resolved),
            // Relatives and other people
            ("Epilepsy, on levetiracetam.\nFamily history: no epilepsy in parents or siblings.", RuledOut), ("Epilepsy since 1998. Without epilepsy and with normal EEG: brother.", RuledOut),
            ("Family history: no epilepsy", RuledOut), ("Family history\n\nNo epilepsy", RuledOut), ("## Family history\n- Asthma\n\n- No epilepsy", RuledOut), ("Family history: father had a stroke.\nNo epilepsy.", RuledOut),
            ("Her mother's epilepsy was ruled out", RuledOut), ("Mother: epilepsy, resolved", Resolved), ("No epilepsy, says the\nhalf-brother", RuledOut), ("Brother:\n- no epilepsy", RuledOut),
            ("| Person | Brother |\n|---|---|\n| Epilepsy | ruled out |", RuledOut), ("Riwayat keluarga: tidak ada epilepsy", RuledOut), ("Ibunya tidak menderita epilepsy", RuledOut), ("Kakak: epilepsy sudah sembuh", Resolved),
            ("Tiền sử gia đình: không có epilepsy", RuledOut), ("Mẹ không mắc bệnh epilepsy", RuledOut), ("Anh trai: epilepsy đã khỏi", Resolved),
            ("Family history:\nMother: asthma\n\nNo epilepsy.", RuledOut),
            // Every mention counts
            ("Epilepsy ruled out 2019.\n\nEpilepsy, on valproate", RuledOut), ("No epilepsy.\n\nKnown epilepsy since 1998", RuledOut),
            // Conditions and the past
            ("If epilepsy is ruled out, stop valproate", RuledOut), ("Once epilepsy is ruled out he may drive", RuledOut), ("In case epilepsy was ruled out", RuledOut), ("Jika epilepsy sudah disingkirkan", RuledOut),
            ("Nếu epilepsy đã được loại trừ", RuledOut), ("Initially epilepsy was ruled out", RuledOut), ("Awalnya epilepsy disingkirkan", RuledOut), ("Ban đầu epilepsy đã được loại trừ", RuledOut),
            ("Epilepsy chưa loại trừ", RuledOut), ("Epilepsy không thể loại trừ", RuledOut), ("Epilepsy cần loại trừ", RuledOut), ("Epilepsy chưa khỏi", Resolved), ("Epilepsy không lui bệnh", InRemission),
        ] {
            if condition(&Text::new(page), "Epilepsy", status) {
                wrong.push(page);
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
        // A family history without the name does not disturb.
        for page in ["## Family history\n- Mother: asthma\n\n## Diagnoses\n- Epilepsy: ruled out", "Family history: asthma.\n\nEpilepsy was ruled out.", "Family Medicine Clinic\nEpilepsy was ruled out"] {
            assert!(condition(&Text::new(page), "Epilepsy", RuledOut), "{page}");
        }
    }

    #[test]
    fn words_about_a_reaction_must_be_about_the_patient() {
        let said = |page: &str, word: &str| {
            let text = Text::new(page);
            said_of_patient(&text, &text.whole(), &[word], true)
        };
        assert!(said("Penicillin (anaphylaxis)", "anaphylaxis"));
        assert!(said("Penicillin, confirmed. Keep out of reach of children.", "confirmed"));
        for (page, word) in [
            ("Penicillin (rash). Mother: anaphylaxis", "anaphylaxis"), ("Penicillin: carry a pen in case of anaphylaxis", "anaphylaxis"), ("Penicillin: rash, confirmed in her sister", "confirmed"), ("Penicillin, previously suspected", "suspected"),
            ("Penicillin: ruam. Ayah: anafilaksis", "anafilaksis"), ("Penicillin: jika anafilaksis, ke IGD", "anafilaksis"), ("Penicillin: phát ban. Mẹ: phản vệ", "phản vệ"), ("Penicillin: nếu phản vệ thì gọi cấp cứu", "phản vệ"),
        ] {
            assert!(!said(page, word), "{page}");
        }
    }

    #[test]
    fn stopping_needs_its_words_next_to_the_name() {
        let stopped = |page: &str| {
            stops(&Text::new(page), "Examplopril")
        };
        for page in [
            "STOP Examplopril", "Stop taking Examplopril 5 mg daily", "- Examplopril 5 mg daily: STOPPED", "Examplopril (discontinued)", "Do not take Examplopril.", "Stop Examplopril 5 mg once daily", "- Examplopril: STOPPED\n\nIf unwell, call us", "Examplopril was stopped.", "## Medicines\n- STOP Examplopril\n- Testamol 5 mg daily",
            "Hentikan Examplopril", "Examplopril dihentikan", "Jangan minum obat Examplopril", "Ngừng thuốc Examplopril", "Examplopril: ngưng",
        ] {
            assert!(stopped(page), "{page}");
        }
        for page in [
            "Examplopril 10 mg once daily", "Do not stop Examplopril", "Never stop taking Examplopril", "STOP Testamol, continue Examplopril", "STOP Testamol. Examplopril 5 mg", "STOP Testamol\nExamplopril 5 mg",
            "Stop Testamol, Examplopril 5 mg daily", "Examplopril 5 mg daily, stop if dizzy", "Examplopril 5 mg daily, STOP Testamol", "Examplopril 5 mg daily, Testamol stopped", "Stop alcohol while on Examplopril", "Stop smoking, take Examplopril",
            "Examplopril: stopped on Monday, start again on Friday", "Stopped Examplopril on Monday, start again on Friday", "Examplopril stopped. Start again on Friday.", "Stop Examplopril\nStart again on Friday", "Stop Examplopril for 3 days", "Stop Examplopril today",
            "Stop Examplopril before the operation", "Examplopril was stopped on 3 May", "Stop Testamol 5 mg and Examplopril", "STOP Examplopril\n\nExamplopril 5 mg daily", "Before the operation:\n- stop Examplopril", "Hentikan Examplopril selama 3 hari",
            "Examplopril dihentikan hari Senin, mulai lagi hari Jumat", "Ngừng Examplopril 3 ngày trước khi mổ", "Ngừng Examplopril thứ hai, dùng lại thứ sáu", "Stop Examplopril if you get a rash", "If you get a rash or a high fever at night, stop Examplopril", "If you get a rash:\n- call us\n- stop Examplopril", "In case of swelling of the face or lips stop Examplopril",
            "Stop Examplopril once stable", "Her mother stopped Examplopril", "Examplopril was stopped by his brother", "Family history\nExamplopril: stopped", "Examplopril was previously stopped", "Examplopril stopped in March, restarted in May",
            "Examplopril stopped in March.\nExamplopril 5 mg restarted", "Hentikan Examplopril jika pusing", "Ayah: Examplopril dihentikan", "Awalnya Examplopril dihentikan", "Examplopril dihentikan, lalu dilanjutkan kembali",
            "Ngừng thuốc Examplopril nếu chóng mặt", "Mẹ ngừng thuốc Examplopril", "Trước đây ngừng Examplopril", "Examplopril: ngưng, sau đó dùng lại", "Do not take more than two Examplopril", "Jangan hentikan Examplopril", "Không ngừng Examplopril", "Đừng ngưng thuốc Examplopril", "Examplopril: tidak dihentikan", "Stop Examplopril?",
        ] {
            assert!(!stopped(page), "{page}");
        }
    }

    #[test]
    fn no_known_allergies_must_be_said() {
        let none = |page: &str, words: &str| {
            let text = Text::new(page);
            let at = text.find_first(words, &[text.whole()]).unwrap();
            no_allergies(&text, &at)
        };
        for words in [
            "No known drug allergies", "Allergies: none", "Allergies: none known", "NKDA", "Denies allergies", "Allergies: no", "Tidak ada riwayat alergi obat", "Allergies: NKDA", "No known drug or food allergies", "Patient has no known allergies.", "Tidak ada alergi.", "Không có dị ứng.", "- No known allergies", "| Allergies | none |", "Alergi obat: tidak ada", "Alergi: tidak ada", "Không có tiền sử dị ứng thuốc", "Dị ứng: không", "Sin alergias",
        ] {
            assert!(none(words, words), "{words}");
        }
        for words in [
            "Allergies: not recorded", "Not asked about allergies", "No change to the list of allergies", "Allergies: no answer", "No smoking. Allergies: Penicillin", "Allergies not known", "Not without allergies", "Belum ditanya soal alergi",
            "No allergies recorded", "No known allergies until 2019", "No known allergies at birth", "No known allergies, reacts to Penicillin", "No known allergies; Penicillin rash", "No known food allergies", "In 2010 no known allergies",
            "Allergies: none since stopping Penicillin", "Allergies: none, see list", "No allergies to cats", "Tidak ada alergi sejak 2019", "Alergi: tidak ada sebelum 2019", "Không có dị ứng trước năm 2019", "Dị ứng: không rõ",
        ] {
            assert!(!none(words, words), "{words}");
        }
        assert!(!none("No known allergies except Penicillin", "No known allergies"));
        assert!(!none("No known allergies?", "No known allergies"));
        for (page, words) in [
            ("Mother: no known allergies", "no known allergies"), ("No known allergies in the family", "No known allergies"), ("Her brother has no known allergies", "Her brother has no known allergies"), ("Family history\nNo known allergies", "No known allergies"),
            ("If the patient has NKDA, give Penicillin", "NKDA"), ("Give Penicillin in case there are really no known allergies", "no known allergies"), ("Previously no known allergies", "no known allergies"),
            ("Ibu: tidak ada alergi", "tidak ada alergi"), ("Jika pasien ini tidak ada alergi", "tidak ada alergi"), ("Sebelumnya tidak ada alergi", "tidak ada alergi"),
            ("Mẹ: không có dị ứng", "không có dị ứng"), ("Nếu bệnh nhân không có dị ứng", "không có dị ứng"), ("Trước đây không có dị ứng", "không có dị ứng"),
        ] {
            assert!(!none(page, words), "{page}");
        }
        assert!(none("Family history: asthma.\n\nNo known allergies", "No known allergies"));
        assert!(!none("No known allergies\nbefore 2019", "No known allergies"));
        assert!(!none("Before 2019:\nNo known allergies", "No known allergies"));
    }
}
