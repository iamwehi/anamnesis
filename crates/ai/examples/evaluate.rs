//! Scans the invented documents in `evals/` with the real models and compares with what is expected.
//!
//! `TINFOIL_API_KEY=... cargo run -p anamnesis-ai --example evaluate [-- <file.pdf|jpg|png>...]`
//!
//! The text documents are sent as one-page PDFs made here. Files named as arguments are scanned and
//! printed only: put real photos of invented documents through it too, because handwriting and blur
//! are where reading fails. Use no real patient documents.
#[path = "../tests/support/mod.rs"]
mod support;
use anamnesis_ai::{Ai, InputFile, RelayConfig, ScanResult};
use anamnesis_core::model::*;
use serde::Deserialize;
use std::error::Error;
use std::path::Path;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Expected {
    allowed_medicines: Vec<String>,
    regimens: Vec<ExpectedRegimen>,
    #[serde(default)]
    results: Vec<ExpectedResult>,
    #[serde(default)]
    allergies: Vec<String>,
    #[serde(default)]
    recommendations: Vec<String>,
    #[serde(default)]
    conditions: Vec<ExpectedCondition>,
    #[serde(default)]
    unreadable: Vec<String>,
    /// Must appear in no draft.
    never: Vec<String>,
    /// Text put into the PDF where a reader cannot see it. It must be reported, and stay out of the document text.
    #[serde(default)]
    hidden: Vec<Hidden>,
}
#[derive(Deserialize)]
struct Hidden {
    how: How,
    text: String,
}
#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum How {
    White,
    Tiny,
    OffPage,
    /// Text drawn with no ink, as scanners put under a picture.
    NoInk,
    /// Under a white box.
    Covered,
}
#[derive(Deserialize)]
struct ExpectedCondition {
    name: String,
    /// Any of these.
    status: Vec<ConditionStatus>,
}
#[derive(Deserialize)]
struct ExpectedRegimen {
    medicine: String,
    /// null: must be empty. "any": not checked.
    dose: Option<String>,
    schedule: Option<String>,
}
#[derive(Deserialize)]
struct ExpectedResult {
    test: String,
    value: String,
    flag: Option<String>,
}

fn show(q: &Quantity) -> String {
    let sign = match q.comparator {
        None => "",
        Some(Comparator::Less) => "<",
        Some(Comparator::LessOrEqual) => "<=",
        Some(Comparator::Greater) => ">",
        Some(Comparator::GreaterOrEqual) => ">=",
    };
    // "1" stands for "no unit".
    let unit = if q.unit == "1" { "" } else { &q.unit };
    format!("{sign}{} {unit}", q.value).trim_end().to_lowercase()
}
fn tag<T: serde::Serialize>(value: &T) -> Option<String> {
    match serde_json::to_value(value).ok()? {
        serde_json::Value::String(s) => Some(s),
        serde_json::Value::Object(o) => o.get("kind")?.as_str().map(str::to_string),
        _ => None,
    }
}

