# Security

- KUMO runs locally and only talks to the API base URL you configure.
- API keys live in `~/.kumo/config.toml` or environment variables; they are redacted from `kumo config`, the web dashboard and logs.
- The dashboard binds to `127.0.0.1` by default. Do not expose it to the public internet without adding authentication/reverse-proxy protection.
- Dream mode runs only local commands you configure and makes local git commits; it does not push or publish.
- Report vulnerabilities privately via GitHub Security Advisories.
