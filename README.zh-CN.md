<div align="center">
  <h1>🧭 Truing</h1>
  <p>改一段话，只重读这一段。</p>
  <p><a href="https://github.com/Hezric/Truing/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/Hezric/Truing/actions/workflows/ci.yml/badge.svg?branch=main"></a>
  <a href="LICENSE"><img alt="MIT" src="https://img.shields.io/badge/license-MIT-blue"></a></p>
  <p><a href="README.md">English</a> · <a href="README.zh-CN.md">简体中文</a></p>
</div>

Truing 让项目用自己的规则检查文字。比如在文首补一段说明，原有段落的检查结果会跟着移到新的行号。

当前预览版提供 Rust 缓存接口和 CPU 基准测试。命令行暂时只能查看版本和帮助，尚未在 crates.io 发布。

## 安装

在仓库根目录用稳定版 Rust 执行 `cargo install --path . --locked`。如果已有同名工具，请先用 `cargo run --locked -- --version` 试用。

## 交给智能体

把下面这段话交给你的编程助手。

```text
从 Hezric/Truing 的源码目录运行 cargo install --path . --locked，保留已有同名工具。用 truing --version 验证安装。通过现有技能管理器安装 truing 技能。若没有管理器，请先征得我同意，再用 npx skills add Hezric/Truing -g 安装。
```

[Vercel skills CLI](https://github.com/vercel-labs/skills) 需要 Node.js 22.20 或更高版本。

## 使用

运行 `truing --help` 查看可用命令。运行 `cargo test --locked` 可离线验证已缓存段落的复用行为，首次运行需先下载 Rust 依赖。外部工具的调用方式和退出码见[接口约定](docs/features/contracts.md)。
