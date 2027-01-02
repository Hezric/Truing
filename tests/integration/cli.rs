use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::{fs, process::Command, time::Duration, time::Instant};
use tempfile::TempDir;
use tiny_http::{Response, Server};

#[path = "../../src/main.rs"]
#[allow(dead_code)]
mod app;

struct CliOutput {
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

const RULE: &str = r#"schema_version: 1
rules:
  - id: tone
    selector:
      paths: ["*.md"]
      extract: whole_file
    primitive: noul
    instructions: Does this text insult the reader?
    flip: true
"#;

const CASES: &str = r#"[{"rule_id":"tone","state":"Good","expected_violation":false},{"rule_id":"tone","state":"Bad","expected_violation":true}]"#;

fn repo() -> TempDir {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    fs::write(
        dir.join("truing.yaml"),
        "schema_version: 1\ngolden_cases: cases.json\n",
    )
    .unwrap();
    fs::write(dir.join("cases.json"), CASES).unwrap();
    fs::write(dir.join("rubric.yaml"), RULE).unwrap();
    root
}
fn cli(root: &TempDir, args: &[&str], code: u8) -> CliOutput {
    let home = root.path().join(".test-home");
    fs::create_dir_all(&home).unwrap();
    let (actual, stdout, stderr) = app::run_test_cli(&home, root.path(), args);
    assert_eq!(
        actual,
        code,
        "stdout={}, stderr={}",
        String::from_utf8_lossy(&stdout),
        String::from_utf8_lossy(&stderr)
    );
    CliOutput { stdout, stderr }
}
fn report(output: CliOutput) -> Value {
    serde_json::from_slice(&output.stdout).unwrap()
}
#[test]
fn delivery_obeys_host_path_restrictions() {
    let root = repo();
    let dir = root.path().join(".test-home/.config/truing");
    fs::create_dir_all(&dir).unwrap();
    let state = truing::policy::account_home()
        .unwrap()
        .join(".local/state/truing");
    fs::write(
        dir.join("policy.yaml"),
        json!({"schema_version":1,"deny_roots":[state]}).to_string(),
    )
    .unwrap();
    fs::write(
        root.path().join("rubric.yaml"),
        RULE.replace("*.md", "@delivery/commit*.md"),
    )
    .unwrap();
    let result = cli(&root, &["run", ".", "--no-state"], 2);
    assert!(String::from_utf8_lossy(&result.stderr).contains("path denied by host policy"));
}

#[test]
fn protected_selectors_fail_before_inference() {
    let root = repo();
    let access = root.path().join("inventory/access");
    fs::create_dir_all(&access).unwrap();
    fs::write(access.join("private.md"), "Private.").unwrap();
    fs::write(access.join("base.yaml"), RULE).unwrap();
    cli(
        &root,
        &["validate", "--rubric", "inventory/access/base.yaml"],
        2,
    );
    fs::write(
        root.path().join("rubric.yaml"),
        RULE.replace("*.md", "inventory/access/*.md"),
    )
    .unwrap();
    cli(&root, &["run", "--no-state"], 2);
}

#[test]
fn commands_and_closed_config() {
    let root = repo();
    let version = Command::new(env!("CARGO_BIN_EXE_truing"))
        .arg("--version")
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let bad_flag = Command::new(env!("CARGO_BIN_EXE_truing"))
        .args(["run", "--linter", "clippy"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let version = version.wait_with_output().unwrap();
    assert!(version.status.success());
    assert!(
        String::from_utf8(version.stdout)
            .unwrap()
            .contains(env!("CARGO_PKG_VERSION"))
    );
    let bad_flag = bad_flag.wait_with_output().unwrap();
    assert_eq!(bad_flag.status.code(), Some(2));
    assert!(
        String::from_utf8(cli(&root, &["--version"], 0).stdout)
            .unwrap()
            .contains(env!("CARGO_PKG_VERSION"))
    );
    cli(&root, &["--help"], 0);
    cli(&root, &["validate"], 0);
    let status = report(cli(&root, &["status"], 0));
    assert_eq!(status["rules"][0]["id"], "tone");
    assert_eq!(status["gpu_utilization_limit"], 100);
    cli(&root, &["run", "."], 2);
    cli(&root, &["validate", "--rubric", "../outside"], 2);
    fs::write(root.path().join("gold.json"),r#"[{"expected":"violation","actual":"violation","probability":0.9},{"expected":"pass","actual":"needs_review"}]"#).unwrap();
    let stats = report(cli(&root, &["eval", "gold.json"], 0));
    assert_eq!(stats["accuracy"], 1.0);
    assert_eq!(stats["coverage"], 0.5);
    assert!((stats["brier_score"].as_f64().unwrap() - 0.01).abs() < 1e-8);
    for config in [
        "schema_version: 2",
        "schema_version: 1\nendpoint: http://example.invalid",
        "schema_version: 1\nmodel_sha256: xyz",
    ] {
        fs::write(root.path().join("truing.yaml"), config).unwrap();
        cli(&root, &["validate"], 2);
    }
}

#[test]
fn review_blocks_with_evidence() {
    let root = repo();
    fs::write(root.path().join("a.md"), "A paragraph.").unwrap();
    let server = Server::http("127.0.0.1:0").unwrap();
    let port = server.server_addr().to_ip().unwrap().port().to_string();
    let worker = std::thread::spawn(move || {
        for (choice, probability) in [
            ("violation", 0.93),
            ("pass", 0.87),
            ("violation", 0.90),
            ("pass", 0.91),
            ("pass", 0.96),
        ] {
            let request = server
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
                .unwrap();
            request
                .respond(Response::from_string(
                    json!({"model_sha256":"a".repeat(64),"answers":{"tone":{"choice":choice,"probability":probability}}})
                        .to_string(),
                ))
                .unwrap();
        }
    });
    let digest = "a".repeat(64);
    let args = [
        "run",
        "--port",
        &port,
        "--model-sha256",
        &digest,
        "--cache-dir",
        ".test-home/.cache/truing",
    ];
    let data = report(cli(&root, &args, 1));
    let finding = &data["findings"][0];
    assert_eq!(finding["verdict"], "needs_review");
    assert_eq!(finding["review_reason"], "flip_inconsistent");
    assert_eq!(finding["primary_probability"], 0.93);
    assert_eq!(finding["flip_probability"], 0.87);
    let mut replay = report(cli(&root, &args, 1));
    assert_eq!(replay["findings"][0]["cached"], true);
    replay["findings"][0]["cached"] = json!(false);
    assert_eq!(replay, data);
    let refresh = [&args[..], &["--recheck-review"]].concat();
    fs::write(root.path().join("b.md"), "A paragraph.").unwrap();
    let repeated = report(cli(&root, &refresh, 1));
    assert_eq!(repeated["findings"][1]["cached"], true);
    assert_eq!(
        report(cli(&root, &refresh, 0))["findings"][0]["cached"],
        false
    );
    assert_eq!(
        report(cli(&root, &refresh, 0))["findings"][0]["cached"],
        true
    );
    worker.join().unwrap();
}

#[test]
fn host_policy_paces_inference_duty_cycle() {
    let root = repo();
    fs::write(root.path().join("a.md"), "First paragraph.").unwrap();
    fs::write(root.path().join("b.md"), "Second paragraph.").unwrap();
    let server = Server::http("127.0.0.1:0").unwrap();
    let port = server.server_addr().to_ip().unwrap().port();
    let arrivals = Arc::new(Mutex::new(Vec::new()));
    let worker_arrivals = Arc::clone(&arrivals);
    let worker = std::thread::spawn(move || {
        for _ in 0..2 {
            let request = server
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
                .unwrap();
            worker_arrivals.lock().unwrap().push(Instant::now());
            std::thread::sleep(Duration::from_millis(40));
            request
                .respond(Response::from_string(json!({"answers":{"tone":{"choice":"pass","probabilities":{"pass":0.95,"violation":0.05}}}}).to_string()))
                .unwrap();
        }
    });
    let dir = root.path().join(".test-home/.config/truing");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("policy.yaml"),
        json!({"schema_version":1,"endpoint":format!("http://127.0.0.1:{port}"),"gpu_utilization_limit":50}).to_string(),
    )
    .unwrap();
    cli(&root, &["run", ".", "--no-state"], 0);
    worker.join().unwrap();
    let arrivals = arrivals.lock().unwrap();
    assert_eq!(arrivals.len(), 2);
    let gap = arrivals[1].duration_since(arrivals[0]);
    assert!(gap >= Duration::from_millis(65), "request spacing {gap:?}");
}

#[test]
fn markdown_sections_reuse_unchanged_sections_after_edit() {
    let root = repo();
    fs::write(
        root.path().join("rubric.yaml"),
        RULE.replace("extract: whole_file", "extract: markdown_sections"),
    )
    .unwrap();
    let doc = root.path().join("a.md");
    fs::write(
        &doc,
        "## One\n\nFirst section body.\n\n## Two\n\nSecond section body.\n\n## Three\n\nThird section body.\n",
    )
    .unwrap();
    let server = Server::http("127.0.0.1:0").unwrap();
    let port = server.server_addr().to_ip().unwrap().port().to_string();
    let digest = "a".repeat(64);
    let worker_digest = digest.clone();
    let worker = std::thread::spawn(move || {
        for _ in 0..4 {
            let request = server
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
                .unwrap();
            request
                .respond(
                    Response::from_string(
                        json!({"model_sha256":worker_digest,"answers":{"tone":{"choice":"pass","probabilities":{"pass":0.95,"violation":0.05}}}}).to_string(),
                    ),
                )
                .unwrap();
        }
    });
    let args = [
        "run",
        ".",
        "--port",
        &port,
        "--model-sha256",
        &digest,
        "--cache-dir",
        ".test-home/.cache/truing",
    ];
    let first = report(cli(&root, &args, 0));
    assert_eq!(first["findings"].as_array().unwrap().len(), 3);
    assert!(
        first["findings"]
            .as_array()
            .unwrap()
            .iter()
            .all(|f| f["cached"] == false)
    );
    fs::write(
        &doc,
        "## One\n\nFirst section body.\n\n## Two\n\nSecond section body changed.\n\n## Three\n\nThird section body.\n",
    )
    .unwrap();
    let second = report(cli(&root, &args, 0));
    let findings = second["findings"].as_array().unwrap();
    assert_eq!(findings.len(), 3);
    assert_eq!(findings.iter().filter(|f| f["cached"] == true).count(), 2);
    assert_eq!(findings.iter().filter(|f| f["cached"] == false).count(), 1);
    worker.join().unwrap();
}

#[test]
fn no_cache_disables_persistent_storage_and_cache_clear_removes_entries() {
    let root = repo();
    fs::write(root.path().join("a.md"), "A paragraph.").unwrap();
    let server = Server::http("127.0.0.1:0").unwrap();
    let port = server.server_addr().to_ip().unwrap().port();
    let digest = "a".repeat(64);
    let worker_digest = digest.clone();
    let worker = std::thread::spawn(move || {
        for _ in 0..2 {
            let request = server
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
                .unwrap();
            request
                .respond(
                    Response::from_string(
                        json!({"model_sha256":worker_digest,"answers":{"tone":{"choice":"pass","probabilities":{"pass":0.95,"violation":0.05}}}}).to_string(),
                    ),
                )
                .unwrap();
        }
    });
    let dir = root.path().join(".test-home/.config/truing");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("policy.yaml"),
        json!({"schema_version":1,"endpoint":format!("http://127.0.0.1:{port}"),"model_sha256":digest}).to_string(),
    )
    .unwrap();
    for _ in 0..2 {
        let output = cli(&root, &["run", ".", "--no-cache"], 0);
        assert_eq!(report(output)["findings"][0]["cached"], false);
    }
    worker.join().unwrap();
    let cache = root.path().join(".test-home/.cache/truing");
    let verdict_count = if cache.exists() {
        fs::read_dir(&cache)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".verdict"))
            .count()
    } else {
        0
    };
    assert_eq!(verdict_count, 0);

