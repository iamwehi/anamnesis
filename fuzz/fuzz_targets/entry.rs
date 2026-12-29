#![no_main]
use hl_crypto::entry::{Entry, Header};
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    if let Ok(h) = Header::decode(data) {
        assert_eq!(h.encode(), data);
    }
    if let Ok(e) = hl_schema::cbor::decode(data).map_err(|_| ()).and_then(|v| Entry::from_value(&v).map_err(|_| ())) {
        if let Ok(h) = Header::decode(&e.header) {
            let _ = e.verify_body(&h);
        }
        let _ = e.verify_signature(&[1; 32]);
    }
    let _ = hl_crypto::entry::unpad(data);
});
