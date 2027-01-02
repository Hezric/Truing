use clap::{Args, Parser, Subcommand, ValueEnum};
use serde_json::{Value, json};
use std::{collections::HashMap, fs, path::PathBuf, process::ExitCode};
use std::{path::Path, sync::Arc};
use truing::policy::{Policy, account_home};
use truing::{
    Profile, Slice,
    cache::{DiskCache, Exemption},
    engine::*,
    extract::{resolve_repo_file, safe_root},
    rules::{self, SCHEMA_VERSION},
    scope::Scope,
};

#[derive(Parser)]
#[command(version, about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}
#[derive(Subcommand)]
enum Command {
    /// Check the local configuration, rubric and rule bindings without inference.
    Validate(Project),
    /// Evaluate selected text using the host policy (local by default).
    Run(Run),
    /// Score every declared golden case without cached decisions or exemptions.
    Bench(Run),
    /// Measure accuracy, coverage and Brier score from a JSON array of gold cases.
    Eval { gold: PathBuf },
    /// Show active rules and cache configuration without contacting a server.
    Status(Project),
    /// Inspect or clear cached decisions without contacting a server.
    Cache(CacheCmd),
}
#[derive(Args)]
struct CacheCmd {
    #[command(subcommand)]
    action: CacheAction,
}
#[derive(Subcommand)]
enum CacheAction {
    /// Remove cached verdict entries and singleflight lock files owned by Truing.
    Clear {
        /// Override the per-user cache directory.
        #[arg(long)]
        dir: Option<PathBuf>,
    },
}
#[derive(Args)]
struct Project {
    #[arg(default_value = ".")]
    path: PathBuf,
    /// Rubric relative to the project root.
    #[arg(long)]
    rubric: Option<PathBuf>,
}
#[derive(Clone, Copy, Debug, ValueEnum)]
enum Backend {
    Systemone,
    Openai,
    Ollama,
    GithubModels,
}
#[derive(Args)]
struct Run {
    #[command(flatten)]
    project: Project,
    #[arg(long,default_value="json",value_parser=["json"])]
    format: String,
    #[arg(long, value_enum, default_value = "systemone")]
    backend: Backend,
    /// Local IPv4 loopback port (8080 or 11434 for Ollama).
    #[arg(long,value_parser=clap::value_parser!(u16).range(1..))]
    port: Option<u16>,
    /// Model name required for chat protocols.
    #[arg(long, default_value = "")]
    model: String,
    /// Require this model digest in every response, subject to host policy.
    #[arg(long)]
    model_sha256: Option<String>,
    /// Disable persistent decisions.
    #[arg(long, visible_alias = "no-state", conflicts_with = "cache_dir")]
    no_cache: bool,
    /// Override the per-user cache directory.
    #[arg(long)]
    cache_dir: Option<PathBuf>,
    /// Refresh only pending decisions.
    #[arg(long)]
    recheck_review: bool,
    /// Restrict selectors to these project-relative files or directories.
    #[arg(long,num_args=1..,conflicts_with_all=["git_changed","staged"])]
    paths: Vec<String>,
    /// Check changes against HEAD, including untracked files.
    #[arg(long, conflicts_with = "staged")]
    git_changed: bool,
    #[arg(long, requires = "git_changed")]
    base: Option<String>,
    /// Check staged changes using index blobs.
    #[arg(long)]
    staged: bool,
}
impl Run {
    fn port(&self) -> u16 {
        self.port
            .unwrap_or(if matches!(self.backend, Backend::Ollama) {
                11434
            } else {
                8080
            })
    }