    fs::create_dir_all(cache.join(".locks")).unwrap();
    let verdict = cache.join(format!("{}.verdict", "b".repeat(64)));
    let lock = cache
        .join(".locks")
        .join(format!("{}.lock", "b".repeat(64)));
    let unrelated = cache.join("keep.txt");
    fs::write(&verdict, b"truing-slice-v1\npass\n").unwrap();
    fs::write(&lock, b"").unwrap();
    fs::write(&unrelated, b"keep").unwrap();
    let cleared = report(cli(&root, &["cache", "clear"], 0));
    assert_eq!(cleared["removed_verdicts"], 1);
    assert_eq!(cleared["removed_locks"], 1);
    assert!(cleared["removed_bytes"].as_u64().unwrap() > 0);
    assert!(!verdict.exists());
    assert!(!lock.exists());
    assert_eq!(fs::read(&unrelated).unwrap(), b"keep");
}

#[test]
fn preflight_before_inference_and_cross_process_reuse() {
    let root = repo();
    let server = Server::http("127.0.0.1:0").unwrap();
    let port = server.server_addr().to_ip().unwrap().port().to_string();
    let args = [
        "run",
        ".",
        "--port",
        &port,
        "--model-sha256",
        &"a".repeat(64),
        "--cache-dir",
        ".test-home/.cache/truing",
        "--format",
        "json",
    ];
    let doc = root.path().join("a.md");
    fs::write(&doc, "Original paragraph.").unwrap();
    let other = root.path().join("z.md");
    fs::write(&other, "safe\npassword: Abcdefgh123456789").unwrap();
    let denied = cli(&root, &args, 2);
    assert!(denied.stdout.is_empty());
    assert_eq!(
        serde_json::from_slice::<Value>(&denied.stderr).unwrap(),
        json!({"error":"privacy","path":"z.md","rule_id":"tone","line":2,"detector":"secret_prescan_assignment"})
    );
    assert!(!String::from_utf8_lossy(&denied.stderr).contains("Abcdefgh"));
    assert!(server.try_recv().unwrap().is_none());
    fs::remove_file(other).unwrap();
    let worker = std::thread::spawn(move || {
        for (state, choice, first) in [
            ("Original paragraph.", "pass", "pass"),
            ("New paragraph.", "violation", "pass"),
            ("New paragraph.", "violation", "violation"),
        ] {
            let mut request = server
                .recv_timeout(Duration::from_secs(8))
                .unwrap()
                .unwrap();
            let body: Value = serde_json::from_reader(request.as_reader()).unwrap();
            assert_eq!(body["state"], state);
            assert_eq!(
                body["questions"]["tone"]["criteria"]
                    .as_object()
                    .unwrap()
                    .keys()
                    .next()
                    .unwrap(),
                first
            );
            request
                .respond(Response::from_string(
                    json!({"model_sha256":"a".repeat(64),"answers":{"tone":{"choice":choice,"probability":0.98}}}).to_string(),
                ))
                .unwrap();
        }
        // Changing min_confidence invalidates the cache and triggers a fresh request.
        let request = server
            .recv_timeout(Duration::from_secs(8))
            .unwrap()
            .unwrap();
        request
            .respond(Response::from_string("").with_status_code(503))
            .unwrap();
    });
    let initial = report(cli(&root, &args, 0));
    assert_eq!(initial["findings"][0]["cached"], false);
    fs::write(&doc, "New paragraph.\n\nOriginal paragraph.").unwrap();
    let edited = report(cli(&root, &args, 1));
    assert_eq!(edited["findings"][1]["line"], 3);
    assert_eq!(edited["findings"][1]["cached"], true);
    assert!(!edited.to_string().contains("paragraph"));
    let cached = report(cli(&root, &args, 1));
    assert!(
        cached["findings"]
            .as_array()
            .unwrap()
            .iter()
            .all(|f| f["cached"] == true)
    );
    let rubric = root.path().join("rubric.yaml");
    for old in ["block", "advisory"] {
        fs::write(&rubric, format!("{RULE}    severity: {old}\n")).unwrap();
        cli(&root, &["validate"], 2);
    }
    fs::write(
        rubric,
        RULE.replace("flip: true", "flip: true\n    min_confidence: 0.99"),
    )
    .unwrap();
    cli(&root, &args, 2);
    worker.join().unwrap();
}

