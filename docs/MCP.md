# KUMO MCP Server — KUMO as a tool for AI agents

`kumo mcp` runs KUMO as a **Model Context Protocol** server over stdin/stdout (JSON-RPC 2.0, line-delimited). AI agents (Claude Code / Desktop, Codex CLI, Cursor, custom orchestrators) can call KUMO tools directly: annotate pages, translate chapters/series/novels, run heuristic QA, learn from edited caches, manage glossaries & story bibles, search translation memory, plan Dream nights, run diagnostics and ask KUMO's assistant.

- **stdout is protocol-only.** Every log line produced by a tool is captured and returned inside the tool result; progress never corrupts the JSON-RPC stream.
- **No extra dependencies.** Implemented in pure Rust in `src/mcp.rs`.
- **Config:** the server uses the same `--config` / `KUMO_HOME` / environment variables as the CLI. Pass global flags before the subcommand: `kumo --config /path/config.toml --lang en mcp`.

## Connecting an agent

### Claude Code

```bash
claude mcp add kumo -- /absolute/path/to/kumo mcp
# or with explicit config:
claude mcp add kumo -- /absolute/path/to/kumo --config ~/.kumo/config.toml mcp
```

### Claude Desktop / generic JSON (`mcpServers`)

```json
{
  "mcpServers": {
    "kumo": {
      "command": "/absolute/path/to/kumo",
      "args": ["mcp"],
      "env": { "KUMO_API_KEY": "sk-..." }
    }
  }
}
```

On Windows use `"command": "C:\\Users\\you\\AppData\\Local\\KUMO\\kumo.exe"`.

### Codex CLI (`~/.codex/config.toml`)

```toml
[mcp_servers.kumo]
command = "/absolute/path/to/kumo"
args = ["mcp"]
```

## Tools

| Tool | Required args | Optional args | What it does |
| --- | --- | --- | --- |
| `kumo_status` | — | — | Version, redacted config, output/novel formats, TM size, history counts. Free (no AI). |
| `kumo_annotate` | `input` | `output`, `force` | Read bubbles from pages (vision AI or sidecar JSON) without rendering. Cheap first step. |
| `kumo_translate` | `input` | `output`, `mock`, `force`, `no_end_page`, `glossary`, `series`, `formats`, `quality`, `bible`, `translate_only` | Full manga/manhwa chapter pipeline (quality presets, story bible, translate-only, long strips); returns JSON report + logs. |
| `kumo_series` | `input` | `output`, `mock`, `force`, `no_end_page`, `skip_existing`, `glossary`, `formats`, `quality`, `bible` | Batch translate every chapter folder/CBZ in a series; returns per-chapter statuses. |
| `kumo_novel` | `input` | `output`, `formats`, `mock`, `force`, `glossary`, `series`, `title`, `author`, `tone`, `quality`, `bible` | EPUB/TXT/MD/HTML/folder → PDF (with bookmarks) + EPUB + MD/TXT; returns JSON report + logs. |
| `kumo_qa` | `input` | `glossary` | Free heuristic QA over cached annotations/sidecars; returns per-line issues JSON (no AI calls). |
| `kumo_learn` | `path` | — | Learn translations from edited caches/sidecars/novel caches into `~/.kumo/tm.json`. |
| `kumo_glossary_list` | — | `file` | Read `glossary.toml` (default `./glossary.toml`). |
| `kumo_glossary_add` | `source`, `target` | `file` | Add/update a term (creates the file). |
| `kumo_glossary_rule` | `rule` | `file` | Add a series style rule. |
| `kumo_glossary_extract` | `input` | `out`, `force`, `bible` | Build/expand a glossary with AI from annotations/sidecars; `bible=true` also writes `story-bible.md`. |
| `kumo_tm_stats` | — | — | Translation memory size/uses/path. |
| `kumo_tm_search` | `query` | `limit` | Search remembered source/translation lines. |
| `kumo_ideas` | — | `workspace`, `limit` | Rank ideas from notes, code TODOs and the pin queue. |
| `kumo_dream_plan` | — | `workspace`, `max_tasks` | Safe dry-run plan: selected ideas + suggested plans; writes nothing. |
| `kumo_stats` | — | — | Aggregate manga + novel history. |
| `kumo_doctor` | — | `ai` | Local diagnostics; `ai=true` adds an AI debugging pass (one AI call). |
| `kumo_ask` | `prompt` | `file`, `language` | Ask KUMO's AI companion; optional context file. |

