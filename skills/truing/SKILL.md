---
name: truing
description: Run local Truing semantic checks, investigate rule violations or review uncertain findings in a configured repository.
---

From the project root, check `truing --version`, then run `truing validate` and `truing status`. Preserve the existing installation and project policy. If the rubric is missing, report that no checks ran.

Run `truing run . --format json` once. Use `truing run --help` for local backend options. Respect host restrictions. Use a remote backend only when explicitly authorized. Only exit 0 passes. Report unexempted violations (exit 1) and pending reviews (exit 3) by rule, path and line, including both when present. On configuration or privacy failure (exit 2) or an incomplete check (exit 3 without a report), relay the diagnostic.

After editing, rerun the same command and report remaining findings. For recorded gold cases use `truing eval gold.json`.