#[test]
fn local_base_is_append_only() {
    let root = repo();
    let base = root.path().join("base.yaml");
    let local = root.path().join("rubric.yaml");
    fs::write(&base, RULE).unwrap();
    let extension = "schema_version: 1\nextends: base.yaml\n";
    fs::write(&local, extension).unwrap();
    let sha = report(cli(&root, &["validate"], 0))["rules"][0]["rule_sha"].clone();
    let extra = RULE.replace("schema_version: 1\n", extension);
    fs::write(&local, &extra).unwrap();
    cli(&root, &["validate"], 2);
    let bindings = format!(
        "exemptions:\n  tone:\n    - path: a.md\n      slice_sha: '{}'\n      rule_sha: '{}'\n      reason: approved\n      expires: '2000-01-01'\n",
        "b".repeat(64),
        sha.as_str().unwrap()
    );
    fs::write(
        &local,
        extra.replace("id: tone", "id: language") + &bindings,
    )
    .unwrap();
    cli(&root, &["validate"], 2);
    let both = format!(
        "[{},{}]",
        &CASES[1..CASES.len() - 1],
        CASES[1..CASES.len() - 1].replace("tone", "language")
    );
    fs::write(root.path().join("cases.json"), both).unwrap();
    let output = report(cli(&root, &["status"], 0));
    assert_eq!(output["rules"][0]["expired_exemptions"], 1);
    assert_eq!(output["rules"][1]["id"], "language");
    fs::write(
        &local,
        extension.to_owned() + &bindings.replace("tone:", "missing:"),
    )
    .unwrap();
    cli(&root, &["validate"], 2);
    for path in [
        "../base.yaml",
        "https://example.invalid/rules",
        "/base.yaml",
        "C:/base.yaml",
    ] {
        fs::write(&local, extension.replace("base.yaml", path)).unwrap();
        cli(&root, &["validate"], 2);
    }
    fs::write(&local, extension).unwrap();
    fs::write(base, extra).unwrap();
    cli(&root, &["validate"], 2);
}

