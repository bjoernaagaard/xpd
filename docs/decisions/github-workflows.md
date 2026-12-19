# Verify workflow inputs and published release artifacts

Status. Accepted (2026-12-19). GitHub (`github.com/bjoernaagaard/xpd`) is the forge, and GitHub Actions is the gate. This supersedes the `hk` pre-push gate (2026-12-17 to 2026-12-19) and the GitCafe Actions self-hosted runners before it (to 2026-12-15).

Context. The pre-push hook ran the full gate on the pusher's machine, two of the maintainer's machines built and published each release by hand, and about 1,200 lines of bespoke scripts covered pin freshness, performance budgets and release plumbing. Comparable maturin projects (ruff, uv, pydantic-core) run fast hooks locally and everything else in hosted CI, release from a version PR, and publish with PyPI Trusted Publishing, which accepts GitHub Actions but not GitCafe.

Decision.

- `prek` runs `.pre-commit-config.yaml` before each commit and in the `prek` CI job. Hook repositories are pinned by commit with a `# frozen:` version that prek and Renovate read.
- `ci.yml` runs prek, clippy and rustdoc, nextest and doctests, the self-checks against the built binary, `cargo deny` and the docs build as parallel jobs. Branch protection requires only the aggregate `required` job.
- `release-plz.yml` keeps a version PR open. After it merges, `release.yml` builds, smoke-tests and publishes, `verify-published` smokes the live package, `docs` deploys the site, and `release-plz release` tags last.
- Renovate replaces the pin freshness script, CodSpeed (`codspeed.yml`) replaces the paired-run performance budget, and `nightly.yml` runs the slow checks that the runbook listed.
- Every action is pinned by commit, every job declares its permissions, and zizmor and actionlint lint the workflows.

Consequences. A release needs no local machine, no host-local PyPI token and no manual docs deploy. The `jobs = 4` cap and the serial Cargo stages are gone, because each CI job has its own runner. The dependency-count ceiling (`check_dependency_ceiling.py`) is dropped; `cargo deny` still bans duplicate and disallowed crates. Behavioral monolith stress stays manual because it needs a prepared DSPy checkout.

Evidence. See `.pre-commit-config.yaml`, `.github/workflows/`, `release-plz.toml`, `codspeed.yml` and `docs/releasing.md`. The `hk.pkl` and `ci-contract.pkl` gate is in git history before 2026-12-19.
