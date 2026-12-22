<div align="center">
  <h1>🧭 Truing</h1>
  <p>Change a paragraph. Reread just that paragraph.</p>
  <p><a href="https://github.com/Hezric/Truing/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/Hezric/Truing/actions/workflows/ci.yml/badge.svg?branch=main"></a>
  <a href="LICENSE"><img alt="MIT" src="https://img.shields.io/badge/license-MIT-blue"></a></p>
  <p><a href="README.md">English</a> · <a href="README.zh-CN.md">简体中文</a></p>
</div>

Truing checks writing against a project's own rules. Add a paragraph at the top of a document and existing decisions follow the text to its new line numbers.

This preview provides a Rust cache interface and a CPU benchmark. The CLI only reports its version and help. There is no crates.io release yet.

## Install

With stable Rust, run `cargo install --path . --locked` from the repository root. If you already have a command named truing, try `cargo run --locked -- --version` first.

## Use with an agent

Give your coding agent this prompt.

```text
From a checkout of Hezric/Truing, run cargo install --path . --locked. Preserve any existing tool with the same name. Verify with truing --version. Install the truing skill through my existing skill manager. If none is available, ask before using npx skills add Hezric/Truing -g.
```

The [Vercel skills CLI](https://github.com/vercel-labs/skills) requires Node.js 22.20 or later.

## Use

Run `truing --help` to see available commands. After fetching Rust dependencies, run `cargo test --locked` offline to exercise paragraph reuse. See the [integration contract](docs/features/contracts.md) for planned invocation and exit codes.