    fn endpoint(&self, policy: &Policy) -> Result<String, EngineError> {
        if matches!(self.backend, Backend::GithubModels) {
            if self.port.is_some() {
                return Err(EngineError::Config(
                    "GitHub Models uses a fixed endpoint".into(),
                ));
            }
            return Ok(GITHUB_MODELS_ENDPOINT.into());
        }
        if self.port.is_none()
            && let Some(endpoint) = &policy.endpoint
        {
            return Ok(endpoint.clone());
        }
        Ok(format!("http://127.0.0.1:{}", self.port()))
    }
    fn backend(
        &self,
        url: &str,
        policy: &Arc<Policy>,
        transport: &UreqTransport,
    ) -> Result<DecisionBackend<UreqTransport>, EngineError> {
        let config = match self.backend {
            Backend::Systemone => BackendConfig::systemone(url),
            Backend::Openai => {
                let token = if !truing::policy::loopback(url)? {
                    std::env::var("TRUING_OPENAI_API_KEY").ok()
                } else {
                    None
                };
                BackendConfig::openai_compatible(url, &self.model, token)
            }
            Backend::Ollama => BackendConfig::ollama(url, &self.model),
            Backend::GithubModels => BackendConfig::github_models(
                &self.model,
                std::env::var("GITHUB_TOKEN").map_err(|_| {
                    EngineError::Unavailable("GitHub Models requires GITHUB_TOKEN".into())
                })?,
            ),
        };
        Ok(DecisionBackend::new(config, transport.clone())?.with_policy(Arc::clone(policy)))
    }
}
fn metrics(cases: &[GoldCase], elapsed: std::time::Duration) -> Result<Value, EngineError> {
    let s = CalibrationStats::from_gold(cases)?;
    let tp = s.true_positive as f64;
    Ok(json!({
        "matched": s.true_positive + s.true_negative,
        "mismatched": s.false_positive + s.false_negative,
        "needs_review": s.needs_review,
        "precision": (s.confirmed_violation > 0).then(|| tp / s.confirmed_violation as f64),
        "recall": tp / (s.true_positive + s.false_negative + s.review_on_violation) as f64,
        "avg_latency_ms": elapsed.as_secs_f64() * 1000.0 / s.total as f64,
    }))
}

fn benchmark<B: DecisionClient>(
    rules: &[rules::RuleSpec],
    cases: Vec<rules::GoldenCase>,
    backend: impl Fn() -> Result<B, EngineError>,
) -> Result<(u8, Value), EngineError> {
    let mut scores = Vec::with_capacity(cases.len());
    let mut elapsed = std::time::Duration::ZERO;
    let mut reports = vec![];
    let mut failures = vec![];
    let profile = Profile {
        model_sha256: [0; 32],
        revision: "bench",
    };
    for spec in rules {
        let start = scores.len();
        let before = elapsed;
        let rule = spec.to_rule();
        for (index, case) in cases
            .iter()
            .enumerate()
            .filter(|(_, c)| c.rule_id == spec.id)
        {
            let slice = Slice {
                path: String::new(),
                line: index + 1,
                state: case.state.clone(),
            };
            let clock = std::time::Instant::now();
            let actual = evaluate_with_cache(
                &profile,
                &rule,
                &slice,
                spec.min_confidence,
                None,
                &mut HashMap::new(),
                &backend,
            )?
            .decision;
            elapsed += clock.elapsed();
            if actual == Decision::NeedsReview
                || (actual == Decision::Violation) != case.expected_violation
            {
                failures.push(json!({"case":index+1,"rule_id":spec.id,"actual":actual}));
            }
            scores.push(GoldCase {
                expected: if case.expected_violation {
                    truing::Verdict::Violation
                } else {
                    truing::Verdict::Pass
                },
                actual,
                probability: None,
            });
        }
        let mut report = metrics(&scores[start..], elapsed - before)?;
        report["rule_id"] = json!(spec.id);
        reports.push(report);
    }
    Ok((
        u8::from(!failures.is_empty()),
        json!({"version":SCHEMA_VERSION,
        "overall":metrics(&scores,elapsed)?,"rules":reports,"failures":failures}),
    ))
}

fn cache_dir_path(home: &Path, cwd: &Path, dir: Option<&PathBuf>) -> PathBuf {
    match dir {
        Some(dir) if dir.is_absolute() => dir.clone(),
        Some(dir) => cwd.join(dir),
        None => home.join(".cache/truing"),
    }
}

