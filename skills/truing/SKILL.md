---
name: truing
description: Run local Truing semantic checks, investigate rule violations or review uncertain findings in a configured repository.
---

From the project root, check `truing --version`, then run `truing validate` and `truing status`. Preserve the existing installation and project policy. If the rubric is missing, report that no checks ran.

Run `truing run . --format json` once. Use `truing run --help` for local backend options. Respect host restrictions. Use a remote backend only when explicitly authorized. On exit 2 or 3, discard partial results and report the diagnostic. On exit 1, identify blocking findings by rule, path and line. On any completed run, surface suggestions and items needing review separately. Exit 0 permits both.

After editing, rerun the same command and report remaining findings. For recorded gold cases use `truing eval gold.json`.
