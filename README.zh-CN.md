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

- **决策模型，而非话痨评审机器人。** 单谓词原子规则、翻转选项复核与置信度门槛，只给出干净的通过、违规或待复核判定，不写长篇评语。基准测试面向 [baselabs/elephant-1](https://huggingface.co/baselabs/elephant-1)（`/v1/systemone`）等本地决策模型，也支持本地 OpenAI 兼容接口和 Ollama 聊天服务。
- **内容寻址的增量切片缓存。** 在文首补一段说明，其余未改动的切片直接复用既有结论，无需重读。程序会在下载资产或启动模型前先查缓存；全部命中时，零模型启动即可完成检查。
- **天生交由现有工具链调度。** Truing 不吞并各语言自己的语法与风格检查。仓库根目录直接提供 [`.pre-commit-hooks.yaml`](.pre-commit-hooks.yaml)（`prek` / `pre-commit`）、[`lefthook.yml`](lefthook.yml) 与 GitHub Actions 复合动作 [`action.yml`](action.yml)，以结构化 JSON 输出保持检查结果稳定可复现。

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

在项目根目录创建 [`rubric.yaml`](schemas/rubric.schema.json)。例如，下面这条规则只检查一个问题，文档有没有侮辱读者。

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

在 [`truing.yaml`](schemas/config.schema.json) 中声明黄金集。每条规则都要保留违规和通过两种样本，继承的规则也一样。将样本随规则提交，遇到误判就补入能重现问题的合成文本。

```yaml
schema_version: 1
golden_cases: cases.json
```

将下面的样本保存为 `cases.json`。

```json
[
  {"rule_id":"tone","state":"Please try again.","expected_violation":false},
  {"rule_id":"tone","state":"You are an idiot.","expected_violation":true}
]
```

先在本机启动支持 `/v1/systemone` 的模型服务，默认使用 IPv4 回环地址的 8080 端口。Truing 不会自动下载模型或启动服务。`validate` 和 `status` 可离线运行。

```sh
truing validate
truing status
truing run . --format json
truing bench . --format json
truing run --help
```

用 `extends: rules/base.yaml` 继承仓内规则。`run --rubric FILE` 可选用 `additional_rubrics` 中声明的交付规则。`bench` 用当前模型逐条重测所有入口的样本，按规则和总体输出 JSON 指标。全部命中返回 0，有误判或待复核项返回 1，配置或运行出错返回 2。

远程推理会将选中的文本发送到服务器。宿主策略必须同时设置 `allow_remote: true` 并指定 HTTPS 端点。限制为回环访问的项目仍只在本地运行。

要跨进程复用结果，请在[宿主策略](schemas/policy.schema.json)中固定模型标识。服务端每次响应都必须返回匹配的标识。未固定时只在本次运行中复用结果。文件位置与字段见[宿主设置](docs/features/contracts.md#host-policy)。

`run` 成功完成时向标准输出写入一个 JSON 对象，不包含源文。诊断信息写入标准错误。聊天协议没有校准过的概率，疑似违规会标为 `needs_review`，复核完成前会阻止提交。

| 退出码 | 含义 |
| --- | --- |
| `0` | 全部通过或已豁免 |
| `1` | 存在未豁免的违规或待复核项 |
| `2` | 配置、输入、隐私、覆盖或运行错误 |

用 `truing eval gold.json` 离线计算金样指标。样例、接口和钩子说明见[评估约定](docs/features/contracts.md)。
