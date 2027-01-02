# Evaluation contract

[The Rust API](../../src/lib.rs) owns the extraction, result store and inference interfaces. Supply stable text units to `Profile::check`. A rule or profile change invalidates decisions. The result key includes the exact state, independent of its display path, line and sequence. Include any decision-relevant context in the state. Replay binds the verdict to the current location. Errors propagate without storing a verdict.

The manual CPU benchmark measures this same store over pre-sliced synthetic text with the [Q4_K_M decision build](https://huggingface.co/waseigo/elephant-1-decision-GGUF/tree/6494b79c57cdac75edccf3661889975618175b3b) of [baselabs/elephant-1](https://huggingface.co/baselabs/elephant-1). Cold startup starts after asset verification. Warm startup restarts the process with local files. Token counts cover state text alone.

## First check

Create [`rubric.yaml`](../../schemas/rubric.schema.json) in your project. This example asks one question about each paragraph in the README.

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

### Benchmark examples

The `golden_cases` field in [`truing.yaml`](../../schemas/config.schema.json) points to a JSON file with one passing example and one violation for every rule, including inherited rules.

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

## Local inputs

The [rubric](../../schemas/rubric.schema.json) defaults to `rubric.yaml`. The required [`truing.yaml`](../../schemas/config.schema.json) may name a different repository-relative `rubric`. Declare other entry points under `additional_rubrics` and select one with `--rubric`. Rule IDs must be unique across entries. Selectors and choice sources resolve from the project root. Quote glob patterns. Every rule blocks on an unexempted violation. Each rule evaluates one predicate. Use English instructions and quote short literal terms. The CLI checks cross-field constraints, date limits, repository boundaries and predicate complexity beyond the structural schemas.

The binary decision prompt incorporates the primitive, instructions, criteria and violation labels. A `noul` question asks directly about a violation. For `choice`, supply at least two named criteria and identify the violating labels in `violation_options`. For `score`, describe the violating score in the instructions. The output remains binary. A `note_fact` prefilter skips recognizable factual notes before inference. The scanner skips legacy `.local-state` and `.agent-state` directories at every depth, ignoring ASCII case.

For delivery checks, use exactly one quoted selector, `"@delivery/commit*.md"` or `"@delivery/intro*.md"`. Only direct files in the account's `~/.local/state/truing/<key>/` qualify. The key is the lowercase SHA-256 hex digest of the canonical project root in UTF-8 (on Windows, remove the verbatim prefix and use forward slashes). Links and junctions are forbidden. Host path and endpoint restrictions also apply to this directory. Reports use the logical `@delivery/` prefix. A missing selection requires `allow_empty: true`.

Use `markdown_overview` to evaluate a preamble and the first two headed sections together. An oversized overview fails extraction. `markdown_sections` includes the heading chain and previous and next sibling titles in each headed section. Every continuation repeats this context. The combined input fits the rule budget (at most 2,800 characters). Context that leaves no room for text fails extraction. `whole_file` evaluates paragraphs independently.

A rubric can name one base using `extends: rules/base.yaml`. Resolve that file from the project root. URLs, absolute paths, traversal, links outside the repository, duplicate rule IDs and nested inheritance are errors. Base rules come first. Local `rules` append new IDs. Top-level `exemptions` maps existing rule IDs to lists of exemption bindings. Unknown IDs fail validation. No remote loading, commands or field merging occur.

## Run scope

The JSON `scope` is `full` by default. Choose one incremental mode.

- `truing run . --paths docs README.md` intersects selectors with project-relative files and directories.
- `truing run . --git-changed` checks the working tree against HEAD, including untracked non-ignored files. Use `--base origin/main` to change the baseline.
- `truing run . --staged` compares the index with HEAD. It reads blobs directly for project inputs, including the configuration, rubrics and golden cases. Resolve merge conflicts first.

Use the repository root for Git checks. An empty intersection is valid in `incremental` mode. Changes under `.config/truing/`, changes to declared configuration inputs or gate evidence, a missing requested path, any tracked deletion (including the old side of a rename), or an initial commit trigger `escalated-full`. The selected rubric then checks its entire snapshot. Outside Git, explicit paths have no baseline to detect other changes. Run a full check before landing. Delivery inputs remain account-local.

## Optional context

To select only description strings, use this selector in a rule. Dotted keys descend through objects and arrays. Selected objects and arrays contribute their string values. Reports use each string's physical source line, including after escaped newlines.

```yaml
selector:
  paths: ["metadata/*.json"]
  extract: json_fields
  fields: [frontmatter.description, package.description, targetDescriptions]
```

These optional fields go in `truing.yaml`. Pin each upstream file by exact project-relative path and lowercase SHA-256 of its original bytes. Only identical files count toward `excluded` (one per matching rule). A line-ending or BOM change brings the file back into scope.

```yaml
source_locks:
  vendor/guide.md: "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
gate_facts:
  - rule_id: tone
    paths: ["docs/**/*.md"]
    evidence: ["tools/check.py"]
    facts:
      - "The terminology check runs before commit."
      - "It rejects outdated names outside quoted examples."
```

Truing verifies that every evidence path names a regular file in this project. It never runs the file or verifies the truth of the author's description. Missing evidence blocks validation. Two to five matching facts enter each slice and its cache key. Facts for other rules or paths leave that key unchanged.

## Host policy

The CLI reads [policy.yaml](../../schemas/policy.schema.json) from `~/.config/truing/policy.yaml`, using the operating system account profile. This file is optional. Repository configuration cannot select the policy, endpoint or model identity. Here is a minimal host policy for a server reporting a stable system fingerprint.

```yaml
schema_version: 1
endpoint: http://127.0.0.1:8080
expected_fingerprint: example-revision
```

Set `gpu_utilization_limit` from 1 to 100 to target a sustained average inference duty on a shared machine; it defaults to 100, which adds no delay. Truing accumulates short bursts of model work and then leaves a rest gap proportional to that busy time so repeated checks stay near the chosen average without imposing a hardware ceiling. This is request pacing: it uses no GPU-specific APIs, changes no clocks or power limits, and works with every backend. `truing status` reports the effective value.

Use absolute directory paths for `deny_roots` and `loopback_only_roots`. The CLI resolves directory links and applies each restriction to the entire requested tree if it overlaps a protected directory, including when invoked from a parent. Denials precede repository reads. The extractor always prunes `inventory/access/` at any depth during wildcard walks. Explicit selection, repository roots and file references inside that subtree are rejected, including resolved links, base rubrics and choice sources. Sibling paths remain available.

The default `systemone` protocol uses `/v1/systemone`. Chat protocols require `--model NAME`. Select `--backend openai` for `/v1/chat/completions` or `--backend ollama` for `/api/chat`. Ollama defaults to port 11434, the others to 8080. A host endpoint pins the base URL and a conflicting `--port` fails. The `github-models` adapter targets `https://models.github.ai/inference/chat/completions`. Redirects and environment proxies are disabled.

Inference is local by default. Remote requests send the selected source and rule text. They require both `allow_remote: true` and an explicit HTTPS base `endpoint` in host policy. A loopback-only root always blocks remote access. For GitHub Models set `endpoint: https://models.github.ai/inference` and use `--backend github-models --model NAME`. The CLI reads `GITHUB_TOKEN` only on a cache miss after policy approval. For an approved remote OpenAI-compatible server, use `--backend openai --model NAME` and optionally supply `TRUING_OPENAI_API_KEY`. Never put tokens in a URL or repository file. Neither token grants permission to send text.

The CLI does not download model assets. The CPU benchmark verifies SHA-256 before using downloaded assets. A fully cached run requires no model downloads, server startup or inference.

## Decisions and caching

A primary pass takes one call. A suspected violation needs a second call with reversed choices. Only matching native violations with both chosen probabilities at or above the rule threshold are confirmed. All other suspected violations need review. Persistent caching also records pending reviews with their reason and chosen probabilities. They still block with exit 1. Use `truing run . --recheck-review` to refresh pending entries while reusing confirmed results. A failed request leaves the previous entry intact. Time-limited exemptions are applied again on replay. An exemption binds the repository path, exact slice digest and rule digest, with a reason and creation or expiry date. Creation alone gives 30 days, with a maximum lifetime of 90 days.

Pin `expected_fingerprint` or a lowercase 64-digit hexadecimal `model_sha256` in host policy to enable persistent caching under `~/.cache/truing`. Every uncached response must include matching top-level `system_fingerprint` and/or `model_sha256` fields for all configured pins. For `expected_fingerprint`, a top-level `system_fingerprint` string is accepted; a gateway that only returns its `fingerprint` object is also accepted when the canonical SHA-256 token of that object (sorted keys, compact JSON) equals the pin. A missing or mismatched identity is rejected before any verdict is stored, and cache-key composition ensures entries from a model-only policy cannot be reused under a pinned engine fingerprint (or vice versa). This checks what the server reports. It cannot independently attest to the loaded weights. A server without identity metadata can run without pins and use in-memory caching. A stricter `--model-sha256` is allowed. Persistent decisions are on by default when identity is pinned; `--no-cache` (alias `--no-state`) disables disk caching while retaining identity checks. `truing cache clear [--dir DIR]` removes only Truing-owned verdict and lock files and prints a JSON summary. The `--cache-dir DIR` override is unavailable with host-pinned identity.

Cache entries live in the account cache, not inside a checkout, and bind the model/engine fingerprint and rule fingerprint to normalized slice content rather than absolute paths or line numbers. New worktrees, staged copies and renamed files therefore reuse unchanged verdicts. Whole-file paragraphs, Markdown sections, structured items and long-section chunks are independent cache units, so a local edit recomputes only affected slices. Normalization only collapses CRLF/CR line endings and one leading UTF-8 BOM; blank lines, trailing whitespace/newlines, indentation, code fences, section context and all other syntax stay byte-for-byte distinct, and the normalized text is what gets submitted. Model/engine fingerprints, rule semantics (including thresholds), revision and slice context all enter the key, so changes to any of them invalidate cached verdicts; errors and incomplete results are never cached. Concurrent identical misses across processes take a per-key file lock: one process computes and stores the decision while waiters re-check the cache and reuse it instead of repeating inference. Model requests also set `cache_prompt` so a compatible local server can reuse its KV prefix cache between nearby slices.

## Reports and schedulers

Install the CLI on PATH and provide a local server for cache misses. The pre-commit hook, Lefthook command and composite action each invoke `truing run . --format json` once per workspace. Language linters run separately.

A complete run emits a UTF-8 JSON object with integer `version` 1, `skipped` and `findings`. Each finding has `rule_id`, `path`, one-based `line`, `verdict` (pass, violation, needs_review), `disposition` and boolean `cached`. Diagnostics go to stderr. A protected selector input stops the run before inference. Its JSON diagnostic contains only `error` (`privacy`), `rule_id`, project-relative `path`, `line` (one-based or null when unavailable) and a fixed `detector` code. Exit 0 means all findings passed or were exempted. Both unexempted violations and pending reviews block with exit 1. Configuration, privacy, coverage and runtime errors return 2 and take priority. Pending reviews include `primary_probability` and `flip_probability` for the chosen options (null when unavailable). The first applicable `review_reason` is `flip_inconsistent` for conflicting choices, `missing_probability` for uncalibrated agreement, or `low_confidence` for agreement below threshold on either call.

## Golden regression cases

Set `golden_cases` in `truing.yaml` to a repository-relative [JSON array](../../schemas/golden_cases.schema.json). The dataset path must not traverse symbolic links or junctions. Each state is one synthetic model input after extraction. Use `expected_violation: true` for a violation and false for a pass. Optional `boundary` marks a close call. All project commands check both labels for every declared and inherited rule and reject unknown IDs, empty states and protected inputs before inference.

`truing bench . --format json` uses the same backend, model options, identity checks and host permissions as `run`. It evaluates all cases directly without selectors, prefilters, exemptions or reused verdicts. Each failure identifies its one-based array position. Per-rule and overall counts separate matches, mismatches and pending reviews. Precision is the fraction of confirmed violations that were expected (null with no predicted positives). Recall counts reviews on expected violations as misses. Average milliseconds per case include flip calls. Exit 0 requires all matches, 1 signals mistakes or reviews, and 2 signals an error.

For offline calibration, run `truing eval gold.json` on an array of recorded decisions. The optional probability is the native probability of violation. Omit it for chat. Accuracy excludes reviews, coverage counts confirmed decisions, and Brier score uses only supplied probabilities.

```json
[{"expected":"violation","actual":"violation","probability":0.91},{"expected":"pass","actual":"needs_review"}]
```
