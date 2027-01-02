use std::collections::HashMap;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use truing::cache::{DiskCache, content_key, normalize_content};
use truing::*;
#[derive(Default)]
struct Probe(usize, Vec<String>);
impl Engine for Probe {
    fn infer(&mut self, _: &Rule, state: &str) -> Result<Verdict, String> {
        self.0 += 1;
        self.1.push(state.to_owned());
        if state == "error" {
            Err("unavailable".into())
        } else {
            Ok(Verdict::Violation)
        }
    }
}
#[test]
fn replay_rebinds_lines_and_skips_model_preparation() {
    let mut cache = HashMap::new();
    let mut probe = Probe::default();
    let mut profile = Profile {
        model_sha256: [1; 32],
        revision: "cpu",
    };
    let mut rule = Rule {
        id: "tone".into(),
        semantics: "plain".into(),
    };
    let slice = |line, state: &str| Slice {
        path: "demo.md".into(),
        line,
        state: state.into(),
    };
    for (line, text, hit) in [
        (1, "A", false),
        (2, "B", false),
        (1, "A", true),
        (2, "C", false),
        (1, "new", false),
        (2, "A", true),
        (3, "C", true),
    ] {
        let item = profile
            .check(&rule, slice(line, text), &mut cache, &mut probe)
            .unwrap();
        assert_eq!(
            (item.cached, item.slice.line, item.verdict),
            (hit, line, Verdict::Violation)
        );
    }
    assert_eq!(probe.0, 4);
    for change in 0..3 {
        match change {
            0 => rule.semantics.push('!'),
            1 => profile.model_sha256[0] = 2,
            _ => profile.revision = "new",
        }
        assert!(
            !profile
                .check(&rule, slice(1, "A"), &mut cache, &mut probe)
                .unwrap()
                .cached
        );
    }
    for _ in 0..2 {
        assert!(
            profile
                .check(&rule, slice(1, "error"), &mut cache, &mut probe)
                .is_err()
        );
    }
    assert_eq!(probe.0, 9);
}

#[test]
fn normalized_content_reuses_encoding_noise_but_keeps_syntax() {
    let profile = Profile {
        model_sha256: [1; 32],
        revision: "cpu",
    };
    let rule = Rule {
        id: "tone".into(),
        semantics: "plain".into(),
    };
    let canonical = "Alpha\nBeta";
    assert_eq!(normalize_content("Alpha\nBeta"), canonical);
    assert_eq!(normalize_content("Alpha\r\nBeta"), canonical);
    assert_eq!(normalize_content("\u{feff}Alpha\rBeta"), canonical);
    let key = |text: &str| content_key(&profile, &rule, &normalize_content(text));
    for variant in ["Alpha\nBeta", "Alpha\r\nBeta", "\u{feff}Alpha\rBeta"] {
        assert_eq!(key(variant), key(canonical), "{variant:?}");
    }
    // Blank lines, trailing whitespace/newlines, indentation, code fences and
    // interior BOMs change what is submitted, so they must never share a key.
    for different in [
        "Alpha  \nBeta",
        "Alpha\n  Beta",
        "Alpha\nBeta\n",
        "Alpha\nBeta  ",
        "Alpha\nBeta\n\n",
        "Alpha\n\nBeta",
        "Alpha\n```\nBeta\n```",
        "Alpha\n\u{feff}Beta",
        "Alpha\nBeta!",
        "alpha\nBeta",
    ] {
        assert_ne!(key(different), key(canonical), "{different:?}");
    }
    let base = key(canonical);
    let other_model = Profile {
        model_sha256: [2; 32],
        revision: profile.revision,
    };
    let other_revision = Profile {
        model_sha256: profile.model_sha256,
        revision: "other-prompt",
    };
    let other_rule = Rule {
        id: "other".into(),
        semantics: "plain".into(),
    };
    let other_semantics = Rule {
        id: "tone".into(),
        semantics: "plain! threshold 0.9".into(),
    };
    let other_context = "## Other section\nAlpha\nBeta";
    assert_ne!(content_key(&other_model, &rule, canonical), base);
    assert_ne!(content_key(&other_revision, &rule, canonical), base);
    assert_ne!(content_key(&profile, &other_rule, canonical), base);
    assert_ne!(content_key(&profile, &other_semantics, canonical), base);
    assert_ne!(key(other_context), base);
}

