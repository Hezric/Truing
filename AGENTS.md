<!-- hezric-kit: rev=4 -->
# Scope

Truing is a public Rust product for local semantic checks.

## Authorities

Start with the [README](README.md). Check [project rules](.config/truing/rubric.yaml) with the Rust tests and run `truing validate .` after changing them. Before committing or releasing read [Git and checks](CONTRIBUTING.md#git-and-checks) and [Release](CONTRIBUTING.md#release). GitHub Issues is the tracker.

## Verification

After fetching dependencies run `cargo test --locked && python -B tools/product_policy.py` and `cargo build --release --locked` offline. Keep examples synthetic. Run `truing validate .` locally and `truing run .` before landing.

## Capability contracts

Before changing extraction, inference, caching or integration read the [contract](docs/features/contracts.md). Update the owner and boundary tests together.

## Public collaboration

Public source, issues, PRs, commits, and documentation are English; `README.zh-CN.md` is the synchronized Chinese version of authoritative `README.md`, phrased natively rather than translated literally. The README and the GitHub About description keep a literary, humane voice; commands, options, and facts stay exact.

Before creating issues or planning delivery, read [Delivery and tracker](CONTRIBUTING.md#delivery-and-tracker). Before committing or integrating, read [Git and checks](CONTRIBUTING.md#git-and-checks). Before handing off, follow [Delivery closeout](CONTRIBUTING.md#delivery-closeout).
