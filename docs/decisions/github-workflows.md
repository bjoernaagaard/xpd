# Verify workflow inputs and published release artifacts

Status. Superseded (2026-12-17): the repository has no workflows. There are no runners, so the `pre-push` hook runs the full `ci` gate, releases follow the local runbook in `docs/releasing.md`, and `ci-contract.pkl` rejects any workflow job on `self-hosted` runners. Before that (2026-12-15), CI, Documentation, and Releases ran on GitCafe Actions self-hosted runners (`vps` for Linux/daily CI, `mini` for tagged macOS wheels), linted with `jactionlint`, staging release assets on GitCafe Draft Releases (`.github/actions/gitcafe-release`) instead of GitHub Pages/OIDC.

CI runs the repository hooks across all files, including on pull requests. The formatting hooks can rewrite and stage files, so CI compares both the index and working tree with `HEAD` after the hooks. Dependabot groups updates to pinned action commits into a weekly pull request and waits seven days after each release. The delay gives maintainers time to discover faulty or compromised releases.

Documentation builds on pull requests and deploys after a push to main. A new Pages deployment waits while the current deployment finishes, so an upload does not interrupt publication halfway through.

Since 2026-12-16 (xpd#98) `ci.yml` calls `docs.yml` as a reusable workflow after its `check` job passes, instead of `docs.yml` triggering on the same push. On `vps` the two jobs share 16 CPUs and both compile and run the same xpd commit. `check` took 108 to 204 s with no job on the other runner and up to 331 s beside Documentation, and every budget failure overlapped another heavy job. GitCafe Actions does not start `workflow_run` or `schedule` events, so the call keeps the order without a second trigger.

Consequences. The release publish job alone uses the PyPI environment for Trusted Publishing. It publishes only the wheel and source artifacts from the release build and leaves the uv cache disabled. A publish failure adds an annotation to the run page. The install job checks the published version and retries so the package index has time to expose it. The GitHub Release job uses OIDC to attest the same artifacts before creating the release.

Evidence. See `hk.pkl`, `ci-contract.pkl` and `docs/releasing.md`; the deleted workflows are in git history before 2026-12-17.
