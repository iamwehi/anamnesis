use crate::support::*;
use anamnesis_crypto::*;
use anamnesis_protocol::*;
use anamnesis_server::test_support::TestServer;
use futures_util::future::join_all;
use std::time::Duration;

#[tokio::test(flavor = "multi_thread")]
async fn versions_chain_and_come_back_unchanged() {
    let server = TestServer::start().await;
    let account = Account::create(&server).await;
    let (http, device) = (&account.http, &account.device);
    let first = account.version(device, "general", None);
    let second = account.version(device, "general", Some(&first));
    let outcomes = http
        .push(&device.token, vec![first.clone(), second.clone()])
        .await;
    assert_eq!(
        outcomes,
        [
            PushOutcome::Accepted { seq: 1 },
            PushOutcome::Accepted { seq: 2 }
        ]
    );
    let pulled = http.pull(&device.token, 0).await;
    assert!(!pulled.has_more);
    check_chain(&pulled.entries);
    let items: Vec<_> = pulled.entries.into_iter().map(|e| e.item).collect();
    assert_eq!(
        items,
        [
            LogItem::Version {
                sealed: first.clone()
            },
            LogItem::Version {
                sealed: second.clone()
            }
        ]
    );
    // Retries, also of an older version.
    let outcomes = http.push(&device.token, vec![second, first]).await;
    assert_eq!(
        outcomes,
        [
            PushOutcome::Duplicate { seq: 2 },
            PushOutcome::Duplicate { seq: 1 }
        ]
    );
    assert_eq!(http.pull(&device.token, 0).await.entries.len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_current_version_can_be_replaced() {
    let server = TestServer::start().await;
    let account = Account::create(&server).await;
    let (http, device) = (&account.http, &account.device);
    let first = account.version(device, "general", None);
    let second = account.version(device, "general", Some(&first));
    http.push(&device.token, vec![first.clone(), second.clone()])
        .await;
    let current = PushOutcome::Conflict {
        current: second.version_id.clone(),
    };
    let stale = account.version(device, "general", Some(&first));
    assert_eq!(http.push_one(&device.token, &stale).await, current);
    let restart =
        account.version_with(device, "general", None, |h| h.record = first.record.clone());
    assert_eq!(http.push_one(&device.token, &restart).await, current);
    let skipped = account.version_with(device, "general", Some(&second), |h| h.version = 9);
    refused(
        &http.push_one(&device.token, &skipped).await,
        "wrong_version_number",
    );
    let orphan = account.version_with(device, "general", Some(&second), |h| h.record = id());
    refused(
        &http.push_one(&device.token, &orphan).await,
        "unknown_previous",
    );
    let moved = account.version(device, "sensitive", Some(&second));
    refused(
        &http.push_one(&device.token, &moved).await,
        "wrong_collection",
    );
    let reused = account.version_with(device, "general", Some(&second), |h| {
        h.version_id = first.version_id.clone()
    });
    refused(
        &http.push_one(&device.token, &reused).await,
        "version_id_in_use",
    );
    // One bad version does not stop the others.
    let third = account.version(device, "general", Some(&second));
    let outcomes = http.push(&device.token, vec![stale, third]).await;
    assert_eq!(outcomes, [current, PushOutcome::Accepted { seq: 3 }]);
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_current_key_is_accepted() {
    let server = TestServer::start().await;
    let mut account = Account::create(&server).await;
    let sent = account.version(&account.device, "general", None);
    let queued = account.version(&account.device, "general", None);
    account.http.push_one(&account.device.token, &sent).await;
    account.rotate("general").await;
    let (http, device) = (&account.http, &account.device);
    refused(&http.push_one(&device.token, &queued).await, "stale_key");
    let ahead = account.version_with(device, "general", None, |h| h.key_version = 3);
    refused(&http.push_one(&device.token, &ahead).await, "stale_key");
    // A retry of what was stored before the rotation is still a duplicate.
    assert_eq!(
        http.push_one(&device.token, &sent).await,
        PushOutcome::Duplicate { seq: 1 }
    );
    let sealed_again = account.version(device, "general", Some(&sent));
    assert_eq!(
        http.push_one(&device.token, &sealed_again).await,
        PushOutcome::Accepted { seq: 2 }
    );
    let other = account.version(device, "sensitive", None);
    assert_eq!(
        http.push_one(&device.token, &other).await,
        PushOutcome::Accepted { seq: 3 }
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn forged_versions_are_refused() {
    let server = TestServer::start().await;
    let mut account = Account::create(&server).await;
    let other = Account::create(&server).await;
    let second = account.add(PrincipalKind::Device, vec![]).await;
    let (http, device) = (&account.http, &account.device);
    let good = account.version(device, "general", None);
    let flipped = if good.signature.starts_with('A') {
        "B"
    } else {
        "A"
    };
    let bad_signature = SealedVersion {
        signature: format!("{flipped}{}", &good.signature[1..]),
        ..good.clone()
    };
    refused(
        &http.push_one(&device.token, &bad_signature).await,
        "bad_signature",
    );
    let changed_header = SealedVersion {
        record: id(),
        ..good.clone()
    };
    refused(
        &http.push_one(&device.token, &changed_header).await,
        "bad_signature",
    );
    let padded = SealedVersion {
        ciphertext: format!("{}=", good.ciphertext),
        ..good.clone()
    };
    refused(&http.push_one(&device.token, &padded).await, "malformed");
    // Someone else's version.
    refused(&http.push_one(&second.token, &good).await, "wrong_author");
    refused(
        &http.push_one(&other.device.token, &good).await,
        "wrong_account",
    );
    let foreign = other.version(&other.device, "general", None);
    refused(
        &http.push_one(&device.token, &foreign).await,
        "wrong_account",
    );
    assert!(http.pull(&device.token, 0).await.entries.is_empty());
    let many = PushRequest {
        versions: vec![good; 101],
    };
    http.post("/versions", &device.token, &many)
        .await
        .fails(400, "too_many_versions");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_stays_inside_its_grants() {
    let server = TestServer::start().await;
    let mut account = Account::create(&server).await;
    let writer = account
        .add(
            PrincipalKind::Agent,
            vec![grant("general", Access::ReadAndPropose)],
        )
        .await;
    let reader = account
        .add(PrincipalKind::Agent, vec![grant("general", Access::Read)])
        .await;
    let (http, device) = (&account.http, &account.device);
    let open = account.version(device, "general", None);
    let secret = account.version(device, "sensitive", None);
    let last = account.version(device, "general", None);
    http.push(
        &device.token,
        vec![secret.clone(), open.clone(), last.clone()],
    )
    .await;

    let pulled = http.pull(&reader.token, 0).await;
    assert_eq!(
        pulled.entries.iter().map(|e| e.seq).collect::<Vec<_>>(),
        [2, 3]
    );
    let page: PullResponse = http
        .get("/versions?after=0&limit=1", &reader.token)
        .await
        .ok();
    assert_eq!((page.entries.len(), page.has_more), (1, true));

    refused(
        &http
            .push_one(
                &reader.token,
                &account.version(&reader, "general", Some(&open)),
            )
            .await,
        "not_granted",
    );
    refused(
        &http
            .push_one(&writer.token, &account.version(&writer, "sensitive", None))
            .await,
        "not_granted",
    );
    // A record of another collection may not be taken over, and its current version is not disclosed.
    let takeover = account.version(&writer, "general", Some(&secret));
    refused(
        &http.push_one(&writer.token, &takeover).await,
        "wrong_collection",
    );
    // `previous` from another record.
    let crossed = account.version_with(&writer, "general", Some(&open), |h| {
        h.previous = Some(last.version_id.clone())
    });
    assert_eq!(
        http.push_one(&writer.token, &crossed).await,
        PushOutcome::Conflict {
            current: open.version_id.clone()
        }
    );
    let crossed = account.version_with(&writer, "general", None, |h| {
        h.previous = Some(last.version_id.clone())
    });
    refused(
        &http.push_one(&writer.token, &crossed).await,
        "unknown_previous",
    );

    // A device can build on the current version whoever wrote it, even a principal revoked since.
    let proposal = account.version(&writer, "general", Some(&open));
    assert_eq!(
        http.push_one(&writer.token, &proposal).await,
        PushOutcome::Accepted { seq: 4 }
    );
    account.revoke(&writer.id).await;
    let repaired = account.version(&account.device, "general", Some(&proposal));
    assert_eq!(
        account
            .http
            .push_one(&account.device.token, &repaired)
            .await,
        PushOutcome::Accepted { seq: 5 }
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn concurrent_pushes_keep_one_gapless_chain() {
    let server = TestServer::start().await;
    let mut account = Account::create(&server).await;
    let second = account.add(PrincipalKind::Device, vec![]).await;
    let base = account.version(&account.device, "general", None);
    account.http.push_one(&account.device.token, &base).await;
    let mut tasks = Vec::new();
    for index in 0..40 {
        let author = if index % 2 == 0 {
            &account.device
        } else {
            &second
        };
        // Everyone fights for one record and also adds a record of their own.
        let versions = vec![
            account.version(author, "general", Some(&base)),
            account.version(author, "sensitive", None),
        ];
        let (http, token) = (account.http.clone(), author.token.clone());
        tasks.push(tokio::spawn(
            async move { http.push(&token, versions).await },
        ));
    }
    let mut seqs = vec![1];
    let mut winners = 0;
    for task in tasks {
        let outcomes = task.await.unwrap();
        match &outcomes[0] {
            PushOutcome::Accepted { seq } => {
                winners += 1;
                seqs.push(*seq);
            }
            other => assert!(matches!(other, PushOutcome::Conflict { .. }), "{other:?}"),
        }
        let PushOutcome::Accepted { seq } = outcomes[1] else {
            panic!("{:?}", outcomes[1])
        };
        seqs.push(seq);
    }
    assert_eq!(winners, 1);
    seqs.sort_unstable();
    assert_eq!(seqs, (1..=42).collect::<Vec<u64>>());
    check_chain(&account.http.pull(&account.device.token, 0).await.entries);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_retry_that_races_itself_is_stored_once() {
    let server = TestServer::start().await;
    let account = Account::create(&server).await;
    let version = account.version(&account.device, "general", None);
    let outcomes =
        join_all((0..20).map(|_| account.http.push_one(&account.device.token, &version))).await;
    assert_eq!(
        outcomes
            .iter()
            .filter(|o| **o == PushOutcome::Accepted { seq: 1 })
            .count(),
        1
    );
    assert_eq!(
        outcomes
            .iter()
            .filter(|o| **o == PushOutcome::Duplicate { seq: 1 })
            .count(),
        19
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_accepted_after_a_revocation() {
    let server = TestServer::start().await;
    let mut account = Account::create(&server).await;
    let agent = account
        .add(
            PrincipalKind::Agent,
            vec![grant("general", Access::ReadAndPropose)],
        )
        .await;
    let pushes: Vec<_> = (0..20)
        .map(|_| PushRequest {
            versions: vec![account.version(&agent, "general", None)],
        })
        .collect();
    let push_all = join_all(
        pushes
            .iter()
            .map(|p| account.http.post("/versions", &agent.token, p)),
    );
    // As a client does: with the end of the log, and again if the agent was faster.
    let revoke = async {
        loop {
            let revocation = account.revocation_at(&agent.id, account.head().await);
            let update = account.next_update(vec![], vec![revocation], vec![]);
            let reply = account.send(&update).await;
            if reply.status.is_success() {
                break;
            }
            reply.fails(409, "stale_revocation");
        }
    };
    let (replies, ()) = tokio::join!(push_all, revoke);
    let accepted = replies.iter().filter(|r| r.status.is_success()).count();
    for reply in replies.iter().filter(|r| !r.status.is_success()) {
        reply.fails(401, "principal_revoked");
    }
    assert_eq!(
        account
            .http
            .pull(&account.device.token, 0)
            .await
            .entries
            .len(),
        accepted
    );
    let late = "SELECT count(*) FROM log l JOIN principals p ON p.id = l.author WHERE l.uploaded_at > p.revoked_at";
    let (late,): (i64,) = sqlx::query_as(late)
        .fetch_one(server.database())
        .await
        .unwrap();
    assert_eq!(late, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn permanent_deletion_leaves_proof_but_no_ciphertext() {
    let server = TestServer::start().await;
    let mut account = Account::create(&server).await;
    let agent = account
        .add(
            PrincipalKind::Agent,
            vec![grant("general", Access::ReadAndPropose)],
        )
        .await;
    let (http, device) = (&account.http, &account.device);
    let kept = account.version(device, "general", None);
    let first = account.version(device, "general", None);
    let second = account.version(&agent, "general", Some(&first));
    http.push(&device.token, vec![first.clone(), kept.clone()])
        .await;
    assert_eq!(
        http.push_one(&agent.token, &second).await,
        PushOutcome::Accepted { seq: 3 }
    );

    let tombstone = account.tombstone(device, &first);
    let forged = Tombstone {
        signature: kept.signature.clone(),
        ..tombstone.clone()
    };
    http.post("/tombstones", &device.token, &forged)
        .await
        .fails(400, "bad_tombstone");
    let unknown = account.tombstone(device, &account.version(device, "general", None));
    http.post("/tombstones", &device.token, &unknown)
        .await
        .fails(404, "not_found");
    let elsewhere = SealedVersion {
        collection: "sensitive".into(),
        ..first.clone()
    };
    http.post(
        "/tombstones",
        &device.token,
        &account.tombstone(device, &elsewhere),
    )
    .await
    .fails(404, "not_found");

    let entry: LogEntry = http
        .post("/tombstones", &device.token, &tombstone)
        .await
        .ok();
    assert_eq!(
        (entry.seq, &entry.item),
        (
            4,
            &LogItem::Deleted {
                tombstone: tombstone.clone()
            }
        )
    );
    assert_eq!(
        http.post("/tombstones", &device.token, &tombstone)
            .await
            .ok::<LogEntry>(),
        entry
    );

    let entries = http.pull(&device.token, 0).await.entries;
    check_chain(&entries);
    for (index, original, author) in [(0, &first, &device.secret), (2, &second, &agent.secret)] {
        let LogItem::Purged { purged } = &entries[index].item else {
            panic!("{:?}", entries[index])
        };
        assert_eq!(purged, &purge_version(original).unwrap());
        verify_purged(purged, &author.sign_public()).unwrap();
    }
    assert_eq!(entries[1].item, LogItem::Version { sealed: kept });
    let (left,): (i64,) =
        sqlx::query_as("SELECT count(*) FROM log WHERE record = $1 AND ciphertext IS NOT NULL")
            .bind(&first.record)
            .fetch_one(server.database())
            .await
            .unwrap();
    assert_eq!(left, 0);

    // Late retries and new versions.
    assert_eq!(
        http.push_one(&device.token, &first).await,
        PushOutcome::Duplicate { seq: 1 }
    );
    refused(
        &http
            .push_one(
                &device.token,
                &account.version(device, "general", Some(&second)),
            )
            .await,
        "deleted",
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn large_logs_come_in_pages() {
    let server = TestServer::start().await;
    let account = Account::create(&server).await;
    let (http, device) = (&account.http, &account.device);
    let big = |size: usize| {
        let header = VersionHeader::from(&account.version(device, "general", None));
        seal_version(
            header,
            &account.keys["general"][0],
            &device.secret,
            &vec![1; size],
        )
        .unwrap()
    };
    for _ in 0..3 {
        let outcomes = http
            .push(&device.token, (0..5).map(|_| big(900_000)).collect())
            .await;
        assert!(
            outcomes
                .iter()
                .all(|o| matches!(o, PushOutcome::Accepted { .. })),
            "{outcomes:?}"
        );
    }
    refused(
        &http.push_one(&device.token, &big(1_100_000)).await,
        "too_large",
    );
    let mut entries = Vec::new();
    let mut pages = 0;
    loop {
        let page = http.pull(&device.token, entries.len() as u64).await;
        entries.extend(page.entries);
        pages += 1;
        if !page.has_more {
            break;
        }
    }
    assert_eq!((entries.len(), pages), (15, 2));
    check_chain(&entries);
}

#[tokio::test(flavor = "multi_thread")]
async fn storage_is_limited_and_freed_by_deletion() {
    let server = TestServer::start_with(|c| c.account_storage_bytes = 2500).await;
    let account = Account::create(&server).await;
    let (http, device) = (&account.http, &account.device);
    let versions: Vec<_> = (0..3)
        .map(|_| account.version(device, "general", None))
        .collect();
    let outcomes = http.push(&device.token, versions.clone()).await;
    refused(&outcomes[2], "storage_full");
    crate::blobs::put(http, &device.token, "b", "general", vec![1; 600])
        .await
        .fails(507, "storage_full");
    assert_eq!(crate::blobs::objects(&server), 0);
    http.post(
        "/tombstones",
        &device.token,
        &account.tombstone(device, &versions[0]),
    )
    .await
    .ok::<LogEntry>();
    assert!(matches!(
        http.push_one(&device.token, &versions[2]).await,
        PushOutcome::Accepted { .. }
    ));
}

/// A stolen phone cannot make the log endless, neither itself nor with agents that it connects.
#[tokio::test(flavor = "multi_thread")]
async fn the_log_grows_only_so_much_in_a_day() {
    let server = TestServer::start_with(|config| {
        config.limits.log_entries_per_day = 5;
        config.limits.log_bytes_per_day = 10_000;
    })
    .await;
    let mut account = Account::create(&server).await;
    let phone = account.add(PrincipalKind::Device, vec![]).await;
    let grants = || vec![grant("general", Access::ReadAndPropose)];
    let one = account.add(PrincipalKind::Agent, grants()).await;
    let two = account.add(PrincipalKind::Agent, grants()).await;
    let http = account.http.clone();
    let accepted = |outcomes: &[PushOutcome]| {
        let fits = |o: &&PushOutcome| matches!(o, PushOutcome::Accepted { .. });
        let count = outcomes.iter().filter(fits).count();
        for outcome in &outcomes[count..] {
            refused(outcome, "daily_limit");
        }
        count
    };
    // Whatever the time is now, all of this is on one day.
    let day = 24 * 60 * 60 * 1000;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap();
    let to_next_day = day - now.as_millis() as u64 % day;
    if to_next_day < 600_000 {
        server.advance_clock(Duration::from_millis(to_next_day));
    }

    let mine: Vec<_> = (0..7)
        .map(|_| account.version(&account.device, "general", None))
        .collect();
    assert_eq!(
        accepted(&http.push(&account.device.token, mine[..3].to_vec()).await),
        3
    );
    // What is there already costs nothing. The rest is accepted in part.
    let again = http.push(&account.device.token, mine.clone()).await;
    assert!(
        again[..3]
            .iter()
            .all(|o| matches!(o, PushOutcome::Duplicate { .. }))
    );
    assert_eq!(accepted(&again[3..]), 2);
    // Another phone has its own allowance, all agents share one.
    let theirs: Vec<_> = (0..2)
        .map(|_| account.version(&phone, "general", None))
        .collect();
    assert_eq!(accepted(&http.push(&phone.token, theirs).await), 2);
    for (agent, sent, fits) in [(&one, 3, 3), (&two, 3, 2), (&one, 1, 0)] {
        let versions = (0..sent)
            .map(|_| account.version(agent, "general", None))
            .collect();
        assert_eq!(accepted(&http.push(&agent.token, versions).await), fits);
    }
    // By size: each of these takes 4 KiB or a little more.
    let long = |n: usize| {
        let mut version = account.version(&phone, "general", None);
        let key = account.keys["general"].last().unwrap();
        let header = VersionHeader {
            account: version.account.clone(),
            collection: "general".into(),
            record: version.record.clone(),
            version: 1,
            version_id: version.version_id.clone(),
            previous: None,
            key_version: 1,
            author: phone.id.clone(),
        };
        version = seal_version(header, key, &phone.secret, &vec![b'x'; n]).unwrap();
        version
    };
    let outcomes = http
        .push(&phone.token, vec![long(4000), long(4000), long(4000)])
        .await;
    assert_eq!(accepted(&outcomes), 1);

    // The owner can still clear up.
    let tombstone = account.tombstone(&account.device, &mine[0]);
    http.post("/tombstones", &account.device.token, &tombstone)
        .await
        .ok::<LogEntry>();

    server.advance_clock(Duration::from_millis(day));
    let session: Session = http
        .login(&account.device.id, &account.device.secret)
        .await
        .ok();
    assert_eq!(
        accepted(&http.push(&session.token, mine[5..].to_vec()).await),
        2
    );
    check_chain(&http.pull(&session.token, 0).await.entries);
}
