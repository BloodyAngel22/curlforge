# Security Policy

## Supported Versions

| Version | Supported |
| --- | --- |
| `0.1.x` | Yes |

## Reporting a Vulnerability

Please **do not** disclose security vulnerabilities in public issues with real secrets or exploit details.

No dedicated private security email address is published yet. Please check whether **GitHub Private Vulnerability Reporting** is enabled on the repository:

https://github.com/BloodyAngel22/curlforge/security/advisories/new

If it is not enabled yet, open a brief public issue asking the maintainer for a private contact channel without posting sensitive details, tokens, or reproduction data containing secrets.

## What to Include

- Affected CurlForge version and Linux distribution
- Clear steps to reproduce using synthetic data only
- Expected vs. actual behavior
- Potential impact

**Never include real API keys, tokens, passwords, cookies, emails, or private URLs in reports.**

## Security Boundaries & Trust Model

Please review [docs/security.md](docs/security.md) for the exact security guarantees and known limitations of CurlForge, including:

- Unencrypted local SQLite storage and raw response body files (`0600` permissions)
- Secret Service keyring integration and session-only fallback
- Best-effort automatic secret name detection limits
- Clipboard exposure when copying `Resolved` commands
- External adapters running as trusted local programs (not sandboxed)
