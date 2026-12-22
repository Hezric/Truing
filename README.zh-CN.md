<div align="center">
  <h1>🧭 Truing</h1>
  <p>用决策模型驱动的语义检查——安静、可缓存、为 CI 而生。</p>
  <p><a href="https://github.com/Hezric/Truing/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/Hezric/Truing/actions/workflows/ci.yml/badge.svg?branch=main"></a>
  <a href="LICENSE"><img alt="MIT" src="https://img.shields.io/badge/license-MIT-blue"></a></p>
  <p><a href="README.md">English</a> · <a href="README.zh-CN.md">简体中文</a></p>
</div>

## 动机

今天做代码与文档检查，团队通常只有两类工具，但都卡不住语义红线：

- **正则与 AST linter**（`ruff`、`eslint`、`clippy`）快、离线、确定，天生适合进 CI——但它们读不懂含义，不知道一段话有没有违反规则或违背约定。
- **话痨式 AI PR 机器人**读得懂含义，但每次都会重读没改过的内容，输出大段没人想看的评语，结果漂移，也没有可靠的退出码能放进 CI。

Truing 是一个单文件 Rust CLI，补的就是这两者之间的空缺：**用决策模型做语义 Lint**，同时像传统 linter 一样安静、增量、确定。

## 方案对比

| 能力 | Truing（决策模型语义 Lint） | 正则 / AST Linter（`ruff`、`eslint`） | 聊天式 AI PR 机器人 |
| --- | :---: | :---: | :---: |
| 懂语义与架构红线 | ✓ | ✗ | ✓ |
| 单谓词原子判定（不写长篇废话） | ✓ | ✓ | ✗ |
| 内容寻址切片缓存（未改动零调用） | ✓ | ✗ | ✗ |
| 可在本地 / 离线 CPU 运行 | ✓ | ✓ | ✗ |
| 确定性退出码，可直接进 CI 与钩子 | ✓ | ✓ | ✗ |

## 核心机制

- **决策模型，而非话痨评审机器人。** 单谓词原子规则、翻转选项复核与置信度门槛，只给出干净的通过、违规或待复核判定，不写长篇评语。基准测试面向 [baselabs/elephant-1](https://huggingface.co/baselabs/elephant-1)（`/v1/systemone`）等本地决策模型，后续运行器也将兼容 OpenAI 协议接口、Ollama、`llama-server` 与 GitHub Models。
- **内容寻址的增量切片缓存。** 在文首补一段说明，其余未改动的切片直接复用既有结论，无需重读。程序会在下载资产或启动模型前先查缓存；全部命中时，零模型启动即可完成检查。
- **天生交由现有工具链调度。** Truing 不吞并各语言自己的语法与风格检查。仓库根目录直接提供 [`.pre-commit-hooks.yaml`](.pre-commit-hooks.yaml)（`prek` / `pre-commit`）、[`lefthook.yml`](lefthook.yml) 与 GitHub Actions 复合动作 [`action.yml`](action.yml)，以结构化 JSON 输出保持检查结果稳定可复现。

## 当前 `0.1.0` 预览边界

Truing 仍处于 `0.1.0` 早期预览阶段，尚未发布到 crates.io：

- **现在已有：** [`src/lib.rs`](src/lib.rs) 中的 Rust 缓存与重放接口、离线单元测试，以及基于合成文本和 `baselabs/elephant-1`（`Q4_K_M`）的手动 CPU 基准测试。
- **尚未交付：** `truing run` 评估流程、模型 HTTP 客户端与生成的 JSON Schema。当前预览版 CLI 仅支持 `--version` 与 `--help`，遇到评估请求会直接返回退出码 `2`。请等 `run` 与 Schema 正式交付后再启用钩子与复合动作。

## 安装

使用稳定版 Rust，在仓库根目录执行：

```sh
cargo install --path . --locked
```

如果本机已有同名命令 `truing`，请先用 `cargo run --locked -- --version` 试用。

## 交给智能体

把下面这段话交给你的编程助手。

```text
从 Hezric/Truing 的源码目录运行 cargo install --path . --locked，保留已有同名工具。用 truing --version 验证安装。通过现有技能管理器安装 truing 技能。若没有管理器，请先征得我同意，再用 npx skills add Hezric/Truing -g 安装。
```

[Vercel skills CLI](https://github.com/vercel-labs/skills) 需要 Node.js 22.20 或更高版本。

## 使用

在当前 `0.1.0` 预览版中：

```sh
truing --version
truing --help
cargo test --locked
```

首次下载依赖后，`cargo test --locked` 可离线验证内容寻址复用与错误处理行为。

按规划，外部调度器每次针对一组输入调用：

```sh
truing run PATH --rubric FILE --format json
```

标准输出仅用于单个 UTF-8 JSON 对象（`version: 1`，以及包含 `rule_id`、`path`、从 1 开始的 `line`、`verdict` 与 `cached` 的 `findings` 数组）。报告中不保留原文，诊断信息写入标准错误。

| 退出码 | 含义 |
| --- | --- |
| `0` | 完整覆盖，无违规 |
| `1` | 完整覆盖，存在违规 |
| `2` | 输入无效或评估未完成（丢弃部分结果） |

边界与不变量见[评估约定](docs/features/contracts.md)与[项目宪法](CONSTITUTION.md)。