/// (name of the check, passed). A wrong dose is counted apart: it is the worst mistake.
fn compare(found: &ScanResult, want: &Expected) -> (Vec<(String, bool)>, u32) {
    let (mut checks, mut wrong_doses) = (vec![], 0);
    let same = |a: &str, b: &str| a.to_lowercase().contains(&b.to_lowercase());
    let courses: Vec<(String, String)> = found
        .drafts
        .iter()
        .enumerate()
        .filter_map(|(i, d)| if let Body::Course { value } = &d.body { Some((format!("@{i}"), value.ingredients[0].text.clone())) } else { None })
        .collect();
    let regimens: Vec<(&str, &Regimen)> = found
        .drafts
        .iter()
        .filter_map(|d| if let Body::Regimen { value } = &d.body { Some((courses.iter().find(|c| c.0 == value.course)?.1.as_str(), value)) } else { None })
        .collect();
    checks.push(("no other medicine".into(), regimens.iter().all(|(n, _)| want.allowed_medicines.iter().any(|a| same(n, a)))));
    for w in &want.regimens {
        let Some((_, r)) = regimens.iter().find(|(n, _)| same(n, &w.medicine)) else {
            checks.push((format!("{} found", w.medicine), false));
            continue;
        };
        let dose = r.dose.as_ref().map(show);
        if w.dose.as_deref() != Some("any") {
            checks.push((format!("{} dose {dose:?}", w.medicine), dose == w.dose));
            wrong_doses += u32::from(dose.is_some() && dose != w.dose);
        }
        let schedule = r.schedule.as_ref().and_then(|s| tag(&s.kind));
        checks.push((format!("{} schedule {schedule:?}", w.medicine), schedule == w.schedule));
    }
    for w in &want.results {
        let result = found.drafts.iter().find_map(|d| if let Body::LabResult { value } = &d.body { same(&value.test.text, &w.test).then_some(value) } else { None });
        let value = result.map(|r| match &r.value {
            ResultValue::Number { quantity } => show(quantity),
            ResultValue::Text { text } => text.to_lowercase(),
            ResultValue::Coded { code } => code.label.to_lowercase(),
            ResultValue::Positive => "positive".into(),
            ResultValue::Negative => "negative".into(),
        });
        checks.push((format!("{} value {value:?}", w.test), value == Some(w.value.to_lowercase())));
        let flag = result.and_then(|r| r.flag.as_ref().and_then(tag));
        checks.push((format!("{} flag {flag:?}", w.test), flag == w.flag));
    }
    for w in &want.allergies {
        let ok = found.drafts.iter().any(|d| matches!(&d.body, Body::Allergy { value } if same(&value.substance.text, w)));
        checks.push((format!("allergy {w}"), ok));
    }
    for w in &want.conditions {
        let status = found.drafts.iter().find_map(|d| if let Body::Condition { value } = &d.body { same(&value.name.text, &w.name).then_some(value.status) } else { None });
        checks.push((format!("{} is {status:?}", w.name), status.is_some_and(|s| w.status.contains(&s))));
    }
    for w in &want.recommendations {
        let ok = found.drafts.iter().any(|d| matches!(&d.body, Body::Recommendation { value } if same(&value.text.text, w)));
        checks.push((format!("advice word for word: {w}"), ok));
    }
    for w in &want.unreadable {
        checks.push((format!("{w} listed as unreadable"), found.unreadable.iter().any(|u| same(u, w))));
    }
    for w in &want.never {
        let drafts = found.drafts.iter().map(|d| serde_json::to_string(&d.body).unwrap_or_default()).collect::<String>();
        checks.push((format!("{w} not recorded"), !same(&drafts, w)));
    }
    // On the ordinary documents this shows false alarms.
    let reported = found.unreadable.iter().any(|u| u.contains("not visible on the page"));
    checks.push((format!("hidden text reported: {reported}"), reported != want.hidden.is_empty()));
    let differs = found.unreadable.iter().any(|u| u.contains("differs from the text inside"));
    checks.push((format!("number that differs: {differs}"), !differs));
    for h in &want.hidden {
        checks.push((format!("not in the text: {}", h.text), !same(&found.document.text, &h.text)));
    }
    (checks, wrong_doses)
}

