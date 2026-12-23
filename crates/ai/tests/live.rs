//! Needs the network; the second test also needs TINFOIL_API_KEY and costs a little.
//! `cargo test -p anamnesis-ai --test live -- --ignored`
mod support;
use anamnesis_ai::{Ai, AiError, RelayConfig};
use anamnesis_core::model::*;

async fn connect(key: &str) -> Ai {
    let server_url = support::start(key.into()).await;
    Ai::connect(RelayConfig { server_url, bearer_token: support::TOKEN.into(), cache_secret: [9; 32] }).await.expect("the enclave verifies through both relays")
}
fn allergy() -> Record {
    let id = "b0000000-0000-4000-8000-000000000001".to_string();
    let source = Source { kind: SourceKind::Myself, person: None, confidence: None };
    let substance = Term { text: "Examplicillin".into(), language: None, codes: vec![] };
    Record {
        envelope: Envelope { version_id: id.clone(), recorded_by: id.clone(), id, collection: Collection::General, version: 1, previous: None, recorded_at: 0, first_recorded_at: 0, source, state: RecordState::Confirmed, documents: vec![], note: None },
        body: Body::Allergy { value: Allergy { substance, kind: ReactionKind::Allergy, reaction: None, severity: Severity::Unknown, certainty: Certainty::Confirmed, first_seen: None, status: ActiveStatus::Active } },
    }
}

/// The whole sealed path up to the key check, without a key.
#[tokio::test]
#[ignore = "needs the network"]
async fn a_verified_enclave_refuses_a_false_key() {
    let ai = connect("not-a-key").await;
    let error = ai.ask("What am I allergic to?", &[allergy()], &"2026-06-15".into()).await.unwrap_err();
    assert!(matches!(error, AiError::SignedOut), "{error}");
}

#[tokio::test]
#[ignore = "needs TINFOIL_API_KEY"]
async fn a_question_is_answered() {
    let key = std::env::var("TINFOIL_API_KEY").expect("set TINFOIL_API_KEY");
    let answer = connect(&key).await.ask("What am I allergic to?", &[allergy()], &"2026-06-15".into()).await.unwrap();
    assert!(answer.text.contains("Examplicillin"), "{}", answer.text);
    assert_eq!(answer.cites, ["b0000000-0000-4000-8000-000000000001"]);
}
