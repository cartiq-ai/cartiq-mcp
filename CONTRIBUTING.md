# Contributing

Thanks for your interest in improving `cartiq-mcp`. Bug reports, documentation fixes and pull
requests are all welcome.

## Before you start

- For anything larger than a small fix, please open an issue first so we can agree on the
  approach.
- Security issues go to security@cartiq.net, not to the issue tracker. See
  [SECURITY.md](SECURITY.md).

## Development

The toolchain is pinned in `rust-toolchain.toml`; `rustup` installs it automatically.

```sh
cargo build
cargo fmt --all --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo deny check
```

CI runs exactly these four checks, and a pull request must pass all of them.

The tests never touch the network: protocol handling is tested against a fake upstream, and
the end-to-end tests in `crates/cartiq-mcp/tests/` run the real binary against a mock HTTP
server on a local socket. Please keep it that way, and add a test with each behaviour change.

## Layout

- `crates/cartiq-mcp-wire` — the MCP messages as plain functions over JSON. No I/O.
- `crates/cartiq-mcp` — the `cartiq-mcp` binary: configuration, the stdio loop and the HTTPS
  client.

## Ground rules

- **stdout is protocol only.** Anything diagnostic goes to stderr.
- **Don't reinterpret the API.** A tool's result, or the API's `{code, error}` refusal, is
  passed through as is so agents can act on the documented `code`.
- **Keep it small.** This proxy holds a key and forwards calls. New dependencies need a good
  reason.

## Commits and pull requests

Keep commits focused and describe *why* a change is needed. By contributing you agree that
your contributions are licensed under the MIT License in [LICENSE](LICENSE).

## Releasing

1. Move the `## [Unreleased]` entries in [CHANGELOG.md](CHANGELOG.md) into a new `## [X.Y.Z] - YYYY-MM-DD` section, bump `version` in the root `Cargo.toml`, and update the links at the bottom.
2. Tag the release commit `vX.Y.Z` and push the tag (`git tag vX.Y.Z && git push origin vX.Y.Z`).
3. The `Release` workflow builds the binaries and publishes the GitHub Release with that changelog section as its notes. If the section is missing, the release job fails and nothing is published.
