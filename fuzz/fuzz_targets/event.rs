#![no_main]
use hl_schema::{Event, cbor};
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    if let Ok(v) = cbor::decode(data) {
        assert_eq!(cbor::encode(&v), data);
    }
    if let Ok(e) = Event::decode(data) {
        assert_eq!(e.encode(), data);
        let _ = e.validate_for_writing();
    }
});
