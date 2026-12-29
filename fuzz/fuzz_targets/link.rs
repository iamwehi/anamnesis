#![no_main]
use hl_core::AppRequest;

const START: &str = "anamnesis://connect/";

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    // As text, and as the bytes inside a link, which random text would hardly ever hit.
    let inside = format!("{START}{}", hl_schema::base64url::encode(data));
    for text in [String::from_utf8_lossy(data).into_owned(), inside] {
        if let Ok(request) = AppRequest::read(&text) {
            assert!(!request.name.trim().is_empty() && !request.collections.contains("chat"));
            assert!(AppRequest::read(&request.link()).is_ok_and(|again| again == request));
        }
    }
});
