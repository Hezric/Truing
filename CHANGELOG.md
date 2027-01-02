# Changelog

## [0.3.0]

Truing can check changed files, selected JSON fields and locally edited copies of upstream text. Pending reviews now stay in the cache until you request a fresh decision with `--recheck-review`. Move delivery drafts into the account directory described in the evaluation contract and switch their selectors to `@delivery/`.

### Features

- check scoped inputs and cache reviews

### Fixes

- isolate delivery drafts in account state **BREAKING**
- recognize built-in Grid Table 4 accents in Word examples

## [0.2.0]

All rules now block on violations and unresolved reviews. Remove `severity` from rules and `advisory_only_roots` from host policy, then set `golden_cases` in `truing.yaml`. Run `truing bench .` to measure the model against your own examples.

### Features

- block pending reviews and isolate access records **BREAKING**
- report review evidence and preserve Markdown context **BREAKING**
- require and benchmark golden cases **BREAKING**

### Fixes

- isolate CLI tests from host policy
- protect private state and golden inputs

### Performance

- speed up Rust integration tests and policy checks

## [0.1.0]

Check repository prose against local rules and reuse decisions as paragraphs move. Start a local model server and configure a rubric before running the checks.

### Features

- reuse decisions across text edits
- check local rules and score gold cases