#[test]
fn double_bom_is_submitted_as_one_bom_and_never_shares_the_plain_key() {
    let mut cache = HashMap::new();
    let mut probe = Probe::default();
    let profile = Profile {
        model_sha256: [3; 32],
        revision: "cpu",
    };
    let rule = Rule {
        id: "tone".into(),
        semantics: "plain".into(),
    };
    let slice = |state: &str| Slice {
        path: "demo.md".into(),
        line: 1,
        state: state.into(),
    };
    let first = profile
        .check(
            &rule,
            slice("\u{feff}\u{feff}Alpha\r\nBeta"),
            &mut cache,
            &mut probe,
        )
        .unwrap();
    assert!(!first.cached);
    assert_eq!(probe.1, vec!["\u{feff}Alpha\nBeta"]);
    let plain = profile
        .check(&rule, slice("Alpha\nBeta"), &mut cache, &mut probe)
        .unwrap();
    assert!(
        !plain.cached,
        "one remaining BOM is not the same submitted text"
    );
    assert_eq!(probe.1.len(), 2);
    let equivalent = profile
        .check(
            &rule,
            slice("\u{feff}\u{feff}Alpha\rBeta"),
            &mut cache,
            &mut probe,
        )
        .unwrap();
    assert!(equivalent.cached);
    assert_eq!(probe.1.len(), 2);
}

#[test]
fn cache_lock_is_released_after_holder_process_aborts() {
    if let Ok(directory) = std::env::var("TRUING_ABORT_LOCK_CHILD") {
        let directory = PathBuf::from(directory);
        let cache = DiskCache::open(&directory).unwrap();
        let _guard = cache.lock_key(&[7u8; 32]).unwrap();
        std::fs::write(directory.join("acquired"), b"1").unwrap();
        std::process::abort();
    }
    let temp = tempfile::tempdir().unwrap();
    let cache_dir = temp.path().join("cache");
    let acquired = cache_dir.join("acquired");
    let mut child = Command::new(std::env::current_exe().unwrap())
        .arg("--exact")
        .arg("cache::cache_lock_is_released_after_holder_process_aborts")
        .arg("--nocapture")
        .env("TRUING_ABORT_LOCK_CHILD", &cache_dir)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(15);
    while !acquired.exists() {
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("lock holder did not start");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let status = child.wait().unwrap();
    assert!(
        !status.success(),
        "holder should abort while holding the lock"
    );
    let (sender, receiver) = mpsc::channel();
    let path = cache_dir.clone();
    let handle = std::thread::spawn(move || {
        let cache = DiskCache::open(path).unwrap();
        let guard = cache.lock_key(&[7u8; 32]).unwrap();
        let _ = sender.send(());
        drop(guard);
    });
    receiver
        .recv_timeout(Duration::from_secs(3))
        .expect("abnormal exit must release the per-key file lock");
    handle.join().unwrap();
}

#[test]
fn cache_lock_blocks_other_processes_until_release() {
    if let Ok(directory) = std::env::var("TRUING_LOCK_WAIT_CHILD") {
        let directory = PathBuf::from(directory);
        let cache = DiskCache::open(&directory).unwrap();
        let _guard = cache.lock_key(&[9u8; 32]).unwrap();
        std::fs::write(directory.join("acquired"), b"1").unwrap();
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let cache_dir = temp.path().join("cache");
    let cache = DiskCache::open(&cache_dir).unwrap();
    let guard = cache.lock_key(&[9u8; 32]).unwrap();
    let marker = cache_dir.join("acquired");
    let mut child = Command::new(std::env::current_exe().unwrap())
        .arg("--exact")
        .arg("cache::cache_lock_blocks_other_processes_until_release")
        .arg("--nocapture")
        .env("TRUING_LOCK_WAIT_CHILD", &cache_dir)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_millis(300));
    assert!(!marker.exists(), "child acquired a held cross-process lock");
    drop(guard);
    let deadline = Instant::now() + Duration::from_secs(8);
    while !marker.exists() {
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("child did not acquire the lock after release");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(child.wait().unwrap().success());
}
