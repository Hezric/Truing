//! Inference slice tests: persistent cache, bidirectional decisions, adapters.

pub use truing::*;

use cache::{DiskCache, Disposition, Exemption, content_key, disposition, disposition_for};
use engine::{
    BackendAnswer, BackendConfig, BackendKind, CalibrationStats, Choice, Decision, DecisionBackend,
    DecisionClient, EngineError, GoldCase, HttpResponse, HttpTransport, Outcome, ProbabilityKind,
    UreqTransport, evaluate_with_cache, exit_code,
};
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

fn test_profile() -> Profile<'static> {
    Profile {
        model_sha256: [5; 32],
        revision: "test-v1",
    }
}

fn test_rule() -> Rule {
    Rule {
        id: "tone".into(),
        semantics: "plain language".into(),
    }
}

fn test_slice(line: usize, state: &str) -> Slice {
    Slice {
        path: "demo.md".into(),
        line,
        state: state.into(),
    }
}

struct Probe {
    calls: usize,
}

impl Engine for Probe {
    fn infer(&mut self, _rule: &Rule, state: &str) -> Result<Verdict, String> {
        self.calls += 1;
        Ok(if state.contains("bad") {
            Verdict::Violation
        } else {
            Verdict::Pass
        })
    }
}

#[derive(Default)]
struct CaptureResults {
    inner: HashMap<Key, Verdict>,
    lookups: RefCell<Vec<Key>>,
    stores: RefCell<Vec<Key>>,
}

impl Results for CaptureResults {
    fn lookup(&self, key: &Key) -> Result<Option<Verdict>, String> {
        self.lookups.borrow_mut().push(*key);
        Ok(self.inner.get(key).copied())
    }

    fn store(&mut self, key: Key, verdict: Verdict) -> Result<(), String> {
        self.stores.borrow_mut().push(key);
        self.inner.insert(key, verdict);
        Ok(())
    }
}

fn native_answer(choice: Choice, probability: Option<f64>) -> BackendAnswer {
    BackendAnswer {
        choice,
        probability,
        kind: ProbabilityKind::NativeDecision,
    }
}

fn chat_answer(choice: Choice) -> BackendAnswer {
    BackendAnswer {
        choice,
        probability: None,
        kind: ProbabilityKind::UncalibratedChat,
    }
}

#[derive(Default)]
struct MockState {
    calls: Vec<(String, String, bool)>,
    responses: VecDeque<Result<BackendAnswer, EngineError>>,
}

#[derive(Clone)]
struct SharedMock(Arc<Mutex<MockState>>);

impl SharedMock {
    fn new(responses: Vec<Result<BackendAnswer, EngineError>>) -> Self {
        Self(Arc::new(Mutex::new(MockState {
            calls: Vec::new(),
            responses: responses.into(),
        })))
    }

    fn calls(&self) -> Vec<(String, String, bool)> {
        self.0.lock().unwrap().calls.clone()
    }

    fn push(&self, response: Result<BackendAnswer, EngineError>) {
        self.0.lock().unwrap().responses.push_back(response);
    }
}

impl DecisionClient for SharedMock {
    fn answer(
        &mut self,
        rule: &Rule,
        state: &str,
        flipped: bool,
    ) -> Result<BackendAnswer, EngineError> {
        let mut guard = self.0.lock().unwrap();
        guard
            .calls
            .push((rule.id.clone(), state.to_string(), flipped));
        guard
            .responses
            .pop_front()
            .unwrap_or_else(|| Err(EngineError::Unavailable("mock exhausted".into())))
    }
}

type Request = (String, Vec<(String, String)>, String, Duration);
#[derive(Default)]
struct TransportState {
    requests: Vec<Request>,
    responses: VecDeque<Result<HttpResponse, String>>,
}

#[derive(Clone, Default)]
struct MockTransport(Arc<Mutex<TransportState>>);

impl MockTransport {
    fn new(responses: Vec<Result<HttpResponse, String>>) -> Self {
        Self(Arc::new(Mutex::new(TransportState {
            requests: Vec::new(),
            responses: responses.into(),
        })))
    }

    fn requests(&self) -> Vec<Request> {
        self.0.lock().unwrap().requests.clone()
    }
}

impl HttpTransport for MockTransport {
    fn post_json(
        &mut self,
        url: &str,
        headers: &[(String, String)],
        body: &str,
        timeout: Duration,
    ) -> Result<HttpResponse, String> {
        let mut guard = self.0.lock().unwrap();
        guard
            .requests
            .push((url.to_string(), headers.to_vec(), body.to_string(), timeout));
        guard
            .responses
            .pop_front()
            .unwrap_or_else(|| Err("mock transport exhausted".into()))
    }
}

fn ok_json(body: &str) -> Result<HttpResponse, String> {
    Ok(HttpResponse {
        status: 200,
        body: body.to_string(),
    })
}

#[test]
fn content_key_matches_profile_and_ignores_display_location() {
    let profile = test_profile();
    let rule = test_rule();
    let mut capture = CaptureResults::default();
    let mut engine = Probe { calls: 0 };

    let first = profile
        .check(
            &rule,
            Slice {
                path: "a.md".into(),
                line: 1,
                state: "same".into(),
            },
            &mut capture,
            &mut engine,
        )
        .unwrap();
    assert!(!first.cached);
    let expected = content_key(&profile, &rule, "same");
    assert_eq!(capture.lookups.borrow()[0], expected);
    assert_eq!(capture.stores.borrow()[0], expected);

    let moved = profile
        .check(
            &rule,
            Slice {
                path: "other/b.md".into(),
                line: 42,
                state: "same".into(),
            },
            &mut capture,
            &mut engine,
        )
        .unwrap();
    assert!(moved.cached);
    assert_eq!(moved.slice.line, 42);
    assert_eq!(engine.calls, 1);

    assert_ne!(content_key(&profile, &rule, "different state"), expected);
    let other_id = Rule {
        id: "other".into(),
        semantics: rule.semantics.clone(),
    };
    assert_ne!(content_key(&profile, &other_id, "same"), expected);
    let other_semantics = Rule {
        id: rule.id.clone(),
        semantics: "different semantics".into(),
    };
    assert_ne!(content_key(&profile, &other_semantics, "same"), expected);
    let mut revised = Profile {
        model_sha256: profile.model_sha256,
        revision: "test-v2",
    };
    assert_ne!(content_key(&revised, &rule, "same"), expected);
    revised.model_sha256[0] = 6;
    assert_ne!(content_key(&revised, &rule, "same"), expected);
}

