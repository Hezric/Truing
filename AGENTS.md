<!-- hezric-kit: rev=3 -->
# Scope

Truing is a public Rust product for local semantic checks.

## Authorities

Start with the [README](README.md). Check [project rules](.config/truing/rubric.yaml) with the Rust tests and run `truing validate` after changing them.

## Verification

After fetching dependencies run `cargo test --offline --locked && python -B tools/product_policy.py`. Keep examples synthetic.

## Capability contracts

Before changing extraction, inference, caching or integration read the [contract](docs/features/contracts.md). Update the owner and boundary tests together.

## Public collaboration

Public source, issues, PRs, commits, and documentation are English; `README.zh-CN.md` is the synchronized Chinese version of authoritative `README.md`, phrased natively rather than translated literally. The README and the GitHub About description keep a literary, humane voice; commands, options, and facts stay exact.

### Delivery and tracker

GitHub Issues in `Hezric/Truing` is the formal tracker. A specification is a parent issue; implementation tickets are native sub-issues. Use `gh issue create` and `gh api repos/Hezric/Truing/issues/<parent>/sub_issues -F sub_issue_id=<child-database-id>` to attach them. Dependencies are explicit issue links in the body. This declaration is complete: no separate tracker setup document is required, and formal delivery stays in Issues rather than `.scratch/`.

Labels map ticket state: `ready-for-agent` -> `in-progress` -> `done`; a blocked ticket uses `blocked` with the exact prerequisite. Accepting completion closes the ticket and records its commit/PR plus verification; close the parent when every sub-issue is accepted. Use Git and Issues for progress. Follow the repository's declared authorities for canonical language, consequential decisions, and delivered behavior.

### Delivery closeout

Finish the authorized delivery before ending: land the verified changes on main through the applicable CI, signing, and review gates; close completed delivery issues with evidence; safely remove owned temporary branches and test resources by exact identity; and synchronize both READMEs with the actual public result. Complete release, distribution, installation, and readback when already authorized; report missing authorization or prerequisites as remaining work. Confirm integration through the merged PR or main reachability before deleting delivery branches; preserve unmerged work, user-owned long-lived branches, and unrelated resources.

For a bounded task, resolve its delivery issues and PRs without sweeping unrelated backlog. When the user explicitly requests whole-repository closeout, inventory every open issue and PR in each named repository and give each a real disposition: complete and verify applicable work; close duplicate, obsolete, or incompatible proposals with the reason; retain genuinely unresolved items with their exact blocker and report them to the designated coordinator or user. Never merge failing CI, bypass signature/review gates, or close unresolved work merely to reach zero open items. State actual main, PR/issue, release/install, verification, cleanup, and remaining-work status in the handoff.

### Git and checks

- Work on `<type>/<short-desc>` branches, for example `feat/add-parser`; the type matches the change. One PR per coherent stage.
- Every commit and PR title uses lowercase `type(scope): subject` (or `type(scope)!:` for breaking changes). Aim for 50 characters, never exceed 72. Lowercase ordinary words including bluetooth. Keep brands and platforms unquoted in original case. Reserve backticks for code, filenames, configuration keys, commands and versions. Allowed types and exact validation live in `cchk.toml`. First commit: a scoped `feat` naming the delivered capability.
- Sign every commit and release tag with a GitHub-registered signing key. Configure an allowed-signers file locally to verify SSH signatures. Never turn off signing to work around an unavailable key.
- Run `cargo test --locked` and `cargo build --release --locked` before proposing completion. CI requires `test` and `policy`, bound to GitHub Actions. Preserve both names when adding platform jobs.
- Main is signed and linear, forbids force pushes and deletion, and requires strict up-to-date checks. Merge each coherent product change in its own PR after green checks. Its scoped Conventional Commit title describes the change for users or maintainers; put details in the PR body. Write a single change as one concise sentence in one paragraph. For multiple changes use a Markdown list with one `- ` item per change. The squash commit uses that title and body. GitHub signs the resulting commit; read back verification. Merged branches are automatically deleted. Preserve merged history.
- Update a stale PR by rebasing locally onto `origin/main`, re-signing rewritten commits, and pushing with `--force-with-lease` to its development branch. Re-run checks. Use GitHub squash merging; update branches locally.
- A direct push must fast-forward main to the exact signed SHA already green on another branch and based on current main. Bot automation follows the same requirement or opens a PR. Keep the main ruleset free of bypass actors.
- Dependabot keeps its native `dependabot/` branches. For verified dependency updates, [product policy](tools/product_policy.py) also accepts generated long titles and empty descriptions after checking GitHub identity and commit provenance. Scoped messages, tests, signatures, and squash merge still apply. Group updates weekly by ecosystem and allow automatic squash merge after CI.

### Release

Release only when the user explicitly asks. Mention the `Release due` issue when present. The reminder opens or updates one issue for a security fix (`fix(security):`), breaking change, five unreleased feat/fix/perf changes, or at least one such change after 30 days. It never releases automatically.

Use git-cliff with `cliff.toml` to determine the next SemVer and prepend the unreleased section to `CHANGELOG.md` from the meaningful change commits. A change released immediately includes its version bump and changelog in the same PR, with a descriptive squash title such as `fix(tray): show status-only tooltip`. A release without an accompanying change uses its own “chore(release): prepare `vX.Y.Z`” PR containing only changelog, version fields in `Cargo.toml`, and lockfile version fields. After the tested squash merge, verify the commit and that every version field declared in the release workflow matches, then create and verify a signed annotated `vX.Y.Z` tag on that commit and push it. The release workflow tests, builds artifacts and `SHA256SUMS`, and publishes notes from that version's changelog section. Verify the Release and downloaded checksums. Protected `v*` tags are immutable; fix a bad release with a new version.