#[test]
fn repository_rules_cover_the_contract_and_keep_linters_external() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let config = truing::rules::load_config(root).unwrap();
    let rubric = truing::rules::load_rubric(root, config.rubric.as_deref()).unwrap();
    assert_eq!(
        rubric
            .rules
            .iter()
            .map(|r| r.id.as_str())
            .collect::<Vec<_>>(),
        [
            "readme-human-motivation",
            "readme-differentiation",
            "readme-no-spec-dump",
            "readme-stays-user-facing",
            "local-by-default",
            "cache-before-inference",
            "external-linters",
            "global-enforcement-order",
            "reader-facing-readme",
        ]
    );
    for rule in rubric.rules {
        let (pieces, stats) = rule.collect(root, None).unwrap();
        assert_eq!(stats.blocked + stats.parse_errors, 0, "{stats:?}");
        assert!(!pieces.is_empty());
    }
    let repo = repo();
    cli(&repo, &["run", "--linter", "clippy"], 2);
    fs::write(
        repo.path().join("truing.yaml"),
        "schema_version: 1\nlinter: clippy\n",
    )
    .unwrap();
    cli(&repo, &["validate"], 2);
}

#[test]
fn unavailable_backend_returns_two_without_a_partial_report() {
    let repo = repo();
    fs::write(repo.path().join("a.md"), "Synthetic input.").unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let port = address.port().to_string();
    let backend = listener.try_clone().unwrap();
    let rejector = std::thread::spawn(move || {
        let (socket, _) = backend.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        socket.peek(&mut [0]).unwrap()
    });
    let output = cli(&repo, &["run", "--no-state", "--port", &port], 2);
    // Wake accept on early CLI failure. An empty connection cannot satisfy the test.
    if !rejector.is_finished() {
        drop(std::net::TcpStream::connect(address).unwrap());
    }
    assert_eq!(rejector.join().unwrap(), 1, "no backend request");
    assert!(output.stdout.is_empty());
    assert!(!output.stderr.is_empty());
}