#[test]
fn normalized_cache_hit_skips_backend() {
    let dir = tempfile::tempdir().unwrap();
    let mut cache = DiskCache::open(dir.path().join("cache")).unwrap();
    let profile = test_profile();
    let rule = test_rule();
    let first = evaluate_with_cache(
        &profile,
        &rule,
        &test_slice(1, "Alpha\nBeta"),
        0.8,
        None,
        &mut cache,
        || {
            Ok::<SharedMock, EngineError>(SharedMock::new(vec![Ok(native_answer(
                Choice::Pass,
                Some(0.9),
            ))]))
        },
    )
    .unwrap();
    assert!(!first.cached);
    let hit = evaluate_with_cache(
        &profile,
        &rule,
        &test_slice(7, "\u{feff}Alpha\r\nBeta"),
        0.8,
        None,
        &mut cache,
        || -> Result<SharedMock, EngineError> {
            panic!("normalized hit must not construct a backend")
        },
    )
    .unwrap();
    assert!(hit.cached);
    assert_eq!(hit.decision, Decision::Pass);
    let trailing_newline = evaluate_with_cache(
        &profile,
        &rule,
        &test_slice(8, "Alpha\nBeta\n"),
        0.8,
        None,
        &mut cache,
        || {
            Ok::<SharedMock, EngineError>(SharedMock::new(vec![Ok(native_answer(
                Choice::Pass,
                Some(0.9),
            ))]))
        },
    )
    .unwrap();
    assert!(
        !trailing_newline.cached,
        "trailing newline changes submitted content"
    );
}

#[test]
fn evaluate_submits_one_normalized_bom_and_keeps_double_bom_key_separate() {
    let mut cache = HashMap::new();
    let profile = test_profile();
    let rule = test_rule();
    let double = SharedMock::new(vec![Ok(native_answer(Choice::Pass, Some(0.9)))]);
    let first = evaluate_with_cache(
        &profile,
        &rule,
        &test_slice(1, "\u{feff}\u{feff}Alpha\r\nBeta"),
        0.8,
        None,
        &mut cache,
        || Ok::<_, EngineError>(double.clone()),
    )
    .unwrap();
    assert!(!first.cached);
    assert_eq!(double.calls()[0].1, "\u{feff}Alpha\nBeta");
    let plain = SharedMock::new(vec![Ok(native_answer(Choice::Pass, Some(0.9)))]);
    let second = evaluate_with_cache(
        &profile,
        &rule,
        &test_slice(2, "Alpha\nBeta"),
        0.8,
        None,
        &mut cache,
        || Ok::<_, EngineError>(plain.clone()),
    )
    .unwrap();
    assert!(!second.cached);
    assert_eq!(plain.calls()[0].1, "Alpha\nBeta");
}

#[test]
fn disk_cache_singleflight_coalesces_concurrent_misses() {
    let dir = tempfile::tempdir().unwrap();
    let cache_path = dir.path().join("cache");
    let barrier = Arc::new(std::sync::Barrier::new(2));
    let calls = Arc::new(AtomicUsize::new(0));
    let rule = test_rule();
    let slice = test_slice(1, "shared concurrent state");
    let mut handles = Vec::new();
    for _ in 0..2 {
        let barrier = barrier.clone();
        let calls = calls.clone();
        let cache_path = cache_path.clone();
        let rule = rule.clone();
        let slice = slice.clone();
        handles.push(thread::spawn(move || {
            let mut cache = DiskCache::open(cache_path).unwrap();
            let profile = test_profile();
            barrier.wait();
            let started = std::time::Instant::now();
            let result =
                evaluate_with_cache(&profile, &rule, &slice, 0.8, None, &mut cache, || {
                    calls.fetch_add(1, Ordering::SeqCst);
                    thread::sleep(Duration::from_millis(80));
                    Ok::<SharedMock, EngineError>(SharedMock::new(vec![Ok(native_answer(
                        Choice::Pass,
                        Some(0.9),
                    ))]))
                })
                .unwrap();
            (result, started.elapsed())
        }));
    }
    let results: Vec<_> = handles
        .into_iter()
        .map(|handle| handle.join().unwrap())
        .collect();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        results.iter().filter(|(result, _)| result.cached).count(),
        1
    );
    assert_eq!(
        results.iter().filter(|(result, _)| !result.cached).count(),
        1
    );
    assert!(
        results
            .iter()
            .all(|(result, _)| result.decision == Decision::Pass)
    );
    assert!(
        results
            .iter()
            .any(|(_, elapsed)| *elapsed >= Duration::from_millis(60))
    );
}

#[test]
fn disk_cache_rebinds_lines_across_header_insertion() {
    let dir = tempfile::tempdir().unwrap();
    let mut cache = DiskCache::open(dir.path().join("cache")).unwrap();
    let profile = test_profile();
    let rule = test_rule();
    let mut probe = Probe { calls: 0 };
    let slice = |line: usize, state: &str| Slice {
        path: "doc.md".into(),
        line,
        state: state.into(),
    };

    for (line, state) in [(1, "good one"), (2, "bad two"), (3, "good three")] {
        let finding = profile
            .check(&rule, slice(line, state), &mut cache, &mut probe)
            .unwrap();
        assert!(!finding.cached);
    }
    assert_eq!(probe.calls, 3);

    // Insert a header at line 1; unchanged following slices keep their verdicts.
    let edited = [
        (1, "brand new header"),
        (2, "good one"),
        (3, "bad two"),
        (4, "good three"),
    ];
    let mut findings = Vec::new();
    for (line, state) in edited {
        let finding = profile
            .check(&rule, slice(line, state), &mut cache, &mut probe)
            .unwrap();
        findings.push((
            finding.slice.line,
            finding.slice.state.clone(),
            finding.verdict,
            finding.cached,
        ));
    }
    assert_eq!(probe.calls, 4);
    assert_eq!(
        findings,
        vec![
            (1, "brand new header".to_string(), Verdict::Pass, false),
            (2, "good one".to_string(), Verdict::Pass, true),
            (3, "bad two".to_string(), Verdict::Violation, true),
            (4, "good three".to_string(), Verdict::Pass, true),
        ]
    );

    // Reopen the on-disk cache and rename/relocate the file: still zero inference.
    drop(cache);
    let mut reopened = DiskCache::open(dir.path().join("cache")).unwrap();
    for (line, state) in edited {
        let finding = profile
            .check(
                &rule,
                Slice {
                    path: "moved/other.md".into(),
                    line: line + 10,
                    state: state.into(),
                },
                &mut reopened,
                &mut probe,
            )
            .unwrap();
        assert!(finding.cached);
        assert_eq!(finding.slice.line, line + 10);
    }
    assert_eq!(probe.calls, 4);
}