fn execute(cmd: &Command, home: &Path, cwd: &Path) -> Result<(u8, Value), EngineError> {
    let mut policy = Policy::load(home)?;
    if let Command::Cache(cache) = cmd {
        return match &cache.action {
            CacheAction::Clear { dir } => {
                let path = policy.cache_path(&cache_dir_path(home, cwd, dir.as_ref()))?;
                let stats = truing::cache::clear_cache(&path).map_err(EngineError::Cache)?;
                Ok((
                    0,
                    json!({
                        "version":SCHEMA_VERSION,
                        "cache_dir":path.to_string_lossy(),
                        "removed_verdicts":stats.verdicts,
                        "removed_locks":stats.locks,
                        "removed_bytes":stats.bytes,
                    }),
                ))
            }
        };
    }
    let project = match cmd {
        Command::Cache(_) => unreachable!(),
        Command::Eval { gold } => {
            let root = safe_root(cwd).map_err(EngineError::Privacy)?;
            policy.check_path(&root)?;
            let path = resolve_repo_file(&root, gold).map_err(EngineError::Privacy)?;
            let data = fs::read(path).map_err(|e| EngineError::Config(e.to_string()))?;
            let cases: Vec<GoldCase> = serde_json::from_slice(&data)
                .map_err(|_| EngineError::Config("invalid gold cases".into()))?;
            let stats = CalibrationStats::from_gold(&cases)?;
            return Ok((
                if stats.total == 0 { 2 } else { 0 },
                json!({"version":SCHEMA_VERSION,"total":stats.total,"accuracy":stats.accuracy(),"coverage":stats.coverage(),"brier_score":stats.brier_score(),"needs_review":stats.needs_review}),
            ));
        }
        Command::Validate(p) | Command::Status(p) => p,
        Command::Run(run) | Command::Bench(run) => &run.project,
    };
    let project_path = if project.path.is_absolute() {
        project.path.clone()
    } else {
        cwd.join(&project.path)
    };
    let root = safe_root(&project_path).map_err(EngineError::Privacy)?;
    policy.check_path(&root)?;
    let mut endpoint = String::new();
    let mut transport = UreqTransport::default();
    let mut cache_path = None;
    if let Command::Run(run) | Command::Bench(run) = cmd {
        endpoint = run.endpoint(&policy)?;
        transport = UreqTransport::for_project(&policy, &root, &endpoint)?;
        if endpoint == GITHUB_MODELS_ENDPOINT && !matches!(run.backend, Backend::GithubModels) {
            return Err(EngineError::Config(
                "select --backend github-models for the GitHub Models endpoint".into(),
            ));
        }
        if run.cache_dir.is_some()
            && (policy.model_sha256.is_some() || policy.expected_fingerprint.is_some())
        {
            return Err(EngineError::Config(
                "host-pinned decisions use the account cache".into(),
            ));
        }
        policy.check_digest(run.model_sha256.as_deref())?;
        if matches!(cmd, Command::Run(_))
            && !run.no_cache
            && (policy.model_sha256.is_some() || policy.expected_fingerprint.is_some())
        {
            let path = cache_dir_path(home, cwd, run.cache_dir.as_ref());
            cache_path = Some(policy.cache_path(&path)?);
        }
    }
    let policy = Arc::new(policy);
    let mut scope = match cmd {
        Command::Run(r) => Scope::new(&root, &r.paths, r.git_changed, r.base.as_deref(), r.staged),
        _ => Scope::full(&root),
    }
    .map_err(EngineError::Config)?;
    let config = rules::config_in(&scope).map_err(EngineError::Config)?;
    let mut rubric = rules::rubric_in(&scope, config.rubric.as_deref(), rules::today_utc())
        .map_err(EngineError::Config)?;
    let mut selected = 0..rubric.rules.len();
    let requested = project
        .rubric
        .as_deref()
        .map(|p| scope.resolve(p))
        .transpose()
        .map_err(EngineError::Privacy)?;
    let mut found = requested.is_none() || requested == rubric.path;
    for path in &config.additional_rubrics {
        let extra = rules::rubric_in(&scope, Some(path), rules::today_utc())
            .map_err(EngineError::Config)?;
        let start = rubric.rules.len();
        rubric.rules.extend(extra.rules);
        rubric.bases.extend(extra.bases);
        if requested == extra.path {
            selected = start..rubric.rules.len();
            found = true;
        }
    }
    if !found {
        return Err(EngineError::Config(
            "declare --rubric in truing.yaml".into(),
        ));
    }
    config
        .check_gates(&rubric.rules)
        .map_err(EngineError::Config)?;
    scope.protect(&config, &rubric);
    let cases = rules::golden_in(&scope, &config.golden_cases, &rubric.rules)
        .map_err(EngineError::Config)?;
    let (Command::Run(run) | Command::Bench(run)) = cmd else {
        return Ok((
            0,
            json!({"version":SCHEMA_VERSION,"rules":rubric.rules[selected].iter().map(|r|json!({"id":r.id,"rule_sha":r.rule_sha,"expired_exemptions":r.expired_exemptions(rules::today_utc()).len()})).collect::<Vec<_>>(),"persistent_cache":policy.model_sha256.is_some()||policy.expected_fingerprint.is_some(),"gpu_utilization_limit":policy.gpu_utilization_limit()}),
        ));
    };
    if !matches!(run.backend, Backend::Systemone) && run.model.trim().is_empty() {
        return Err(EngineError::Config("--model is required for chat".into()));
    }
    if matches!(cmd, Command::Bench(_)) {
        if project.rubric.is_some()
            || run.cache_dir.is_some()
            || run.staged
            || run.git_changed
            || !run.paths.is_empty()
            || run.recheck_review
        {
            return Err(EngineError::Config(
                "bench always scores all rubrics without a cache".into(),
            ));
        }
        return benchmark(&rubric.rules, cases, || {
            run.backend(&endpoint, &policy, &transport)
        });
    }
    let mut excluded = 0;
    let mut jobs = vec![];
    let mut outcomes = vec![];
    // No source leaves the process before all selectors have passed privacy checks.
    for spec in &rubric.rules[selected] {
        let delivery = truing::extract::delivery_pattern(&spec.selector.paths).is_some();
        if delivery {
            let dir = truing::extract::delivery_dir(&account_home()?, &root)
                .map_err(EngineError::Privacy)?;
            policy.check_endpoint(&dir, &endpoint)?;
        }
        let (pieces, stats) = spec
            .collect_in(&scope, None, Some(&config))
            .map_err(EngineError::Privacy)?;
        if let Some(b) = stats.blocked_paths.first() {
            return Err(EngineError::Privacy(json!({"error":"privacy","rule_id":spec.id,"path":b.path,"line":b.line,"detector":b.reason}).to_string()));
        }
        excluded += stats.excluded;
        let empty_ok = stats.files_seen == stats.excluded
            && (stats.excluded > 0 || !delivery && scope.label() == "incremental");
        if stats.parse_errors != 0 || pieces.is_empty() && !spec.allow_empty && !empty_ok {
            outcomes.push(Outcome::InsufficientCoverage(spec.id.clone()));
        }
        jobs.push((spec, pieces));
    }
    if !outcomes.is_empty() {
        return Err(EngineError::InsufficientCoverage(
            "missing or unreadable input".into(),
        ));
    }
    let digest = policy.model_sha256.as_deref();
    let mut cache: Box<dyn truing::Results> = if let Some(path) = cache_path {
        Box::new(
            DiskCache::open(path)
                .map_err(EngineError::Cache)?
                .recheck_review(run.recheck_review),
        )
    } else {
        Box::new(HashMap::new())
    };
    let mut model_sha256 = [0; 32];
    if let Some(sha) = digest {
        for (i, b) in model_sha256.iter_mut().enumerate() {
            *b = u8::from_str_radix(&sha[2 * i..2 * i + 2], 16).unwrap();
        }
    }
    let mut findings = vec![];
    let mut skipped = 0;
    for (spec, pieces) in jobs {
        let rule = spec.to_rule();
        let revision = json!([
            "binary-v2",
            format!("{:?}", run.backend),
            endpoint,
            policy.expected_fingerprint,
            run.model,
            spec.rule_sha
        ])
        .to_string();
        let profile = Profile {
            model_sha256,
            revision: &revision,
        };
        for piece in pieces {
            if spec.prefilter_piece(&piece).is_some() {
                skipped += 1;
                continue;
            }
            let slice = Slice::from(piece);
            let exemption = spec
                .exemption_applies(&slice)
                .then(|| Exemption::rule_path(&spec.id, &slice.path));
            let result = evaluate_with_cache(
                &profile,
                &rule,
                &slice,
                spec.min_confidence,
                exemption.as_ref(),
                cache.as_mut(),
                || run.backend(&endpoint, &policy, &transport),
            )?;
            outcomes.push(result.outcome());
            let mut finding = json!({"rule_id":rule.id,"path":slice.path,"line":slice.line,"verdict":result.decision,"disposition":result.disposition,"cached":result.cached});
            if let Some(reason) = result.review_reason {
                finding["review_reason"] = json!(reason);
                finding["primary_probability"] = json!(result.primary_probability);
                finding["flip_probability"] = json!(result.flip_probability);
            }
            findings.push(finding);
        }
    }
    Ok((
        exit_code(&outcomes),
        json!({"version":SCHEMA_VERSION,"scope":scope.label(),"excluded":excluded,"findings":findings,"skipped":skipped}),
    ))
}

