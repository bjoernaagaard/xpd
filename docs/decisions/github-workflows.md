# Verify workflow inputs and published release artifacts

Status. Accepted.

CI runs the repository hooks across all files, including on pull requests. The formatting hooks can rewrite and stage files, so CI compares both the index and working tree with `HEAD` after the hooks. Dependabot groups updates to pinned action commits into a weekly pull request and waits seven days after each release. The delay gives maintainers time to discover faulty or compromised releases.

Documentation builds on pull requests and deploys after a push to main. A new Pages deployment waits while the current deployment finishes, so an upload does not interrupt publication halfway through.

Consequences. The release publish job alone uses the PyPI environment for Trusted Publishing. It publishes only the wheel and source artifacts from the release build and leaves the uv cache disabled. A publish failure adds an annotation to the run page. The install job checks the published version and retries so the package index has time to expose it. The GitHub Release job uses OIDC to attest the same artifacts before creating the release.

Evidence. See `.github/dependabot.yml`, `.github/workflows/ci.yml`, `.github/workflows/docs.yml` and `.github/workflows/release.yml`.