#[test]
fn invalid_golden_sets_block_all_project_commands() {
    let root = repo();
    let dir = root.path();
    let file = dir.join("cases.json");
    let config = dir.join("truing.yaml");
    let check = || {
        for command in ["validate", "run", "bench", "status"] {
            let output = cli(&root, &[command], 2);
            assert!(output.stdout.is_empty());
        }
    };
    fs::remove_file(&file).unwrap();
    check();
    for invalid in [
        "[]".to_owned(),
        "{".to_owned(),
        CASES.replace("false", "true"),
        CASES.replace("true", "false"),
        CASES.replace("Good", " "),
        CASES.replace("Bad", "password: Abcdefgh123456789"),
        CASES.replace("true", "1"),
        CASES.replace(
            "]",
            r#",{"rule_id":"orphan","state":"X","expected_violation":false}]"#,
        ),
    ] {
        fs::write(&file, invalid).unwrap();
        check();
    }
    fs::write(&file, CASES).unwrap();
    fs::create_dir_all(dir.join("inventory/access")).unwrap();
    fs::write(dir.join("inventory/access/cases.json"), CASES).unwrap();
    for path in [
        "inventory/access/cases.json",
        "../cases.json",
        file.to_str().unwrap(),
    ] {
        fs::write(
            &config,
            format!("schema_version: 1\ngolden_cases: '{path}'\n"),
        )
        .unwrap();
        check();
    }
    fs::write(&config, "schema_version: 1\n").unwrap();
    check();
    fs::remove_file(config).unwrap();
    check();
}

