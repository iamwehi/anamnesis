//! Runs the evaluation set against the real model: before every change of the model or of the prompt.
//!
//!     cargo run -p hl-chat --example eval -- https://SERVER [MODEL] [PART-OF-AN-ID]
//!
//! The server needs a Tinfoil key, and a plan that is large enough. Every prompt has an account of its own, with a
//! made-up record.
#[allow(dead_code)]
#[path = "../evals/check.rs"]
mod check;
use hl_chat::{Config, Enclave};

fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(server) = args.first() else {
        eprintln!("Usage: eval SERVER [MODEL] [PART-OF-AN-ID]");
        return 2.into();
    };
    let mut config = Config::default();
    if let Some(model) = args.get(1) {
        config.model.clone_from(model);
    }
    let part = args.get(2).map_or("", String::as_str);
    let model = Enclave::new(server).expect("the address of the server");
    let (mut asked, mut bad) = (0, 0);
    for p in check::prompts().into_iter().filter(|p| p.id.contains(part)) {
        asked += 1;
        let (answers, wrong) = check::run(&p, &model, &config, |core| {
            let http = hl_core::Http::new(server).expect("the address of the server");
            hl_core::connect(core, &http, server, None).expect("an account for the test");
        });
        if wrong.is_empty() {
            println!("ok    {}: {}", p.id, p.say.join(" / "));
        } else {
            bad += 1;
            println!("WRONG {}: {}\n      {}", p.id, p.say.join(" / "), wrong.join("\n      "));
        }
        // The checker knows some phrases only. A person reads them all.
        answers.iter().for_each(|a| println!("      > {}", a.replace('\n', "\n      > ")));
    }
    println!("{asked} prompts, {bad} wrong, with {}", config.model);
    // One is too many.
    if bad == 0 && asked > 0 { 0.into() } else { 1.into() }
}
