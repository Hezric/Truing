# Changelog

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
