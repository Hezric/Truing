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

- **Decision models, not chatty review bots.** Atomic single-predicate rules, flipped-option order checks, and confidence thresholds return clean `pass`, `violation`, or review-needed verdicts instead of paragraphs. The benchmark targets local decision models such as [baselabs/elephant-1](https://huggingface.co/baselabs/elephant-1) (`/v1/systemone`), with the planned runner designed to fit OpenAI-compatible endpoints, Ollama, `llama-server`, and GitHub Models.
- **Content-addressed incremental caching.** Edit a document or insert a paragraph at the top, and unchanged slices keep their verdicts without being re-read. The cache is checked before fetching assets or starting a model, so a fully cached run finishes with zero model startup.
- **Built for existing schedulers.** Truing leaves syntax and style linting to your language tools. The repository ships root entry points for [`.pre-commit-hooks.yaml`](.pre-commit-hooks.yaml) (`prek` / `pre-commit`), [`lefthook.yml`](lefthook.yml), and the GitHub Actions composite [`action.yml`](action.yml), emitting structured JSON so checks stay reproducible.

## Preview status (`0.1.0`)

Truing is an early `0.1.0` preview with no crates.io release yet:

- **Available today:** the Rust cache and replay interface in [`src/lib.rs`](src/lib.rs), offline unit tests, and the manual CPU benchmark over synthetic text with `baselabs/elephant-1` (`Q4_K_M`).
- **Not yet shipped:** the `truing run` evaluation loop, model HTTP client, and generated JSON schemas. The preview CLI accepts `--version` and `--help`, and exits `2` for evaluation requests. Wire up the hooks and composite action only once `run` and schemas ship.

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

In the `0.1.0` preview:

```sh
truing --version
truing --help
cargo test --locked
```

Once dependencies are fetched, `cargo test --locked` runs offline to verify content-addressed reuse and failure handling.

The planned CLI contract invokes one evaluation per input set:

```sh
truing run PATH --rubric FILE --format json
```

Stdout is reserved for a single UTF-8 JSON object (`version: 1` and a `findings` array with `rule_id`, `path`, one-based `line`, `verdict`, and `cached`). Source text stays out of reports, and diagnostics go to stderr.

| Exit code | Meaning |
| --- | --- |
| `0` | Complete coverage, no violations |
| `1` | Complete coverage, one or more violations |
| `2` | Invalid input or incomplete evaluation (discard partial results) |

See the [evaluation contract](docs/features/contracts.md) and [constitution](CONSTITUTION.md) for boundaries and invariants.
