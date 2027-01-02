<div align="center">
  <h1>🧭 Truing</h1>
  <p>Semantic linting powered by decision models — quiet, cached, and built for CI.</p>
  <p><a href="https://github.com/Hezric/Truing/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/Hezric/Truing/actions/workflows/ci.yml/badge.svg?branch=main"></a>
  <a href="LICENSE"><img alt="MIT" src="https://img.shields.io/badge/license-MIT-blue"></a></p>
  <p><a href="README.md">English</a> · <a href="README.zh-CN.md">简体中文</a></p>
</div>

A recovery guide can contradict a project rule even when it uses none of the words in that rule. Where a keyword search misses a paraphrase, Truing checks its meaning. A conversational reviewer might explain the conflict in prose. Truing returns a verdict for each rule and an exit code for CI. With a pinned model, unchanged paragraphs keep their verdicts between runs.

## Install

With stable Rust, run from the repository root:

```sh
cargo install --path . --locked
```

If you already have a command named `truing`, try `cargo run --locked -- --version` first.

## Use with an agent

Copy this prompt to your agent to install the CLI and its companion skill.

```text
From a checkout of Hezric/Truing, run cargo install --path . --locked. Preserve any existing tool with the same name. Verify with truing --version. Install the truing skill through my existing skill manager. If none is available, ask before using npx skills add Hezric/Truing -g (Vercel skills CLI, https://github.com/vercel-labs/skills, Node.js 22.20+). Verify the installed skill path and contents.
```

## Use

Try the [README example](docs/features/contracts.md#first-check) to check for insulting language. The first two commands work offline. For the last two, start a local model server with `/v1/systemone` on IPv4 loopback port 8080. A full cache hit needs no model startup.

```sh
truing validate
truing status
truing run . --format json
truing bench . --format json
```

Use `truing run . --staged` before a commit or `truing run . --git-changed` while editing. The [scope report](docs/features/contracts.md#run-scope) tells you when a change prompted a full check. Cached reviews still block. Use `--recheck-review` to ask again.

The JSON report omits source text. Exit code `0` means success, `1` means a violation or pending review, and `2` indicates a configuration or runtime error. Pinned decisions are cached across checkouts (including new worktrees) under the account cache; pass `--no-cache` to bypass it or run `truing cache clear` to remove cached verdicts.

- [Model setup, privacy and remote inference](docs/features/contracts.md#host-policy)
- [Caching and review decisions](docs/features/contracts.md#decisions-and-caching)
- [Benchmark examples](docs/features/contracts.md#golden-regression-cases)
- [Pre-commit](.pre-commit-hooks.yaml) · [Lefthook](lefthook.yml) · [GitHub Actions](action.yml)
