<div align="center">
  <h1>🧭 Truing</h1>
  <p>用决策模型驱动的语义检查——安静、可缓存、为 CI 而生。</p>
  <p><a href="https://github.com/Hezric/Truing/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/Hezric/Truing/actions/workflows/ci.yml/badge.svg?branch=main"></a>
  <a href="LICENSE"><img alt="MIT" src="https://img.shields.io/badge/license-MIT-blue"></a></p>
  <p><a href="README.md">English</a> · <a href="README.zh-CN.md">简体中文</a></p>
</div>

改了一句恢复说明，就可能违背原有约定。正则搜索依赖具体用词，Truing 可以识别意思相同的改写。聊天式审查工具通常给出一段解释，Truing 则逐条返回结论，并用退出码告诉 CI 是否通过。固定模型身份后，下次检查可以复用未改动段落的结论。

## 安装

使用稳定版 Rust，在仓库根目录执行：

```sh
cargo install --path . --locked
```

如果本机已有同名命令 `truing`，请先用 `cargo run --locked -- --version` 试用。

## 交给智能体

请将下面的安装提示复制给你的编程助手。

```text
从 Hezric/Truing 的源码目录运行 cargo install --path . --locked，保留已有同名工具。用 truing --version 验证安装。通过现有技能管理器安装 truing 技能。若没有管理器，请先征得我同意，再用 npx skills add Hezric/Truing -g 安装（Vercel skills CLI，https://github.com/vercel-labs/skills，需要 Node.js 22.20 或更高版本）。核对技能的安装路径和内容。
```

## 使用

用 [README 示例](docs/features/contracts.md#first-check) 检查文档里有没有侮辱读者的措辞。前两条命令可离线运行。运行后两条命令前，在本机回环地址的 8080 端口启动支持 `/v1/systemone` 的模型服务。全部命中缓存时，无需启动模型。

```sh
truing validate
truing status
truing run . --format json
truing bench . --format json
```

写作时用 `truing run . --git-changed` 检查改动，提交前用 `truing run . --staged` 检查暂存内容。[报告里的检查范围](docs/features/contracts.md#run-scope)会注明本次是否自动改为全量检查。命中待复核缓存仍会阻断提交，追加 `--recheck-review` 可重新判定。

JSON 报告不包含原文。退出码 `0` 表示通过，`1` 表示违规或待复核，`2` 表示配置或运行错误。固定模型身份后，裁决会缓存在账户缓存目录中，可跨检出目录（包括新建 worktree）复用；追加 `--no-cache` 可绕过缓存，运行 `truing cache clear` 可清除已缓存的裁决。

- [模型设置、隐私和远程推理](docs/features/contracts.md#host-policy)
- [缓存与复核](docs/features/contracts.md#decisions-and-caching)
- [基准测试样本](docs/features/contracts.md#golden-regression-cases)
- [Pre-commit](.pre-commit-hooks.yaml) · [Lefthook](lefthook.yml) · [GitHub Actions](action.yml)