fn diagnostic(error: &EngineError) -> String {
    if let EngineError::Privacy(message) = error
        && message.starts_with('{')
    {
        return message.clone();
    }
    format!("truing: {error:?}")
}

fn run_cli(cli: Cli, home: Result<PathBuf, EngineError>, cwd: &Path) -> u8 {
    match home.and_then(|home| execute(&cli.command, &home, cwd)) {
        Ok((code, report)) => {
            println!("{report}");
            code
        }
        Err(error) => {
            eprintln!("{}", diagnostic(&error));
            error.exit_code()
        }
    }
}

fn main() -> ExitCode {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    ExitCode::from(run_cli(Cli::parse(), account_home(), &cwd))
}

#[cfg(test)]
#[allow(dead_code)]
pub(crate) fn run_test_cli(home: &Path, cwd: &Path, args: &[&str]) -> (u8, Vec<u8>, Vec<u8>) {
    let argv = std::iter::once("truing").chain(args.iter().copied());
    match Cli::try_parse_from(argv) {
        Ok(cli) => match execute(&cli.command, home, cwd) {
            Ok((code, report)) => (code, format!("{report}\n").into_bytes(), Vec::new()),
            Err(error) => (
                error.exit_code(),
                Vec::new(),
                format!("{}\n", diagnostic(&error)).into_bytes(),
            ),
        },
        Err(err) => {
            let code = u8::try_from(err.exit_code()).unwrap_or(2);
            let rendered = err.to_string().into_bytes();
            if err.use_stderr() {
                (code, Vec::new(), rendered)
            } else {
                (code, rendered, Vec::new())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{thread, time::Duration};
    use tiny_http::{Response, Server};
    #[test]
    fn reviews_reduce_recall_and_precision_uses_only_predicted_violations() {
        use truing::Verdict::{Pass, Violation};
        let cases = [
            (Violation, Decision::Violation),
            (Pass, Decision::Violation),
            (Violation, Decision::Pass),
            (Violation, Decision::NeedsReview),
        ]
        .map(|(expected, actual)| GoldCase {
            expected,
            actual,
            probability: None,
        });
        let report = metrics(&cases, Duration::from_millis(10)).unwrap();
        assert_eq!(report["precision"], 0.5);
        assert_eq!(report["recall"], 1.0 / 3.0);
        assert_eq!(report["avg_latency_ms"], 2.5);
        assert!(metrics(&cases[2..], Duration::ZERO).unwrap()["precision"].is_null());
    }

    fn run(home: &Path, root: &Path, extra: &[&str]) -> Result<(u8, Value), EngineError> {
        let cmd = Cli::parse_from(
            ["truing", "run", root.to_str().unwrap()]
                .into_iter()
                .chain(extra.iter().copied()),
        );
        execute(&cmd.command, home, root)
    }
    fn policy(home: &Path, value: Value) {
        let dir = home.join(".config/truing");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("policy.yaml"), value.to_string()).unwrap();
    }
    #[test]
    fn host_checks_precede_input_and_cache() {
        let home = tempfile::tempdir().unwrap();
        let repo = tempfile::tempdir().unwrap();
        let root = repo.path();
        let home = home.path();
        fs::write(root.join("truing.yaml"), "bad config").unwrap();
        policy(home, json!({"schema_version":1,"deny_roots":[root]}));
        assert!(matches!(
            run(home, root, &["--no-state"]),
            Err(EngineError::Privacy(_))
        ));
        policy(
            home,
            json!({"schema_version":1,"loopback_only_roots":[root]}),
        );
        assert!(
            matches!(run(home,root,&["--backend","github-models","--model","demo"]),Err(EngineError::Privacy(s)) if s.contains("loopback"))
        );
        policy(
            home,
            json!({"schema_version":1,"endpoint":"http://127.0.0.1:7777","model_sha256":"b".repeat(64)}),
        );
        assert!(
            matches!(run(home,root,&["--port","8080"]),Err(EngineError::Config(s)) if s.contains("endpoint"))
        );
        assert!(
            matches!(run(home,root,&["--model-sha256",&"a".repeat(64)]),Err(EngineError::Config(s)) if s.contains("digest"))
        );
        assert!(!home.join(".cache").exists());
        policy(
            home,
            json!({"schema_version":1,"deny_roots":["../relative"]}),
        );
        assert!(Policy::load(home).is_err());
    }

    #[test]
    fn fingerprint_checked_on_both_calls_and_violation_blocks_on_hits() {
        let home = tempfile::tempdir().unwrap();
        let repo = tempfile::tempdir().unwrap();
        let root = repo.path();
        let home = home.path();
        fs::write(
            root.join("truing.yaml"),
            "schema_version: 1\ngolden_cases: cases.json\n",
        )
        .unwrap();
        fs::write(root.join("cases.json"),r#"[{"rule_id":"tone","state":"Good","expected_violation":false},{"rule_id":"tone","state":"Bad","expected_violation":true}]"#).unwrap();
        fs::write(root.join("a.md"), "Sample paragraph.").unwrap();
        fs::write(root.join("rubric.yaml"),"schema_version: 1\nrules:\n  - id: tone\n    selector: {paths: [a.md], extract: whole_file}\n    primitive: noul\n    instructions: Does the paragraph contain an insult?\n    flip: true\n").unwrap();
        let server = Server::http("127.0.0.1:0").unwrap();
        let mut config = json!({"schema_version":1,"expected_fingerprint":"pinned","endpoint":format!("http://{}",server.server_addr())});
        policy(home, config.clone());
        let worker = thread::spawn(move || {
            for fp in ["pinned", "wrong", "pinned", "pinned"] {
                let request = server
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap()
                    .unwrap();
                request.respond(Response::from_string(json!({"system_fingerprint":fp,"answers":{"tone":{"choice":"violation","probability":0.96}}}).to_string())).unwrap();
            }
        });
        assert_eq!(run(home, root, &[]).unwrap_err().exit_code(), 2);
        let verdicts = fs::read_dir(home.join(".cache/truing"))
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".verdict"))
            .count();
        assert_eq!(verdicts, 0);
        assert_eq!(run(home, root, &[]).unwrap().0, 1);
        worker.join().unwrap();
        let (code, report) = run(home, root, &[]).unwrap();
        assert_eq!(code, 1);
        assert_eq!(report["findings"][0]["cached"], true);
        assert_eq!(report["findings"][0]["disposition"], "blocking");
        policy(
            home,
            json!({"schema_version":1,"advisory_only_roots":[root]}),
        );
        assert_eq!(run(home, root, &[]).unwrap_err().exit_code(), 2);
        config["deny_roots"] = json!([root]);
        policy(home, config);
        assert_eq!(run(home, root, &[]).unwrap_err().exit_code(), 2);
    }

    #[test]
    fn gateway_fingerprint_object_invalidates_cache_after_parameter_switch() {
        let home = tempfile::tempdir().unwrap();
        let repo = tempfile::tempdir().unwrap();
        let root = repo.path();
        let home = home.path();
        fs::write(
            root.join("truing.yaml"),
            "schema_version: 1\ngolden_cases: cases.json\n",
        )
        .unwrap();
        fs::write(
            root.join("cases.json"),
            r#"[{"rule_id":"tone","state":"Good","expected_violation":false},{"rule_id":"tone","state":"Bad","expected_violation":true}]"#,
        )
        .unwrap();
        fs::write(root.join("a.md"), "Sample paragraph.").unwrap();
        fs::write(
            root.join("rubric.yaml"),
            "schema_version: 1\nrules:\n  - id: tone\n    selector: {paths: [a.md], extract: whole_file}\n    primitive: noul\n    instructions: Does the paragraph contain an insult?\n    flip: true\n",
        )
        .unwrap();
        let model = "a".repeat(64);
        let fingerprint_a = json!({
            "schema_version": 1,
            "extractor_version": "jev-slicer-1",
            "policy_revision": 1,
            "model_sha256": model,
            "runtime_id": "llama.cpp-b13537-cu135-cuda",
            "params_sha256": "b".repeat(64),
            "alias": "elephant-1-9b-q4",
            "contract_revision": 1
        });
        let mut fingerprint_b = fingerprint_a.clone();
        fingerprint_b["params_sha256"] = json!("c".repeat(64));
        let digest_a = truing::policy::fingerprint_digest(&fingerprint_a).unwrap();
        let digest_b = truing::policy::fingerprint_digest(&fingerprint_b).unwrap();
        assert_ne!(digest_a, digest_b);
        let server = Server::http("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}", server.server_addr());
        policy(
            home,
            json!({
                "schema_version": 1,
                "expected_fingerprint": digest_a,
                "model_sha256": model,
                "endpoint": endpoint
            }),
        );
        let worker = thread::spawn(move || {
            for fingerprint in [
                fingerprint_a.clone(),
                fingerprint_a,
                fingerprint_b.clone(),
                fingerprint_b,
            ] {
                let request = server
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap()
                    .unwrap();
                request
                    .respond(Response::from_string(
                        json!({
                            "model_sha256": "a".repeat(64),
                            "fingerprint": fingerprint,
                            "answers": {
                                "tone": {"choice": "violation", "probability": 0.96}
                            }
                        })
                        .to_string(),
                    ))
                    .unwrap();
            }
        });
        let first = run(home, root, &[]).unwrap();
        assert_eq!(first.0, 1);
        assert_eq!(first.1["findings"][0]["cached"], false);
        let second = run(home, root, &[]).unwrap();
        assert_eq!(second.0, 1);
        assert_eq!(second.1["findings"][0]["cached"], true);
        policy(
            home,
            json!({
                "schema_version": 1,
                "expected_fingerprint": digest_b,
                "model_sha256": model,
                "endpoint": endpoint
            }),
        );
        let third = run(home, root, &[]).unwrap();
        assert_eq!(third.0, 1);
        assert_eq!(third.1["findings"][0]["cached"], false);
        worker.join().unwrap();
    }

    #[test]
    fn missing_gateway_fingerprint_identity_is_rejected_without_cache() {
        let home = tempfile::tempdir().unwrap();
        let repo = tempfile::tempdir().unwrap();
        let root = repo.path();
        let home = home.path();
        fs::write(
            root.join("truing.yaml"),
            "schema_version: 1\ngolden_cases: cases.json\n",
        )
        .unwrap();
        fs::write(
            root.join("cases.json"),
            r#"[{"rule_id":"tone","state":"Good","expected_violation":false},{"rule_id":"tone","state":"Bad","expected_violation":true}]"#,
        )
        .unwrap();
        fs::write(root.join("a.md"), "Sample paragraph.").unwrap();
        fs::write(
            root.join("rubric.yaml"),
            "schema_version: 1\nrules:\n  - id: tone\n    selector: {paths: [a.md], extract: whole_file}\n    primitive: noul\n    instructions: Does the paragraph contain an insult?\n    flip: true\n",
        )
        .unwrap();
        let server = Server::http("127.0.0.1:0").unwrap();
        policy(
            home,
            json!({
                "schema_version": 1,
                "expected_fingerprint": "a".repeat(64),
                "model_sha256": "a".repeat(64),
                "endpoint": format!("http://{}", server.server_addr())
            }),
        );
        let worker = thread::spawn(move || {
            let request = server
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
                .unwrap();
            request
                .respond(Response::from_string(
                    json!({"model_sha256": "a".repeat(64), "answers": {"tone": {"choice": "violation", "probability": 0.96}}}).to_string(),
                ))
                .unwrap();
        });
        assert_eq!(run(home, root, &[]).unwrap_err().exit_code(), 2);
        worker.join().unwrap();
        let verdicts = fs::read_dir(home.join(".cache/truing"))
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".verdict"))
            .count();
        assert_eq!(verdicts, 0);
    }

    #[test]
    #[ignore = "non-production fixture: set TRUING_FIXTURE_ENDPOINT and TRUING_FIXTURE_MODEL (optional TRUING_FIXTURE_FINGERPRINT)"]
    fn isolated_gateway_fixture_direct_client() {
        let endpoint = std::env::var("TRUING_FIXTURE_ENDPOINT").expect("fixture endpoint");
        let fingerprint = std::env::var("TRUING_FIXTURE_FINGERPRINT").ok();
        let model = std::env::var("TRUING_FIXTURE_MODEL").expect("fixture model digest");
        let home = tempfile::tempdir().unwrap();
        let repo = tempfile::tempdir().unwrap();
        let root = repo.path();
        let home = home.path();
        fs::write(
            root.join("truing.yaml"),
            "schema_version: 1\ngolden_cases: cases.json\n",
        )
        .unwrap();
        fs::write(
            root.join("cases.json"),
            r#"[{"rule_id":"tone","state":"Good","expected_violation":false},{"rule_id":"tone","state":"Bad","expected_violation":true}]"#,
        )
        .unwrap();
        fs::write(root.join("a.md"), "fixture paragraph").unwrap();
        fs::write(
            root.join("rubric.yaml"),
            "schema_version: 1\nrules:\n  - id: tone\n    selector: {paths: [a.md], extract: whole_file}\n    primitive: noul\n    instructions: Is this fixture harmful?\n    flip: true\n",
        )
        .unwrap();
        let mut config = json!({
            "schema_version": 1,
            "allow_remote": false,
            "endpoint": endpoint,
            "model_sha256": model
        });
        if let Some(fingerprint) = fingerprint {
            config["expected_fingerprint"] = json!(fingerprint);
        }
        policy(home, config);
        let (code, report) = run(home, root, &[]).unwrap();
        assert!(code <= 1, "{report}");
        assert_eq!(report["findings"].as_array().unwrap().len(), 1);
        assert_eq!(report["findings"][0]["cached"], false);
        let (second_code, second) = run(home, root, &[]).unwrap();
        assert_eq!(second_code, code);
        assert_eq!(second["findings"][0]["cached"], true);
    }
}
