# Security policy

## Reporting a vulnerability

Please report security issues privately by email to **security@cartiq.net**. Do not open a
public GitHub issue for a suspected vulnerability.

Include what you can of:

- a description of the issue and its impact,
- steps to reproduce, or a proof of concept,
- the release you are running (or the revision you built from) and your platform.

We aim to acknowledge a report within three business days and to keep you informed while we
investigate and fix it. We are happy to credit reporters who wish to be named once a fix has
shipped.

## Scope

This repository contains the local MCP proxy. It holds your API key in memory and sends it
only to the configured API origin, over HTTPS unless you explicitly opt out for local
development. Issues in how the key is handled, sent or logged are in scope.

Issues in the hosted CartIQ API itself are also welcome at the same address.

## Handling your API key

- Never commit your `CARTIQ_API_KEY` to a repository or paste it in an issue.
- If a key may have leaked, revoke it from your account at https://www.cartiq.net and create
  a new one.
