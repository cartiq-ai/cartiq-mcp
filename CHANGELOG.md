# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

cartiq-mcp has no tagged releases yet.

### Added

- `cartiq-mcp`, a local stdio MCP server that forwards tool calls (search, resolve, lookup, product, offers, price history, compare, market and brand analysis) to the CartIQ API with your own API key. The tool list is read live from the market's `describe`.
- `cartiq-mcp-wire`, the MCP wire-format crate.
- Release workflow that builds archives with SHA-256 checksums for Linux (x86_64, aarch64), macOS (Intel, Apple silicon) and Windows (x86_64).
- CI on Linux, macOS and Windows, with cargo-deny checks for advisories, licences and sources (#15); Dependabot version updates.

[Unreleased]: https://github.com/cartiq-ai/cartiq-mcp/commits/main
