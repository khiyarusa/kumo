# AI Companion & Self-Debugging

KUMO is wired to the same OpenAI-compatible endpoint (`ai.base_url`, `ai.api_key`, `ai.model`) for both translation and development/debugging tasks:

- `kumo doctor --ai` — collects a diagnostics report (config path, language, folder writability, bundled font shaping test, tool versions, API connectivity) and sends it to the model asking for concrete fixes and next steps.
- `kumo ask "..." --file error.log` — general companion; attach logs, crash traces or code snippets as context. Answers in the configured UI language.
- `kumo ui` — the dashboard's **Doctor & AI debugging** and **Ask KUMO AI** cards call the same endpoints.
- `kumo dream` — turns your TODO/ideas into specs, prompts, and optional external agent runs with checkpoints and a morning report.

Try prompts like:

```
The PDF was generated but Persian text is clipped in narrow bubbles. Here is the render code... what should I change?
Explain this error log and give me the exact config fix.
Review my KUMO style glossary for Solo Leveling and suggest missing terms.
```

Everything is sent only to the API endpoint you configure; keys are redacted from reports and the dashboard.
