# Releasing xpd

Format: Diátaxis (how-to)

A release is a merged release-plz PR. Everything after the merge runs in GitHub Actions, and the tag comes last.

## 1. Merge the release PR

`release-plz.yml` keeps a `release` PR open on every push to `main`. It bumps `Cargo.toml` and `Cargo.lock` and adds the changelog entries from the conventional commits since the last `v*` tag. Edit the changelog in the PR if needed, wait for CI, then merge.

## 2. What runs after the merge

The `pending` job sees that `Cargo.toml` names an untagged version and calls `release.yml` with `publish: true`:

1. `linux` builds manylinux2014 and musllinux 1.2 wheels for x86_64 and aarch64 with `maturin build --zig`, and `macos` builds the macOS 11 arm64 wheel. `sdist` builds the source distribution.
2. `smoke` installs each manylinux and macOS wheel on its native runner (`ubuntu-latest`, `ubuntu-24.04-arm`, `macos-15`) and runs `tools/release_smoke.py`, which lints a sample and calls the MCP server. The x86_64 manylinux executable must fit in 152,000,000 bytes.
3. `publish` uploads the six files to PyPI through Trusted Publishing from the `pypi` environment, with attestations.
4. `verify-published` waits until PyPI serves the version, then runs the smoke test against it on all three runners. It never publishes again.
5. `docs` builds the site at the release commit, deploys it with `cf deploy` from the `docs` environment, and checks the live version.
6. `tag` runs `release-plz release`, which creates the `v$VERSION` tag and the GitHub Release.

If a step after `publish` fails, fix the cause and rerun the failed jobs of the same run. Never bump the version to retry a published release.

## 3. Dry run

Dispatch the Release workflow on any branch to build and smoke-test the six files without publishing.

## Repository settings

These live outside the code:

| Setting | Value |
| --- | --- |
| PyPI trusted publisher | project `xpd`, owner `bjoernaagaard`, repository `xpd`, workflow `release-plz.yml`, environment `pypi` |
| Environment `docs` secrets | `CLOUDFLARE_API_TOKEN` (Workers deploy for `xpd-docs`), `CLOUDFLARE_ACCOUNT_ID` |
| Repository secret `RELEASE_PLZ_TOKEN` | A GitHub App or fine-grained token with contents and pull-requests write, so the release PR triggers CI |
| Branch protection on `main` | Require the `required` check from CI |
| Apps | Renovate and CodSpeed, installed on the repository |
