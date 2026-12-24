//! What an app sees before there is an account. The flows themselves are tested in `anamnesis-client`.
use anamnesis_core::model::RecordKind;
use anamnesis_ffi::*;
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering::SeqCst},
    },
};

#[derive(Default)]
struct Store(Mutex<HashMap<String, Vec<u8>>>, AtomicBool);
impl SecureStore for Store {
    fn get(&self, name: String) -> Result<Option<Vec<u8>>, SecureStoreError> {
        if self.1.load(SeqCst) { Err(SecureStoreError::Failed) } else { Ok(self.0.lock().unwrap().get(&name).cloned()) }
    }
    fn set(&self, name: String, value: Vec<u8>) -> Result<(), SecureStoreError> {
        self.0.lock().unwrap().insert(name, value);
        Ok(())
    }
    fn remove(&self, name: String) -> Result<(), SecureStoreError> {
        self.0.lock().unwrap().remove(&name);
        Ok(())
    }
}

#[tokio::test]
async fn before_there_is_an_account() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_str().unwrap().to_owned();
    let store = Arc::new(Store::default());
    let new = |url: &str| AppCore::new(path.clone(), url.into(), store.clone());
    assert!(matches!(new("http://example.org"), Err(AppError::Other { .. })), "not encrypted");

    // A locked keystore is not a lost key.
    store.1.store(true, SeqCst);
    assert!(matches!(new("http://127.0.0.1:9"), Err(AppError::StorageUnavailable { .. })));
    store.1.store(false, SeqCst);
    // Nothing listens on this port.
    let app = new("http://127.0.0.1:9").unwrap();
    assert!(app.state() == SessionState::NoAccount);
    assert!(app.fingerprint().is_none());
    assert!(matches!(app.begin_sign_up().await, Err(AppError::Offline)));
    assert!(matches!(app.sign_out_everywhere_else().await, Err(AppError::PasskeyNeeded)));
    assert!(matches!(app.importer(), Err(AppError::SignedOut)));
    // An empty list would look like "nothing recorded".
    assert!(matches!(app.list(RecordKind::Allergy), Err(AppError::SignedOut)));
    assert!(matches!(app.clinician_summary("2026-03-01".into()), Err(AppError::SignedOut)));
    assert!(matches!(app.export_ips(0), Err(AppError::SignedOut)));
    assert!(matches!(app.ask("Why?".into(), false).await, Err(AppError::SignedOut)));
    assert!(matches!(app.chats(), Err(AppError::SignedOut)));
    assert!(matches!(app.start_chat(), Err(AppError::SignedOut)));
    assert!(matches!(app.pending_approval("x".into()), Ok(None)));
    app.close_chat("x".into());
    assert!(emergency_note("I have chest pain".into()).is_some() && emergency_note("When is my visit?".into()).is_none());
    erase_local_data(path.clone(), store.clone()).unwrap();
}
