# Evaluation contract

[The Rust API](../../src/lib.rs) owns the extraction, result store and inference interfaces. Supply stable text units to `Profile::check`. A rule or profile change invalidates decisions. The result key includes the exact state, independent of its display path, line and sequence. Include any decision-relevant context in the state. Replay binds the verdict to the current location. Errors propagate without storing a verdict.

The asset cache holds verified model files by digest. Only an inference miss may consult it or start a server. The preview result store lives in memory. Run `cargo test --locked` to verify reuse and failure behavior. The manual CPU benchmark measures this same store over pre-sliced synthetic text with the [Q4_K_M decision build](https://huggingface.co/waseigo/elephant-1-decision-GGUF/tree/6494b79c57cdac75edccf3661889975618175b3b) of [baselabs/elephant-1](https://huggingface.co/baselabs/elephant-1). Cold startup starts after asset verification. Warm startup restarts the process with local files. Token counts cover state text alone.

## Planned CLI

External schedulers invoke `truing run PATH --rubric FILE --format json` once per input set. The scheduler runs language linters separately. Reserve stdout for a single UTF-8 JSON object with integer `version` 1 and a `findings` array. Each entry carries `rule_id`, `path`, one-based `line`, `verdict` (`pass` or `violation`) and boolean `cached`. Keep source text out of reports. Diagnostics go to stderr.

Exit 0 indicates complete coverage without violations, 1 indicates complete coverage with violations, and 2 indicates invalid input or incomplete evaluation. Discard partial results on exit 2. The preview returns 2 for every run request. Enable hooks and the composite action only once the CLI and generated schemas ship.
