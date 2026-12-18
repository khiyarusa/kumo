# Security

- KUMO runs locally and only talks to the API base URL you configure.
- API keys live in `~/.kumo/config.toml` or environment variables; they are redacted from `kumo config`, the web dashboard and logs.
- The dashboard binds to `127.0.0.1` by default. Do not expose it to the public internet without adding authentication/reverse-proxy protection. Its file endpoints only serve PDF/CBZ/JSON/image files from a tracked job's output folder (path traversal rejected) and saving settings never persists env-only keys (`KUMO_API_KEY`) to disk.
- Dream mode runs only local commands you configure and makes local git commits; it does not push or publish. External agents receive mandatory safety rules and a sanitized environment (KUMO secrets, GitHub/git tokens, publish tokens and cloud credentials stripped; see `docs/DREAM_MODE.md`).
- Report vulnerabilities privately via GitHub Security Advisories.