#[test]
fn bench_scores_fresh_decisions_and_reports_reviews_separately() {
    let root = repo();
    let server = Server::http("127.0.0.1:0").unwrap();
    let port = server.server_addr().to_ip().unwrap().port().to_string();
    let worker = std::thread::spawn(move || {
        for choice in [
            "pass",
            "violation",
            "violation",
            "violation",
            "pass",
            "pass",
        ] {
            let request = server
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
                .unwrap();
            request
                .respond(Response::from_string(
                    json!({"answers":{"tone":{"choice":choice,"probability":0.99}}}).to_string(),
                ))
                .unwrap();
        }
    });
    for code in [0, 1] {
        let result = report(cli(
            &root,
            &["bench", "--port", &port, "--format", "json"],
            code,
        ));
        for row in [&result["overall"], &result["rules"][0]] {
            assert_eq!(row["matched"], if code == 0 { 2 } else { 0 });
            assert_eq!(row["mismatched"], code);
            assert_eq!(row["needs_review"], code);
            assert_eq!(row["recall"], if code == 0 { 1.0 } else { 0.0 });
            assert!(row["avg_latency_ms"].is_number());
        }
        assert_eq!(
            result["failures"].as_array().unwrap().len(),
            2 * code as usize
        );
        assert!(!result.to_string().contains("Good"));
    }
    worker.join().unwrap();
}

