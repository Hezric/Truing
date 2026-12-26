<div align="center">
  <h1>🧭 Truing</h1>
  <p>Semantic linting powered by decision models — quiet, cached, and built for CI.</p>
  <p><a href="https://github.com/Hezric/Truing/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/Hezric/Truing/actions/workflows/ci.yml/badge.svg?branch=main"></a>
  <a href="LICENSE"><img alt="MIT" src="https://img.shields.io/badge/license-MIT-blue"></a></p>
  <p><a href="README.md">English</a> · <a href="README.zh-CN.md">简体中文</a></p>
</div>

## The Problem

Teams have two ways to check a repository today, and neither covers semantic rules well:

- **Regex and AST linters** (`ruff`, `eslint`, `clippy`) are fast, offline, and deterministic — ideal for CI, but blind to meaning. They cannot tell whether a paragraph breaks a stated rule or contradicts a contract.
- **Chatty AI PR bots** can read meaning, but they re-read unchanged text, write essays nobody asked for, drift across runs, and cannot gate CI with a reliable exit code.

Truing is a single-binary Rust CLI that fills the gap between them: **semantic linting powered by decision models**, designed to behave as quietly, incrementally, and deterministically as a traditional linter.

## Comparison

| Capability | Truing (decision-model lint) | Regex / AST linters (`ruff`, `eslint`) | Chatty AI PR bots |
| --- | :---: | :---: | :---: |
| Understands semantic & architectural rules | ✓ | ✗ | ✓ |
| Atomic single-predicate verdicts (no essays) | ✓ | ✓ | ✗ |
| Content-addressed slice cache (zero calls when unchanged) | ✓ | ✗ | ✗ |
| Runs locally / offline on CPU | ✓ | ✓ | ✗ |
| Deterministic exit codes for CI & git hooks | ✓ | ✓ | ✗ |

## How It Works

- **Decision models, not chatty review bots.** Atomic single-predicate rules, flipped-option order checks, and confidence thresholds return clean `pass`, `violation`, or review-needed verdicts instead of paragraphs. The benchmark targets local decision models such as [baselabs/elephant-1](https://huggingface.co/baselabs/elephant-1) (`/v1/systemone`), and the CLI also supports local OpenAI-compatible and Ollama chat servers.
- **Content-addressed incremental caching.** Edit a document or insert a paragraph at the top, and unchanged slices keep their verdicts without being re-read. The cache is checked before fetching assets or starting a model, so a fully cached run finishes with zero model startup.
- **Built for existing schedulers.** Truing leaves syntax and style linting to your language tools. The repository ships root entry points for [`.pre-commit-hooks.yaml`](.pre-commit-hooks.yaml) (`prek` / `pre-commit`), [`lefthook.yml`](lefthook.yml), and the GitHub Actions composite [`action.yml`](action.yml), emitting structured JSON so checks stay reproducible.

## Install

With stable Rust, run from the repository root:

```sh
cargo install --path . --locked
```

If you already have a command named `truing`, try `cargo run --locked -- --version` first.

## Use with an agent

Give your coding agent this prompt.

```text
From a checkout of Hezric/Truing, run cargo install --path . --locked. Preserve any existing tool with the same name. Verify with truing --version. Install the truing skill through my existing skill manager. If none is available, ask before using npx skills add Hezric/Truing -g.
```

The [Vercel skills CLI](https://github.com/vercel-labs/skills) requires Node.js 22.20 or later.

## Use

Create [`rubric.yaml`](schemas/rubric.schema.json) in your project. This example asks one question about each paragraph in the README.

```yaml
schema_version: 1
rules:
  - id: tone
    selector:
      paths: ["README.md"]
      extract: whole_file
    primitive: noul
    instructions: Does this text insult the reader?
    flip: true
```

Declare the golden set in [`truing.yaml`](schemas/config.schema.json). Commit a violation and a pass for every rule, including inherited rules. Keep the examples and add a synthetic reproduction whenever a decision goes wrong.

```yaml
schema_version: 1
golden_cases: cases.json
```

Save these examples in `cases.json`.

```json
[
  {"rule_id":"tone","state":"Please try again.","expected_violation":false},
  {"rule_id":"tone","state":"You are an idiot.","expected_violation":true}
]
```

Start a local model server that supports `/v1/systemone` on IPv4 loopback port 8080. Truing leaves model installation and startup to you. Both `validate` and `status` work offline.

```sh
truing validate
truing status
truing run . --format json
truing bench . --format json
truing run --help
```

Use `extends: rules/base.yaml` to inherit local rules. Select a delivery rubric listed in `additional_rubrics` with `run --rubric FILE`. Use `bench` to test the current model on every example across all rubrics. It reports JSON metrics per rule and overall, returning 0 for a perfect match, 1 for mistakes or reviews, and 2 for configuration or runtime errors.

Remote inference sends selected text to a server. It requires both `allow_remote: true` and a pinned HTTPS endpoint in host policy. Protected loopback-only projects stay local.

For cross-run caching, pin the model identity in the [host policy](schemas/policy.schema.json). The server must return the pinned identity with each decision. Without a pin, decisions last for one invocation. See [host setup](docs/features/contracts.md#host-policy) for the file location and fields.

A completed run prints one JSON object without source text. Diagnostics go to stderr. Chat protocols lack calibrated probabilities, so suspected violations produce `needs_review` and block commits until resolved.

| Exit code | Meaning |
| --- | --- |
| `0` | All checks passed or were exempted |
| `1` | Unexempted violation or pending review |
| `2` | Configuration, input, privacy, coverage or runtime error |

Use `truing eval gold.json` to score gold cases offline. See the [evaluation contract](docs/features/contracts.md) for examples, protocols and hooks.
