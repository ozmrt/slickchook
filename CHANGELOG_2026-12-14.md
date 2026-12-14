# Changelog - 2026-12-14

- Updated the container images for the `testssl` and `httpx` plugins.
  - `testssl`: `drwetter/testssl.sh:latest` -> `ghcr.io/testssl/testssl.sh:latest`.
    The old image is no longer usable: Docker Hub now answers
    `MANIFEST_UNKNOWN: unknown tag=latest` for `drwetter/testssl.sh:latest`,
    so a fresh `docker pull` (and therefore a fresh
    `slickchook-plugin install plugins/testssl`) of the previous manifest
    fails. The replacement is the testssl.sh project's own official
    registry. Confirmed against the new image's real config (registry
    API, amd64) that its `Entrypoint` is still `testssl.sh`, so the
    manifest's `fixed_args`/options render exactly as before; its image
    `User` is `testssl`, which the runner overrides to `65534:65534`
    regardless, same as before.
  - `httpx`: `projectdiscovery/httpx:v1.9.0` -> `v1.13.1` (confirmed the
    tag exists on Docker Hub). Checked every flag the manifest uses
    (`-silent`, `-disable-update-check`, `-target`, `-status-code`,
    `-title`, `-tech-detect`, `-rate-limit`, `-threads`, `-timeout`,
    `-delay`, `-follow-redirects`) against the real `runner/options.go`
    at the `v1.13.1` tag - all still exist with the same meaning.
    Also checked the PDCP `-auth` flag specifically, since that exact
    flag shape caused the `dnsx` interactive-prompt bug
    (`CHANGELOG_2026-08-06.md`): in httpx it is a goflags `DynamicVar`
    with default `"true"`, but reading goflags `v0.2.3`'s
    `dynamic_var.go` (the version httpx `v1.13.1` pins) confirms that
    default is only applied when `-auth` is passed with no value -
    `Set()` never runs when the flag is absent, so `PdcpAuth` stays
    empty and no PDCP prompt or upload is triggered. No `-auth=false`
    needed in `fixed_args`.
  - Updated the two manifest-scanning tests that assert the exact image
    names (`scans_testssl_plugin_manifest`,
    `scans_network_plugin_manifests`) and the stale `testssl` image
    reference in `PLUGINS.md`.
  - Version bumped to 0.3.8: `build-deb.sh` ships the `plugins/` tree
    inside the `.deb`, so without a bump `apt` would treat the rebuilt
    package as already installed and skip it (see `RUNNER.md`).
  - Verified: `cargo build --locked --release --bins`, `cargo test --lib`,
    `cargo test --bin slickchook`, and `cargo test --bin slickchook-runner`
    clean. Not yet exercised with a real container (no Docker socket
    access in this environment) - needs
    `sudo slickchook-plugin install plugins/testssl` and
    `plugins/httpx` on the real deployment, then a live `run_plugin` call
    for each (for `httpx`, with `tech_detect` set, since its follow-up
    guidance in `SKILL.md` depends on that output) to confirm the new
    images behave the same under this fleet's read-only/unprivileged
    runtime policy.

- Live-verified the `testssl` and `httpx` image updates above after
  merge (follow-up to that entry's own "not yet exercised" note, not an
  edit to it). Redeployed on the real host via the plugin-only path
  (`docker pull` of `ghcr.io/testssl/testssl.sh:latest` and
  `projectdiscovery/httpx:v1.13.1`, then
  `sudo slickchook-plugin install plugins/testssl` and `plugins/httpx`);
  the service restarted cleanly and stayed up. The operator then ran
  both plugins live from an MCP client and reported both working
  correctly under the fleet's real runtime policy. The installed
  `.deb` remains 0.3.7 - the 0.3.8 bump only matters for the packaged
  copy of `plugins/`, which takes effect on the next full package
  reinstall.

- Cleared the remaining `cargo clippy --all-targets` and `cargo fmt --check`
  findings outside `src/main.rs` (whose own clippy and fmt findings are fixed
  by the Streamable HTTP migration PR, which already rewrites that file).
  - `src/plugin_manager.rs`: new `RunIdHook` type alias for the run-id
    callback (`type_complexity`); collapsed the asset `source` validation
    into one `if let ... &&` (`collapsible_if`); built the test
    `DockerPolicy` with struct-update syntax (`field_reassign_with_default`).
  - `rustfmt` drift in `src/plugin_manager.rs`, `src/storage.rs`, and
    `src/bin/slickchook-runner.rs`.
  - No behavior change, so no version bump and no reinstall needed. Verified:
    `cargo build --locked --release --bins`, `cargo test --lib` (17/17),
    `--bin slickchook` (2/2), `--bin slickchook-runner` (6/6).