#[test]
fn disk_cache_atomic_roundtrip_and_corruption_fail_closed() {
    let dir = tempfile::tempdir().unwrap();
    let mut cache = DiskCache::open(dir.path().join("nested/cache")).unwrap();
    let key = [9u8; 32];
    assert_eq!(cache.lookup(&key).unwrap(), None);

    cache.store(key, Verdict::Pass).unwrap();
    assert_eq!(cache.lookup(&key).unwrap(), Some(Verdict::Pass));
    cache.store(key, Verdict::Violation).unwrap();
    assert_eq!(
        DiskCache::open(dir.path().join("nested/cache"))
            .unwrap()
            .lookup(&key)
            .unwrap(),
        Some(Verdict::Violation)
    );

    let names: Vec<_> = std::fs::read_dir(dir.path().join("nested/cache"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(names, vec![format!("{}.verdict", cache::key_hex(&key))]);

    let path = cache.entry_path(&key);
    std::fs::write(&path, b"truing-slice-v1\npass\n").unwrap();
    assert_eq!(cache.lookup(&key).unwrap(), Some(Verdict::Pass));
    std::fs::write(&path, b"garbage").unwrap();
    assert!(cache.lookup(&key).is_err());
    std::fs::write(&path, b"truing-slice-v1\nmaybe\n").unwrap();
    assert!(cache.lookup(&key).is_err());
}

#[test]
fn cache_hit_skips_lazy_backend_and_recomputes_policy() {
    let dir = tempfile::tempdir().unwrap();
    let mut cache = DiskCache::open(dir.path().join("cache")).unwrap();
    let profile = test_profile();
    let rule = test_rule();
    let slice = test_slice(10, "This text violates the rule.");

    let mock = SharedMock::new(vec![
        Ok(native_answer(Choice::Violation, Some(0.95))),
        Ok(native_answer(Choice::Violation, Some(0.92))),
    ]);
    let constructed = Arc::new(AtomicUsize::new(0));
    let constructed_clone = constructed.clone();
    let mock_clone = mock.clone();
    let first = evaluate_with_cache(&profile, &rule, &slice, 0.8, None, &mut cache, move || {
        constructed_clone.fetch_add(1, Ordering::SeqCst);
        Ok::<SharedMock, EngineError>(mock_clone)
    })
    .unwrap();
    assert_eq!(first.decision, Decision::Violation);
    assert_eq!(first.disposition, Disposition::Blocking);
    assert!(!first.cached);
    assert_eq!(first.primary_probability, Some(0.95));
    assert_eq!(first.flip_probability, Some(0.92));
    assert_eq!(constructed.load(Ordering::SeqCst), 1);
    assert_eq!(mock.calls().len(), 2);
    assert!(!mock.calls()[0].2);
    assert!(mock.calls()[1].2);

    // Line shift and an exemption all reuse cached verdicts.
    let moved = test_slice(77, "This text violates the rule.");
    let replay = evaluate_with_cache(
        &profile,
        &rule,
        &moved,
        0.8,
        None,
        &mut cache,
        || -> Result<SharedMock, EngineError> {
            panic!("backend must not be constructed on cache hit")
        },
    )
    .unwrap();
    assert!(replay.cached);
    assert_eq!(replay.decision, Decision::Violation);
    assert_eq!(replay.disposition, Disposition::Blocking);
    assert_eq!(replay.primary_probability, None);
    assert_eq!(replay.flip_probability, None);
    assert_eq!(constructed.load(Ordering::SeqCst), 1);
    assert_eq!(mock.calls().len(), 2);

    let exemption = Exemption::rule_path("tone", "demo.md");
    let exempted = evaluate_with_cache(
        &profile,
        &rule,
        &moved,
        0.8,
        Some(&exemption),
        &mut cache,
        || -> Result<SharedMock, EngineError> {
            panic!("backend must not be constructed on cache hit")
        },
    )
    .unwrap();
    assert!(exempted.cached);
    assert_eq!(exempted.disposition, Disposition::Exempted);
    assert_eq!(exempted.outcome(), Outcome::Exempted);
    assert_eq!(exempted.outcome().exit_code(), 0);
    assert_eq!(mock.calls().len(), 2);

    let wrong_path = Exemption::rule_path("tone", "elsewhere.md");
    assert_eq!(
        disposition_for(&rule, &moved, Verdict::Violation, Some(&wrong_path),),
        Disposition::Blocking
    );
    assert_eq!(disposition(Verdict::Pass, true), Disposition::Pass);
}

#[test]
fn bidirectional_confirmation_and_needs_review() {
    let dir = tempfile::tempdir().unwrap();
    let profile = test_profile();
    let rule = test_rule();
    let slice = test_slice(1, "bad state");

    // Both directions agree and meet the threshold, including equality.
    let mut cache = DiskCache::open(dir.path().join("c1")).unwrap();
    let mock = SharedMock::new(vec![
        Ok(native_answer(Choice::Violation, Some(0.8))),
        Ok(native_answer(Choice::Violation, Some(0.8))),
    ]);
    let result = evaluate_with_cache(&profile, &rule, &slice, 0.8, None, &mut cache, || {
        Ok::<_, EngineError>(mock.clone())
    })
    .unwrap();
    assert_eq!(result.decision, Decision::Violation);
    assert_eq!(result.disposition, Disposition::Blocking);
    assert_eq!(mock.calls().len(), 2);

    // Inconsistent flip -> needs_review, cached, still exit 1.
    let mut cache = DiskCache::open(dir.path().join("c2")).unwrap();
    let mock = SharedMock::new(vec![
        Ok(native_answer(Choice::Violation, Some(0.99))),
        Ok(native_answer(Choice::Pass, Some(0.99))),
    ]);
    let result = evaluate_with_cache(&profile, &rule, &slice, 0.8, None, &mut cache, || {
        Ok::<_, EngineError>(mock.clone())
    })
    .unwrap();
    assert_eq!(result.decision, Decision::NeedsReview);
    assert_eq!(result.disposition, Disposition::NeedsReview);
    assert_eq!(result.outcome().exit_code(), 1);
    assert_eq!(result.review_reason, Some("flip_inconsistent"));
    assert_eq!(mock.calls().len(), 2);
    let replay = evaluate_with_cache(
        &profile,
        &rule,
        &slice,
        0.8,
        None,
        &mut cache,
        || -> Result<SharedMock, EngineError> { panic!("replay must not call the backend") },
    )
    .unwrap();
    assert!(replay.cached);
    assert_eq!(replay.disposition, Disposition::NeedsReview);
    assert_eq!(replay.outcome().exit_code(), 1);
    assert_eq!(replay.review_reason, result.review_reason);
    mock.push(Ok(native_answer(Choice::Violation, Some(0.99))));
    mock.push(Ok(native_answer(Choice::Violation, Some(0.99))));
    let mut cache = cache.recheck_review(true);
    let retry = evaluate_with_cache(&profile, &rule, &slice, 0.8, None, &mut cache, || {
        Ok::<_, EngineError>(mock.clone())
    })
    .unwrap();
    assert_eq!(retry.decision, Decision::Violation);
    assert_eq!(mock.calls().len(), 4);

    // Both agree but one probability is below threshold -> needs_review.
    let mut cache = DiskCache::open(dir.path().join("c3")).unwrap();
    let mock = SharedMock::new(vec![
        Ok(native_answer(Choice::Violation, Some(0.95))),
        Ok(native_answer(Choice::Violation, Some(0.79))),
    ]);
    let result = evaluate_with_cache(&profile, &rule, &slice, 0.8, None, &mut cache, || {
        Ok::<_, EngineError>(mock.clone())
    })
    .unwrap();
    assert_eq!(result.decision, Decision::NeedsReview);
    assert_eq!(result.review_reason, Some("low_confidence"));
    assert_eq!(mock.calls().len(), 2);
    let replay = evaluate_with_cache(
        &profile,
        &rule,
        &slice,
        0.8,
        None,
        &mut cache,
        || -> Result<SharedMock, EngineError> { panic!("replay must not call the backend") },
    )
    .unwrap();
    assert!(replay.cached);
    assert_eq!(replay.disposition, Disposition::NeedsReview);
    assert_eq!(replay.outcome().exit_code(), 1);
    assert_eq!(replay.review_reason, result.review_reason);

    // Missing native probabilities never fabricate confidence or a threshold.
    let mut cache = DiskCache::open(dir.path().join("c4")).unwrap();
    let mock = SharedMock::new(vec![
        Ok(native_answer(Choice::Violation, None)),
        Ok(native_answer(Choice::Violation, None)),
    ]);
    let result = evaluate_with_cache(&profile, &rule, &slice, 0.0, None, &mut cache, || {
        Ok::<_, EngineError>(mock.clone())
    })
    .unwrap();
    assert_eq!(result.decision, Decision::NeedsReview);
    assert_eq!(result.review_reason, Some("missing_probability"));
    assert_eq!(result.primary_probability, None);
    assert_eq!(result.flip_probability, None);

    // Primary pass needs no flip and is cached.
    let mut cache = DiskCache::open(dir.path().join("c5")).unwrap();
    let mock = SharedMock::new(vec![Ok(native_answer(Choice::Pass, Some(0.9)))]);
    let result = evaluate_with_cache(&profile, &rule, &slice, 0.8, None, &mut cache, || {
        Ok::<_, EngineError>(mock.clone())
    })
    .unwrap();
    assert_eq!(result.decision, Decision::Pass);
    assert_eq!(mock.calls().len(), 1);
    assert_eq!(
        cache
            .lookup(&content_key(&profile, &rule, "bad state"))
            .unwrap(),
        Some(Verdict::Pass)
    );
    let cached_mock = SharedMock::new(vec![]);
    let hit = evaluate_with_cache(&profile, &rule, &slice, 0.8, None, &mut cache, || {
        Ok::<_, EngineError>(cached_mock.clone())
    })
    .unwrap();
    assert!(hit.cached);
    assert_eq!(cached_mock.calls().len(), 0);
}

#[test]
fn chat_backends_never_fabricate_blocking_probability() {
    let dir = tempfile::tempdir().unwrap();
    let profile = test_profile();
    let rule = test_rule();
    let slice = test_slice(1, "bad state");
    let mut cache = DiskCache::open(dir.path().join("cache")).unwrap();
    let mock = SharedMock::new(vec![
        Ok(chat_answer(Choice::Violation)),
        Ok(chat_answer(Choice::Violation)),
    ]);
    let evaluation = evaluate_with_cache(&profile, &rule, &slice, 0.0, None, &mut cache, || {
        Ok::<_, EngineError>(mock.clone())
    })
    .unwrap();
    assert_eq!(evaluation.decision, Decision::NeedsReview);
    assert_eq!(evaluation.disposition, Disposition::NeedsReview);
    assert_eq!(evaluation.primary_probability, None);
    assert_eq!(evaluation.flip_probability, None);
    assert_eq!(mock.calls().len(), 2);
    let replay = evaluate_with_cache(
        &profile,
        &rule,
        &slice,
        0.8,
        None,
        &mut cache,
        || -> Result<SharedMock, EngineError> { panic!("replay must not call the backend") },
    )
    .unwrap();
    assert!(replay.cached);
    assert_eq!(replay.disposition, Disposition::NeedsReview);
    assert_eq!(replay.outcome().exit_code(), 1);
    assert_eq!(replay.review_reason, evaluation.review_reason);
}

#[test]
fn systemone_adapter_wire_format_and_flip_order() {
    let profile = test_profile();
    let rule = test_rule();
    let slice = test_slice(1, "bad state");
    let primary_body = r#"{"answers":{"tone":{"choice":"violation","probabilities":{"pass":0.05,"violation":0.95}}}}"#;
    let flip_body = r#"{"answers":{"tone":{"choice":"violation","probabilities":{"violation":0.91,"pass":0.09}}}}"#;
    let transport = MockTransport::new(vec![ok_json(primary_body), ok_json(flip_body)]);
    let config = BackendConfig::systemone("http://127.0.0.1:9999").with_timeout_secs(3);
    let backend = DecisionBackend::new(config, transport.clone()).unwrap();
    let mut cache = HashMap::new();
    let result = evaluate_with_cache(&profile, &rule, &slice, 0.8, None, &mut cache, || {
        Ok::<_, EngineError>(backend)
    })
    .unwrap();
    assert_eq!(result.decision, Decision::Violation);
    assert!(!result.cached);

    let requests = transport.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].0, "http://127.0.0.1:9999/v1/systemone");
    assert_eq!(requests[0].3, Duration::from_secs(3));
    assert!(
        requests[0]
            .1
            .iter()
            .any(|(name, value)| name == "Content-Type" && value == "application/json")
    );
    assert!(
        requests[0]
            .2
            .starts_with(r#"{"cache_prompt":true,"questions":{"#)
    );
    assert!(requests[0].2.contains(r#""state":"bad state""#));
    assert!(requests[0].2.contains(r#""instructions":"plain language""#));
    assert!(
        requests[0]
            .2
            .find(r#""instructions":"plain language""#)
            .unwrap()
            < requests[0].2.find(r#""state":"bad state""#).unwrap()
    );
    let primary_pass = requests[0].2.find(r#""criteria":{"pass""#).unwrap();
    let primary_violation = requests[0].2.find(r#""violation":"#).unwrap();
    assert!(primary_pass < primary_violation);
    let flip_violation = requests[1].2.find(r#""criteria":{"violation""#).unwrap();
    let flip_pass = requests[1].2.find(r#""pass":"#).unwrap();
    assert!(flip_violation < flip_pass);

    let hit = evaluate_with_cache(
        &profile,
        &rule,
        &slice,
        0.8,
        None,
        &mut cache,
        || -> Result<DecisionBackend<MockTransport>, EngineError> {
            panic!("cache hit must not need a backend")
        },
    )
    .unwrap();
    assert!(hit.cached);
    assert_eq!(transport.requests().len(), 2);
}

#[test]
fn openai_ollama_and_github_models_adapters() {
    let rule = test_rule();

    let transport = MockTransport::new(vec![ok_json(
        r#"{"choices":[{"message":{"role":"assistant","content":" violation\n"}}]}"#,
    )]);
    let mut backend = DecisionBackend::new(
        BackendConfig::openai_compatible(
            "http://localhost:8080/v1",
            "chat-model",
            Some("local-key".into()),
        ),
        transport.clone(),
    )
    .unwrap();
    let answer = backend.answer(&rule, "some text", false).unwrap();
    assert_eq!(answer.choice, Choice::Violation);
    assert_eq!(answer.probability, None);
    assert_eq!(answer.kind, ProbabilityKind::UncalibratedChat);
    let request = &transport.requests()[0];
    assert_eq!(request.0, "http://localhost:8080/v1/chat/completions");
    assert!(
        request
            .1
            .iter()
            .any(|(name, value)| name == "Authorization" && value == "Bearer local-key")
    );
    assert!(request.2.contains(r#""model":"chat-model""#));
    assert!(request.2.contains("pass or violation"));

    let transport = MockTransport::new(vec![ok_json(
        r#"{"choices":[{"message":{"content":"pass"}}]}"#,
    )]);
    let mut backend = DecisionBackend::new(
        BackendConfig::openai_compatible("http://localhost:8080", "chat-model", None),
        transport.clone(),
    )
    .unwrap();
    let answer = backend.answer(&rule, "some text", true).unwrap();
    assert_eq!(answer.choice, Choice::Pass);
    assert_eq!(
        transport.requests()[0].0,
        "http://localhost:8080/v1/chat/completions"
    );
    assert!(transport.requests()[0].2.contains("violation or pass"));

    let transport = MockTransport::new(vec![ok_json(
        r#"{"message":{"role":"assistant","content":"violation"}}"#,
    )]);
    let mut backend = DecisionBackend::new(
        BackendConfig::ollama("http://127.0.0.1:11434", "llama-local"),
        transport.clone(),
    )
    .unwrap();
    let answer = backend.answer(&rule, "text", false).unwrap();
    assert_eq!(answer.choice, Choice::Violation);
    assert_eq!(answer.probability, None);
    assert_eq!(transport.requests()[0].0, "http://127.0.0.1:11434/api/chat");
    assert!(transport.requests()[0].2.contains(r#""stream":false"#));
    assert!(
        transport.requests()[0]
            .2
            .contains(r#""options":{"temperature":0}"#)
    );

    let transport = MockTransport::new(vec![ok_json(r#"{"response":"pass"}"#)]);
    let mut backend = DecisionBackend::new(
        BackendConfig::ollama("http://127.0.0.1:11434", "llama-local"),
        transport.clone(),
    )
    .unwrap();
    assert_eq!(
        backend.answer(&rule, "text", false).unwrap().choice,
        Choice::Pass
    );

    let config = BackendConfig::github_models("openai/gpt-4o", "gh-token");
    assert_eq!(config.base_url, "https://models.github.ai/inference");
    let transport = MockTransport::new(vec![ok_json(
        r#"{"choices":[{"message":{"content":"pass"}}]}"#,
    )]);
    let mut backend = DecisionBackend::new(config, transport.clone()).unwrap();
    let answer = backend.answer(&rule, "text", false).unwrap();
    assert_eq!(answer.choice, Choice::Pass);
    assert_eq!(answer.probability, None);
    let request = &transport.requests()[0];
    assert_eq!(
        request.0,
        "https://models.github.ai/inference/chat/completions"
    );
    assert!(
        request
            .1
            .iter()
            .any(|(name, value)| name == "Authorization" && value == "Bearer gh-token")
    );
    assert!(
        request
            .1
            .iter()
            .any(|(name, value)| name == "Accept" && value == "application/vnd.github+json")
    );
}

#[test]
fn errors_timeouts_and_unknown_responses_never_store_pass() {
    let dir = tempfile::tempdir().unwrap();
    let profile = test_profile();
    let rule = test_rule();
    let slice = test_slice(1, "bad state");
    let key = content_key(&profile, &rule, "bad state");
    let mut cache = DiskCache::open(dir.path().join("cache")).unwrap();

    let mock = SharedMock::new(vec![Err(EngineError::Unavailable("timeout".into()))]);
    let error = evaluate_with_cache(&profile, &rule, &slice, 0.8, None, &mut cache, || {
        Ok::<_, EngineError>(mock.clone())
    })
    .unwrap_err();
    assert!(matches!(error, EngineError::Unavailable(_)));
    assert_eq!(error.exit_code(), 2);
    assert!(cache.lookup(&key).unwrap().is_none());
    assert_eq!(mock.calls().len(), 1);

    mock.push(Ok(native_answer(Choice::Violation, Some(0.9))));
    mock.push(Ok(native_answer(Choice::Pass, Some(0.9))));
    let review = evaluate_with_cache(&profile, &rule, &slice, 0.8, None, &mut cache, || {
        Ok::<_, EngineError>(mock.clone())
    })
    .unwrap();
    assert_eq!(review.decision, Decision::NeedsReview);
    assert!(matches!(
        cache.decision(&key),
        Ok(Some(cache::Cached::Pending(_)))
    ));
    let mut cache = cache.recheck_review(true);
    assert_eq!(mock.calls().len(), 3);

    mock.push(Ok(native_answer(Choice::Violation, Some(0.95))));
    mock.push(Err(EngineError::InvalidResponse("unknown".into())));
    let error = evaluate_with_cache(&profile, &rule, &slice, 0.8, None, &mut cache, || {
        Ok::<_, EngineError>(mock.clone())
    })
    .unwrap_err();
    assert!(matches!(error, EngineError::InvalidResponse(_)));
    assert_eq!(error.exit_code(), 2);
    assert!(cache.lookup(&key).unwrap().is_none());

    for (response, config_error) in [
        (
            Ok(HttpResponse {
                status: 503,
                body: String::new(),
            }),
            false,
        ),
        (
            Ok(HttpResponse {
                status: 401,
                body: String::new(),
            }),
            true,
        ),
        (ok_json("not json"), false),
        (
            ok_json(
                r#"{"answers":{"tone":{"choice":"pass","probabilities":{"pass":0.1,"violation":0.9}}}}"#,
            ),
            false,
        ),
        (ok_json(r#"{"answers":{"tone":{"choice":"maybe"}}}"#), false),
        (ok_json(r#"{"answers":{}}"#), false),
        (
            ok_json(r#"{"answers":{"tone":{"choice":"pass","probabilities":{"pass":1.5}}}}"#),
            false,
        ),
    ] {
        let transport = MockTransport::new(vec![response]);
        let backend = DecisionBackend::new(
            BackendConfig::systemone("http://127.0.0.1:9"),
            transport.clone(),
        )
        .unwrap();
        let error = evaluate_with_cache(&profile, &rule, &slice, 0.8, None, &mut cache, || {
            Ok::<_, EngineError>(backend)
        })
        .unwrap_err();
        if config_error {
            assert!(matches!(error, EngineError::Config(_)), "{error:?}");
            assert_eq!(error.exit_code(), 2);
        } else {
            assert!(
                matches!(
                    error,
                    EngineError::Unavailable(_) | EngineError::InvalidResponse(_)
                ),
                "{error:?}"
            );
            assert_eq!(error.exit_code(), 2);
        }
        assert!(cache.lookup(&key).unwrap().is_none());
    }
}

#[test]
fn profile_check_never_caches_errors() {
    let dir = tempfile::tempdir().unwrap();
    let mut cache = DiskCache::open(dir.path().join("cache")).unwrap();
    let profile = test_profile();
    let rule = test_rule();

    struct Failing {
        calls: usize,
    }
    impl Engine for Failing {
        fn infer(&mut self, _rule: &Rule, _state: &str) -> Result<Verdict, String> {
            self.calls += 1;
            Err("timeout".into())
        }
    }

    let mut failing = Failing { calls: 0 };
    for _ in 0..2 {
        let error = profile
            .check(&rule, test_slice(1, "state"), &mut cache, &mut failing)
            .unwrap_err();
        assert_eq!(error, "timeout");
    }
    assert_eq!(failing.calls, 2);
    let key = content_key(&profile, &rule, "state");
    assert!(cache.lookup(&key).unwrap().is_none());
}

#[test]
fn corrupt_cache_fails_before_backend_construction() {
    let dir = tempfile::tempdir().unwrap();
    let profile = test_profile();
    let rule = test_rule();
    let slice = test_slice(1, "state");
    let mut cache = DiskCache::open(dir.path().join("cache")).unwrap();
    let key = content_key(&profile, &rule, "state");
    std::fs::write(cache.entry_path(&key), b"corrupt").unwrap();

    let constructed = Arc::new(AtomicUsize::new(0));
    let constructed_clone = constructed.clone();
    let error = evaluate_with_cache(&profile, &rule, &slice, 0.8, None, &mut cache, move || {
        constructed_clone.fetch_add(1, Ordering::SeqCst);
        Ok::<SharedMock, EngineError>(SharedMock::new(vec![]))
    })
    .unwrap_err();
    assert!(matches!(error, EngineError::Cache(_)));
    assert_eq!(error.exit_code(), 2);
    assert_eq!(constructed.load(Ordering::SeqCst), 0);
}

#[test]
fn gpu_utilization_limit_paces_backend_calls() {
    let home = tempfile::tempdir().unwrap();
    let dir = home.path().join(".config/truing");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("policy.yaml"),
        "schema_version: 1\ngpu_utilization_limit: 50\n",
    )
    .unwrap();
    let policy = Arc::new(truing::policy::Policy::load(home.path()).unwrap());
    struct SlowTransport;
    impl HttpTransport for SlowTransport {
        fn post_json(
            &mut self,
            _url: &str,
            _headers: &[(String, String)],
            _body: &str,
            _timeout: Duration,
        ) -> Result<HttpResponse, String> {
            thread::sleep(Duration::from_millis(40));
            ok_json(
                r#"{"answers":{"tone":{"choice":"pass","probabilities":{"pass":0.9,"violation":0.1}}}}"#,
            )
        }
    }
    let mut backend = DecisionBackend::new(
        BackendConfig::systemone("http://127.0.0.1:1").with_timeout_secs(5),
        SlowTransport,
    )
    .unwrap()
    .with_policy(policy);
    let rule = test_rule();
    let started = std::time::Instant::now();
    let answer = backend.answer(&rule, "state", false).unwrap();
    assert_eq!(answer.choice, Choice::Pass);
    let elapsed = started.elapsed();
    assert!(
        elapsed >= Duration::from_millis(75),
        "paced call took {elapsed:?}"
    );
}

#[test]
fn config_validation_threshold_and_transport_limits() {
    let dir = tempfile::tempdir().unwrap();
    let profile = test_profile();
    let rule = test_rule();
    let slice = test_slice(1, "state");
    let mut cache = DiskCache::open(dir.path().join("cache")).unwrap();

    for bad_threshold in [f64::NAN, -0.1, 1.1] {
        let called = Arc::new(AtomicUsize::new(0));
        let called_clone = called.clone();
        let error = evaluate_with_cache(
            &profile,
            &rule,
            &slice,
            bad_threshold,
            None,
            &mut cache,
            move || {
                called_clone.fetch_add(1, Ordering::SeqCst);
                Ok::<SharedMock, EngineError>(SharedMock::new(vec![]))
            },
        )
        .unwrap_err();
        assert!(matches!(error, EngineError::Config(_)));
        assert_eq!(error.exit_code(), 2);
        assert_eq!(called.load(Ordering::SeqCst), 0);
    }

    let missing_token = BackendConfig {
        kind: BackendKind::GitHubModels,
        base_url: "https://models.github.ai/inference".into(),
        model: "m".into(),
        api_key: None,
        timeout_secs: 10,
    };
    assert!(matches!(
        DecisionBackend::new(missing_token, UreqTransport::default()),
        Err(EngineError::Config(_))
    ));

    let config = BackendConfig::github_models("m", "secret-token");
    let debug = format!("{config:?}");
    assert!(!debug.contains("secret-token"));
    assert!(debug.contains("redacted"));

    let injected = BackendConfig::github_models("m", "token\r\nX-Evil: 1");
    assert!(matches!(
        DecisionBackend::new(injected, UreqTransport::default()),
        Err(EngineError::Config(_))
    ));
    let empty_model = BackendConfig::ollama("http://127.0.0.1:1", " ");
    assert!(matches!(
        DecisionBackend::new(empty_model, UreqTransport::default()),
        Err(EngineError::Config(_))
    ));
    let zero_timeout = BackendConfig::systemone("http://127.0.0.1:1").with_timeout_secs(0);
    assert!(matches!(
        DecisionBackend::new(zero_timeout, UreqTransport::default()),
        Err(EngineError::Config(_))
    ));

    assert!(
        BackendConfig::github_models("m", "tok")
            .base_url
            .starts_with("https://")
    );
    assert!(
        cache
            .lookup(&content_key(&profile, &rule, "state"))
            .unwrap()
            .is_none()
    );
}

#[test]
fn strict_exit_code_priority() {
    assert_eq!(exit_code(&[]), 0);
    assert_eq!(exit_code(&[Outcome::Blocking, Outcome::NeedsReview]), 1);
    assert_eq!(exit_code(&[Outcome::Pass, Outcome::Exempted,]), 0);
    assert_eq!(exit_code(&[Outcome::Blocking]), 1);
    assert_eq!(exit_code(&[Outcome::Pass, Outcome::Blocking]), 1);
    assert_eq!(
        exit_code(&[Outcome::Blocking, Outcome::Unavailable("down".into())]),
        2
    );
    assert_eq!(
        exit_code(&[
            Outcome::Blocking,
            Outcome::InsufficientCoverage("partial".into()),
        ]),
        2
    );
    assert_eq!(
        exit_code(&[
            Outcome::Unavailable("down".into()),
            Outcome::ConfigError("bad config".into()),
        ]),
        2
    );
    assert_eq!(
        exit_code(&[
            Outcome::PrivacyError("secret".into()),
            Outcome::Unavailable("down".into()),
            Outcome::Blocking,
        ]),
        2
    );
    assert_eq!(
        exit_code(&[
            Outcome::Blocking,
            Outcome::ConfigError("bad config".into()),
            Outcome::Unavailable("down".into()),
        ]),
        2
    );

    for (error, expected) in [
        (EngineError::Config("c".into()), 2),
        (EngineError::Privacy("p".into()), 2),
        (EngineError::Unavailable("u".into()), 2),
        (EngineError::InsufficientCoverage("i".into()), 2),
        (EngineError::InvalidResponse("r".into()), 2),
        (EngineError::Cache("d".into()), 2),
    ] {
        assert_eq!(error.exit_code(), expected, "{error:?}");
        assert_eq!(error.outcome().exit_code(), expected);
    }

    for (disposition, expected) in [
        (Disposition::Pass, 0),
        (Disposition::NeedsReview, 1),
        (Disposition::Exempted, 0),
        (Disposition::Blocking, 1),
    ] {
        assert_eq!(Outcome::from(disposition).exit_code(), expected);
    }
}

#[test]
fn gold_calibration_statistics() {
    let stats = CalibrationStats::from_gold(&[
        GoldCase {
            expected: Verdict::Pass,
            actual: Decision::Pass,
            probability: Some(0.1),
        },
        GoldCase {
            expected: Verdict::Violation,
            actual: Decision::Violation,
            probability: Some(0.9),
        },
        GoldCase {
            expected: Verdict::Pass,
            actual: Decision::Violation,
            probability: Some(0.7),
        },
        GoldCase {
            expected: Verdict::Violation,
            actual: Decision::Pass,
            probability: Some(0.2),
        },
        GoldCase {
            expected: Verdict::Violation,
            actual: Decision::NeedsReview,
            probability: Some(0.6),
        },
        GoldCase {
            expected: Verdict::Pass,
            actual: Decision::NeedsReview,
            probability: None,
        },
    ])
    .unwrap();
    assert_eq!(stats.total, 6);
    assert_eq!(stats.confirmed_pass, 2);
    assert_eq!(stats.confirmed_violation, 2);
    assert_eq!(stats.needs_review, 2);
    assert_eq!(stats.true_positive, 1);
    assert_eq!(stats.true_negative, 1);
    assert_eq!(stats.false_positive, 1);
    assert_eq!(stats.false_negative, 1);
    assert_eq!(stats.review_on_violation, 1);
    assert_eq!(stats.review_on_pass, 1);
    assert_eq!(stats.confirmed(), 4);
    assert_eq!(stats.accuracy(), Some(0.5));
    assert!((stats.coverage() - 4.0 / 6.0).abs() < 1e-12);
    assert!((stats.brier_score().unwrap() - 0.262).abs() < 1e-12);

    let empty = CalibrationStats::from_gold(&[]).unwrap();
    assert_eq!(empty.total, 0);
    assert_eq!(empty.accuracy(), None);
    assert_eq!(empty.brier_score(), None);
    assert_eq!(empty.coverage(), 0.0);

    let invalid = CalibrationStats::from_gold(&[GoldCase {
        expected: Verdict::Pass,
        actual: Decision::Pass,
        probability: Some(1.5),
    }])
    .unwrap_err();
    assert!(matches!(invalid, EngineError::Config(_)));
}

struct MockHttpServer {
    base: String,
    requests: Arc<Mutex<Vec<String>>>,
    count: Arc<AtomicUsize>,
    handle: Option<JoinHandle<()>>,
}

impl MockHttpServer {
    fn start(responses: Vec<(u16, String)>) -> Self {
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let address = server.server_addr();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let count = Arc::new(AtomicUsize::new(0));
        let requests_clone = requests.clone();
        let count_clone = count.clone();
        let handle = thread::spawn(move || {
            for (status, body) in responses {
                let mut request = server
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap()
                    .unwrap();
                count_clone.fetch_add(1, Ordering::SeqCst);
                assert_eq!(request.method().as_str(), "POST");
                assert_eq!(request.url(), "/v1/systemone");
                assert!(request.headers().iter().any(
                    |h| h.field.equiv("Content-Type") && h.value.as_str() == "application/json"
                ));
                let mut raw = String::new();
                request.as_reader().read_to_string(&mut raw).unwrap();
                requests_clone.lock().unwrap().push(raw);
                request
                    .respond(tiny_http::Response::from_string(body).with_status_code(status))
                    .unwrap();
            }
        });
        Self {
            base: format!("http://{address}"),
            requests,
            count,
            handle: Some(handle),
        }
    }

    fn join(&mut self) {
        if let Some(handle) = self.handle.take() {
            handle.join().unwrap();
        }
    }
}

impl Drop for MockHttpServer {
    fn drop(&mut self) {
        // Detach instead of hanging if an assertion skipped join.
        drop(self.handle.take());
    }
}

#[test]
fn ureq_transport_end_to_end_mock_http_and_zero_cached_requests() {
    let dir = tempfile::tempdir().unwrap();
    let profile = test_profile();
    let rule = test_rule();
    let slice = test_slice(5, "bad state");
    let primary = r#"{"answers":{"tone":{"choice":"violation","probabilities":{"pass":0.1,"violation":0.9}}}}"#.to_string();
    let flipped = r#"{"answers":{"tone":{"choice":"violation","probabilities":{"pass":0.08,"violation":0.92}}}}"#.to_string();
    let mut server = MockHttpServer::start(vec![(200, primary), (200, flipped)]);
    let config = BackendConfig::systemone(server.base.clone()).with_timeout_secs(5);
    let backend = DecisionBackend::new(config, UreqTransport::default()).unwrap();
    let mut cache = DiskCache::open(dir.path().join("cache")).unwrap();

    let result = evaluate_with_cache(&profile, &rule, &slice, 0.8, None, &mut cache, || {
        Ok::<_, EngineError>(backend)
    })
    .unwrap();
    assert_eq!(result.decision, Decision::Violation);
    assert_eq!(result.primary_probability, Some(0.9));
    assert_eq!(result.flip_probability, Some(0.92));

    server.join();
    assert_eq!(server.count.load(Ordering::SeqCst), 2);
    let requests = server.requests.lock().unwrap().clone();
    assert_eq!(requests.len(), 2);
    assert!(requests[0].contains(r#""state":"bad state""#));
    assert!(requests[1].contains(r#""criteria":{"violation""#));

    // The mock server is closed; a cache hit must finish without any connection.
    let count_before = server.count.load(Ordering::SeqCst);
    let hit = evaluate_with_cache(
        &profile,
        &rule,
        &slice,
        0.8,
        None,
        &mut cache,
        || -> Result<DecisionBackend<UreqTransport>, EngineError> {
            panic!("cache hit must not construct a backend")
        },
    )
    .unwrap();
    assert!(hit.cached);
    assert_eq!(hit.decision, Decision::Violation);
    assert_eq!(hit.disposition, Disposition::Blocking);
    assert_eq!(server.count.load(Ordering::SeqCst), count_before);
}