fn git_fixture(root: &TempDir, args: &[&str]) {
    let output = Command::new("git")
        .current_dir(root.path())
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn git_scopes_use_the_right_snapshot_and_escalate() {
    let root = repo();
    let dir = root.path();
    let doc = dir.join("a space.md");
    let other = dir.join("unchanged.md");
    fs::write(&doc, "old").unwrap();
    fs::write(&other, "also old").unwrap();
    let entry = "schema_version: 1\nextends: base.yaml\nrules: []\n";
    fs::write(dir.join("base.yaml"), RULE).unwrap();
    fs::write(dir.join("rubric.yaml"), entry).unwrap();
    git_fixture(&root, &["init", "-q"]);
    git_fixture(&root, &["add", "."]);
    // Build a synthetic baseline without invoking commit hooks or a signing agent.
    let tree = Command::new("git")
        .arg("write-tree")
        .current_dir(dir)
        .output()
        .unwrap();
    let commit = Command::new("git")
        .current_dir(dir)
        .args([
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.org",
            "commit-tree",
            std::str::from_utf8(&tree.stdout).unwrap().trim(),
            "-m",
            "fixture",
        ])
        .output()
        .unwrap();
    git_fixture(
        &root,
        &[
            "update-ref",
            "HEAD",
            std::str::from_utf8(&commit.stdout).unwrap().trim(),
        ],
    );
    let server = Server::http("127.0.0.1:0").unwrap();
    let port = server.server_addr().to_ip().unwrap().port().to_string();
    let worker = std::thread::spawn(move || {
        for state in [
            "index", "working", "new", "working", "working", "also old", "working", "also old",
            "working", "also old", "also old",
        ] {
            let mut req = server
                .recv_timeout(Duration::from_secs(15))
                .unwrap()
                .unwrap();
            let body: Value = serde_json::from_reader(req.as_reader()).unwrap();
            assert_eq!(body["state"], state);
            req.respond(Response::from_string(
                json!({"answers":{"tone":{"choice":"pass","probability":1.0}}}).to_string(),
            ))
            .unwrap();
        }
    });
    let check = |args: &[&str], scope: &str, count: usize| {
        let result = report(cli(
            &root,
            &[&["run", "--no-state", "--port", &port][..], args].concat(),
            0,
        ));
        assert_eq!(result["scope"], scope);
        assert_eq!(result["findings"].as_array().unwrap().len(), count);
    };
    check(&["--git-changed"], "incremental", 0);
    fs::write(&doc, "index").unwrap();
    git_fixture(&root, &["add", "a space.md"]);
    fs::write(&doc, "working").unwrap();
    fs::write(dir.join("rubric.yaml"), "broken working copy").unwrap();
    check(&["--staged"], "incremental", 1);
    fs::write(dir.join("rubric.yaml"), entry).unwrap();
    fs::write(dir.join("new.md"), "new").unwrap();
    check(&["--git-changed", "--base", "HEAD"], "incremental", 2);
    check(&["--paths", "a space.md", "cases.json"], "incremental", 1);
    fs::remove_file(dir.join("new.md")).unwrap();
    check(&[], "full", 2);
    fs::create_dir_all(dir.join(".config/truing")).unwrap();
    fs::write(dir.join(".config/truing/gates.yaml"), "changed").unwrap();
    check(&["--paths", "a space.md"], "escalated-full", 2);
    fs::remove_file(dir.join(".config/truing/gates.yaml")).unwrap();
    fs::write(dir.join("base.yaml"), RULE.replace("reader", "author")).unwrap();
    check(&["--git-changed"], "escalated-full", 2);
    fs::write(dir.join("base.yaml"), RULE).unwrap();
    fs::remove_file(doc).unwrap();
    git_fixture(&root, &["add", "-u"]);
    check(&["--staged"], "escalated-full", 1);
    worker.join().unwrap();
    for args in [
        &["run", "--paths", "../bad"][..],
        &["run", "--base", "HEAD"],
        &["run", "--git-changed", "--staged"],
        &["run", "--git-changed", "--base", "invalid-ref"],
    ] {
        cli(&root, args, 2);
    }
}

#[test]
fn locked_sources_and_verified_facts_are_local_to_matching_slices() {
    let root = repo();
    let dir = root.path();
    fs::write(dir.join("check.py"), "print(1)").unwrap();
    let doc = dir.join("source.md");
    fs::write(&doc, "upstream\r\n").unwrap();
    let config = format!(
        "schema_version: 1\ngolden_cases: cases.json\nsource_locks:\n  source.md: '{}'\ngate_facts:\n  - rule_id: tone\n    paths: [source.md]\n    evidence: [check.py]\n    facts: ['Checks names', 'Blocks on mismatch']\n",
        truing::extract::sha256_text("upstream\r\n")
    );
    fs::write(dir.join("truing.yaml"), &config).unwrap();
    assert_eq!(report(cli(&root, &["run"], 0))["excluded"], 1);
    fs::write(&doc, "upstream\n").unwrap();
    fs::write(dir.join("other.md"), "other").unwrap();
    let collect = || {
        let scope = truing::scope::Scope::full(dir).unwrap();
        let cfg = truing::rules::load_config(dir).unwrap();
        truing::rules::load_rubric(dir, None).unwrap().rules[0]
            .collect_in(&scope, None, Some(&cfg))
            .unwrap()
            .0
    };
    let before = collect();
    assert_eq!(before[0].state, "other");
    assert!(before[1].state.contains("Checks names"));
    fs::write(
        dir.join("truing.yaml"),
        config.replace("Checks names", "Checks paths"),
    )
    .unwrap();
    let after = collect();
    assert_eq!(before[0], after[0]);
    assert_ne!(before[1].sha256, after[1].sha256);
    fs::remove_file(dir.join("check.py")).unwrap();
    cli(&root, &["validate"], 2);
    cli(&root, &["run", "--paths", "other.md"], 2);
}

#[test]
fn json_fields_keep_physical_lines_and_redact_decoded_hits() {
    let root = repo();
    let dir = root.path();
    fs::write(
        dir.join("rubric.yaml"),
        RULE.replace("*.md", "data.json").replace(
            "whole_file",
            "json_fields\n      fields: [frontmatter.description, targetDescriptions]",
        ),
    )
    .unwrap();
    let spec = truing::rules::load_rubric(dir, None)
        .unwrap()
        .rules
        .remove(0);
    let text = r#"{"other":"same",
        "frontmatter":{"description":
        "same\n\ncontinued"},
        "targetDescriptions":{"one":"same",
        "two":["last"]}}"#;
    let pieces = spec.extract_pieces("data.json", text).unwrap();
    assert_eq!(
        pieces.iter().map(|p| p.line).collect::<Vec<_>>(),
        [3, 3, 4, 5]
    );
    assert!(pieces[3].state.ends_with("last"));
    for n in 1..=8 {
        let data = format!(
            "{{{}\"targetDescriptions\":[\"pass\\u0077ord: abcdefgh1234\"]}}",
            "\r\n".repeat(n)
        );
        fs::write(dir.join("data.json"), &data).unwrap();
        let out = cli(&root, &["run"], 2);
        assert!(out.stdout.is_empty());
        assert_eq!(
            serde_json::from_slice::<Value>(&out.stderr).unwrap(),
            json!({"error":"privacy","rule_id":"tone","path":"data.json","line":n+1,"detector":"secret_prescan_assignment"})
        );
    }
    assert!(!dir.join(".test-home/.cache").exists());
}

