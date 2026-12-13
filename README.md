# cartiq-mcp

[![CI](https://github.com/cartiq-ai/cartiq-mcp/actions/workflows/ci.yml/badge.svg)](https://github.com/cartiq-ai/cartiq-mcp/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

CartIQ's commerce tools for AI agents, over the [Model Context Protocol](https://modelcontextprotocol.io).

`cartiq-mcp` is a small, local MCP server that speaks stdio to your MCP client (Claude
Desktop, Claude Code, Cursor, and others) and forwards each tool call to the
[CartIQ API](https://www.cartiq.net) with your own API key. It holds no data of its own: it
is a thin, auditable proxy, so what your agent sees is exactly what the API answered.

Your agent gets tools such as:

| tool | what it does |
|---|---|
| `search` | search the resolved catalog with hard facet filters and verified prices |
| `resolve` | turn a messy merchant title into the canonical product |
| `lookup` | look up a product by barcode (EAN, UPC, GTIN, ISBN) |
| `product`, `offers`, `price_history` | read one product, its current offers, and its dated prices |
| `compare`, `alternatives` | align products on facets; find competing products |
| `market_map`, `gaps`, `trend`, `whitespace` | market-level supply and demand analysis |
| `position`, `brand_brief`, `assortment_gap`, `why_not` | brand and merchant intelligence |

The list your client shows is read live from the market's own `describe`, so it always
matches what that market serves, with each tool's JSON Schema.

## Get an API key

Sign up at **https://www.cartiq.net** and create an API key.

## Install

### Prebuilt binaries

Download the archive for your platform from the
[latest release](https://github.com/cartiq-ai/cartiq-mcp/releases/latest) (Linux x86_64/aarch64,
macOS Intel/Apple silicon, Windows x86_64), unpack it, and put `cartiq-mcp` somewhere on your
`PATH`. Each archive has a `.sha256` checksum beside it.

```sh
# example: Linux x86_64
VERSION=v0.1.0
curl -LO https://github.com/cartiq-ai/cartiq-mcp/releases/download/$VERSION/cartiq-mcp-$VERSION-x86_64-unknown-linux-gnu.tar.gz
tar xzf cartiq-mcp-$VERSION-x86_64-unknown-linux-gnu.tar.gz
install cartiq-mcp-$VERSION-x86_64-unknown-linux-gnu/cartiq-mcp ~/.local/bin/
```

### From source

With a Rust toolchain ([rustup](https://rustup.rs)):

```sh
cargo install --git https://github.com/cartiq-ai/cartiq-mcp cartiq-mcp
```

## Configure

`cartiq-mcp` is configured entirely through environment variables:

| variable | required | default | meaning |
|---|---|---|---|
| `CARTIQ_API_KEY` | yes | | your API key, sent as `Authorization: Bearer <key>` |
| `CARTIQ_MARKET` | no | `sg` | the market to serve, as its two-letter id (`sg`, `jp`, `us`, ...) |
| `CARTIQ_API_URL` | no | `https://serve.cartiq.net` | the API origin; must be `https` |
| `CARTIQ_MCP_ALLOW_HTTP` | no | | set to `1` to allow a plain `http://` origin, for a local development server only. The key is then sent in clear text, and a warning is printed to stderr |

### Claude Code

```sh
claude mcp add cartiq -e CARTIQ_API_KEY=your-key -e CARTIQ_MARKET=sg -- cartiq-mcp
```

### Claude Desktop

Edit `claude_desktop_config.json` (Settings → Developer → Edit Config):

```json
{
  "mcpServers": {
    "cartiq": {
      "command": "cartiq-mcp",
      "env": {
        "CARTIQ_API_KEY": "your-key",
        "CARTIQ_MARKET": "sg"
      }
    }
  }
}
```

If Claude Desktop cannot find the binary, give `command` its absolute path.

### Cursor

Add to `~/.cursor/mcp.json` (all projects) or `.cursor/mcp.json` (one project):

```json
{
  "mcpServers": {
    "cartiq": {
      "command": "cartiq-mcp",
      "env": {
        "CARTIQ_API_KEY": "your-key",
        "CARTIQ_MARKET": "sg"
      }
    }
  }
}
```

### Other clients

Any MCP client that can launch a stdio server works: run `cartiq-mcp` with the environment
above. Protocol revisions `2025-06-18`, `2025-03-26` and `2024-11-05` are supported.

## Hosted endpoint (no install)

If your client speaks MCP over HTTP (Streamable HTTP, revisions `2025-06-18` and
`2025-03-26`), you can skip the local binary and point it at the hosted endpoint for a
market:

```
https://serve.cartiq.net/markets/{market}/mcp
```

with your key in an `Authorization: Bearer <key>` header. For example, in Claude Code:

```sh
claude mcp add --transport http cartiq https://serve.cartiq.net/markets/sg/mcp \
  --header "Authorization: Bearer $CARTIQ_API_KEY"
```

The hosted endpoint and `cartiq-mcp` share the protocol code in
[`crates/cartiq-mcp-wire`](crates/cartiq-mcp-wire), so they answer the same request the same
way.

## Errors

When the API refuses a call, the tool result has `isError: true` and its text is the API's own
JSON body, `{"code": "...", "error": "..."}`. Agents should act on `code`; `error` is a sentence
for a person. Common codes:

| code | meaning | what to do |
|---|---|---|
| `missing_key`, `invalid_key` | no key, or a key that is not (yet) valid | check `CARTIQ_API_KEY` |
| `rate_limited` | the per-minute rate is spent | wait and retry |
| `quota_exhausted` | the monthly quota is used up | retrying does not help until it renews |
| `capability_unavailable` | this market does not serve this tool yet | try again after the market's next publication |
| `jurisdiction_not_ready` | the market is still loading | retry with backoff |
| `invalid_argument`, `unknown_parameter` | a bad argument | fix the call |

If the API cannot be reached at all, the code is `unreachable`; if something other than the API
answered (for example a proxy's error page), the code is `upstream`.

The full list of codes, and every tool's parameters, are in the API reference at
https://www.cartiq.net.

## Troubleshooting

- **The server does not start.** Run `cartiq-mcp` in a terminal: configuration problems are
  printed to stderr (for example a missing `CARTIQ_API_KEY`).
- **The tool list is empty or fails.** `tools/list` reads
  `https://serve.cartiq.net/markets/<market>/describe`; check that the market id is right and
  that the machine can reach the API.

## Development

See [CONTRIBUTING.md](CONTRIBUTING.md). In short:

```sh
cargo fmt --all --check
cargo clippy --all-targets -- -D warnings
cargo test
```

## Security

Please report vulnerabilities to security@cartiq.net. See [SECURITY.md](SECURITY.md).

## License

[MIT](LICENSE) © 2026 CartIQ
