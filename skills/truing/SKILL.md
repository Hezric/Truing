---
name: truing
description: Run local Truing semantic checks, investigate rule violations or review uncertain findings in a configured repository.
---

From the project root, check `truing --version`, then run `truing validate` and `truing status`. Preserve the existing installation and project policy. If the rubric is missing, report that no checks ran.

Run `truing run . --format json` once. Use `truing run --help` for local backend options. Respect host restrictions. Use a remote backend only when explicitly authorized. Only exit 0 passes. On exit 1, report violations and pending reviews by rule, path and line. Include the review reason and both probabilities when present. On exit 2, relay the error.

After editing, rerun the same command and report remaining findings. For recorded gold cases use `truing eval gold.json`.