#[test]
fn contextual_facts_do_not_suppress_prose() {
    let root = repo();
    let dir = root.path();
    fs::write(dir.join("a.md"), "Please explain the process.").unwrap();
    fs::write(
        dir.join("rubric.yaml"),
        RULE.replace("    flip: true", "    prefilter: note_fact\n    flip: true"),
    )
    .unwrap();
    fs::write(dir.join("truing.yaml"),"schema_version: 1\ngolden_cases: cases.json\ngate_facts:\n  - rule_id: tone\n    paths: [a.md]\n    evidence: [check.py]\n    facts: ['Checks SHA-256', 'Blocks on mismatch']\n").unwrap();
    fs::write(dir.join("check.py"), "print(1)").unwrap();
    let server = Server::http("127.0.0.1:0").unwrap();
    let port = server.server_addr().to_ip().unwrap().port().to_string();
    let worker = std::thread::spawn(move || {
        let mut req = server
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .unwrap();
        let body: Value = serde_json::from_reader(req.as_reader()).unwrap();
        assert!(body["state"].as_str().unwrap().contains("Checks SHA-256"));
        req.respond(Response::from_string(
            json!({"answers":{"tone":{"choice":"pass","probability":1.0}}}).to_string(),
        ))
        .unwrap();
    });
    let result = report(cli(&root, &["run", "--port", &port], 0));
    assert_eq!(result["skipped"], 0);
    worker.join().unwrap();
}
#[test]
fn required_delivery_is_not_an_empty_intersection() {
    let root = repo();
    fs::write(
        root.path().join("rubric.yaml"),
        RULE.replace("*.md", "@delivery/commit*.md"),
    )
    .unwrap();
    fs::write(root.path().join("input.md"), "input").unwrap();
    let result = cli(&root, &["run", "--paths", "input.md"], 2);
    assert!(String::from_utf8_lossy(&result.stderr).contains("InsufficientCoverage"));
}

#[test]
fn path_denials_have_no_invented_line() {
    let root = repo();
    fs::write(
        root.path().join("rubric.yaml"),
        RULE.replace("*.md", "fixture.key"),
    )
    .unwrap();
    fs::write(root.path().join("fixture.key"), "synthetic").unwrap();
    let out = cli(&root, &["run", "--paths", "./fixture.key"], 2);
    assert_eq!(
        serde_json::from_slice::<Value>(&out.stderr).unwrap(),
        json!({"error":"privacy","rule_id":"tone","path":"fixture.key","line":null,"detector":"denylisted_key_or_vault"})
    );
}

#[test]
fn locked_word_table_style_keeps_the_privacy_boundary() {
    let root = repo();
    let dir = root.path();
    for (value, code) in [
        ("GridTable4Accent1", 0),
        ("GridTable4Accent9", 2),
        ("aB3cD5eF7gH9jK2mN4", 2),
    ] {
        let text = format!(r#"<w:tblStyle w:val="{value}"/>"#);
        fs::write(dir.join("source.md"), &text).unwrap();
        let config = format!(
            "schema_version: 1\ngolden_cases: cases.json\nsource_locks:\n  source.md: '{}'\n",
            truing::extract::sha256_text(&text)
        );
        fs::write(dir.join("truing.yaml"), config).unwrap();
        let output = cli(&root, &["run"], code);
        if code == 0 {
            assert_eq!(report(output)["excluded"], 1);
        } else {
            let error: Value = serde_json::from_slice(&output.stderr).unwrap();
            assert_eq!(error["detector"], "secret_prescan_high_entropy");
        }
    }
}