`input` paths are local filesystem paths as seen by the KUMO process. `formats` accepts a comma string (`"pdf,cbz,pages,long"` for manga, `"pdf,epub,md,txt,pages"` for novels).

### Recommended agent workflow (manga / manhwa)

1. `kumo_status` — confirm API key/vision model, formats and TM.
2. `kumo_annotate` — produce `_cache/annotations` (or use the user's sidecar JSON; no vision model needed if sidecars exist).
3. `kumo_glossary_extract` (optional) / `kumo_glossary_add` / `kumo_glossary_rule` — lock names and style before translating.
4. `kumo_translate` with the desired `formats` (PDF always recommended; add `long` for webtoons, `pages` for previews) and `quality` (`ultra` for flagship chapters; `translate_only: true` to review text before rendering).
5. Inspect `report` (`quality_mode`, `qa_remaining`, `pages`, `bubbles`, `translated`, `tm_hits`, `shortened`, `min_font`, per-stage seconds, output paths) and `logs`; run `kumo_qa` on the output folder anytime (free) and `kumo_learn` after human edits.

Re-running is cheap: cached annotations/translations are reused, TM hits skip AI, and only missing bubbles are translated. Use `force=true` only to redo a chapter from scratch.

### Example conversation

Request:

```json
{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"agent","version":"1.0"}}}
{"jsonrpc":"2.0","id":2,"method":"tools/list"}
{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"kumo_translate","arguments":{"input":"/books/chapter-42","formats":"pdf,long"}}}
```

`tools/call` result:

```json
{
  "content": [{
    "type": "text",
    "text": "{\n  \"ok\": true,\n  \"output\": \"/books/chapter-42-kumo\",\n  \"report_path\": \"/books/chapter-42-kumo/kumo-report.json\",\n  \"logs\": [\"Translation pipeline: 14 pages — formats: pdf, long\", \"...\"],\n  \"report\": {\"pages\": 14, \"bubbles\": 96, \"translated\": 84, \"tm_hits\": 12, ...}\n}"
  }],
  "isError": false
}
```

Errors (missing files, missing API key, invalid formats, tool failures) are returned as `isError: true` with a readable message so the agent can self-correct. Unknown methods return JSON-RPC error `-32601`.

## Safety & cost

- Tools act on local files and write to the output folders you pass. Read-only tools (`kumo_status`, `kumo_stats`, `kumo_tm_*`, `kumo_ideas`, `kumo_glossary_list`, `kumo_dream_plan`) never modify anything or spend tokens.
- AI calls: `kumo_translate`/`kumo_annotate` (vision model if no sidecar/cache; parallelized by `ai.vision_concurrency`), `kumo_novel` (chat model per batch), `kumo_glossary_extract` (+bible), `kumo_doctor{ai:true}`, `kumo_ask`, and Dream's AI picker (only via CLI `dream`). `kumo_qa`, `kumo_learn`, `kumo_status`, `kumo_stats`, `kumo_tm_*`, `kumo_ideas`, `kumo_glossary_list`, `kumo_dream_plan` are free (no AI calls).
- API keys and config secrets are never returned by any tool; `kumo_status` reports only `has_api_key`.
- `kumo_dream_plan` is a dry-run planner; executing Dream agents remains a CLI action (`kumo dream`) with sanitized environment and local git checkpoints.

## Testing it yourself

```bash
printf '%s\n' \
  '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05"}}' \
  '{"jsonrpc":"2.0","id":2,"method":"tools/list"}' \
  '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"kumo_status","arguments":{}}}' \
  | kumo mcp
```