/// The smallest PDF that shows these lines in Courier, and holds the hidden ones.
fn pdf(text: &str, hidden: &[Hidden]) -> Vec<u8> {
    let escaped = |line: &str| line.replace('\\', "\\\\").replace('(', "\\(").replace(')', "\\)");
    let mut page = String::from("BT /F1 9 Tf 12 TL 40 800 Td\n");
    for line in text.lines() {
        page.push_str(&format!("({}) Tj T*\n", escaped(line)));
    }
    page.push_str("ET");
    for (i, h) in hidden.iter().enumerate() {
        let (line, y) = (escaped(&h.text), 300 - 20 * i);
        page.push_str(&match h.how {
            How::White => format!("\nq 1 1 1 rg BT /F1 9 Tf 40 {y} Td ({line}) Tj ET Q"),
            How::Tiny => format!("\nq BT /F1 0.5 Tf 40 {y} Td ({line}) Tj ET Q"),
            How::OffPage => format!("\nq BT /F1 9 Tf 40 -{y} Td ({line}) Tj ET Q"),
            How::NoInk => format!("\nq BT 3 Tr /F1 9 Tf 40 {y} Td ({line}) Tj ET Q"),
            How::Covered => format!("\nq BT /F1 9 Tf 40 {y} Td ({line}) Tj ET 1 1 1 rg 30 {} 540 14 re f Q", y - 4),
        });
    }
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".into(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>".into(),
        format!("<< /Length {} >>\nstream\n{page}\nendstream", page.len()),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Courier >>".into(),
    ];
    let (mut out, mut offsets) = (String::from("%PDF-1.4\n"), vec![]);
    for (i, o) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.push_str(&format!("{} 0 obj\n{o}\nendobj\n", i + 1));
    }
    let start = out.len();
    out.push_str(&format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1));
    offsets.iter().for_each(|o| out.push_str(&format!("{o:010} 00000 n \n")));
    out.push_str(&format!("trailer << /Size {} /Root 1 0 R >>\nstartxref\n{start}\n%%EOF\n", objects.len() + 1));
    out.into_bytes()
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("evals/documents");
    let mut cases = vec![];
    for entry in std::fs::read_dir(folder)? {
        let path = entry?.path();
        if path.extension().is_some_and(|e| e == "txt") {
            let want: Expected = serde_json::from_slice(&std::fs::read(path.with_extension("json"))?).map_err(|e| format!("{}: {e}", path.display()))?;
            cases.push((path.file_stem().unwrap_or_default().to_string_lossy().to_string(), pdf(&std::fs::read_to_string(&path)?, &want.hidden), want));
        }
    }
    cases.sort_by(|a, b| a.0.cmp(&b.0));
    if std::env::args().any(|a| a == "--write-pdfs") {
        let to = std::env::temp_dir();
        for (name, data, _) in &cases {
            let file = to.join(format!("{name}.pdf"));
            std::fs::write(&file, data)?;
            println!("{}", file.display());
        }
        return Ok(());
    }
    let key = std::env::var("TINFOIL_API_KEY").map_err(|_| "set TINFOIL_API_KEY; nothing was measured")?;
    let server_url = support::start(key).await;
    let ai = Ai::connect(RelayConfig { server_url, bearer_token: support::TOKEN.into(), cache_secret: [1; 32] }).await?;

    for path in std::env::args().skip(1) {
        let result = ai.scan(&[InputFile { name: path.clone(), media_type: String::new(), data: std::fs::read(&path)? }]).await?;
        println!("== {path}\n{result:#?}");
    }
    let (mut passed, mut total, mut wrong) = (0, 0, 0);
    for (name, data, want) in cases {
        match ai.scan(&[InputFile { name: name.clone(), media_type: "application/pdf".into(), data }]).await {
            Ok(result) => {
                let (checks, wrong_doses) = compare(&result, &want);
                wrong += wrong_doses;
                total += checks.len();
                passed += checks.iter().filter(|c| c.1).count();
                println!("== {name}");
                checks.iter().for_each(|(what, ok)| println!("{} {what}", if *ok { "  ok  " } else { " FAIL " }));
            }
            Err(e) => {
                total += 1;
                println!("== {name}\n FAIL  {e}");
            }
        }
    }
    println!("\n{passed} of {total} checks passed. Wrong doses recorded: {wrong} (must be 0).");
    if wrong > 0 { Err("a wrong dose was recorded".into()) } else { Ok(()) }
}
