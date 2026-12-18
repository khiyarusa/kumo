# KUMO ideas

Done in v0.2.0:
- [x] Glossary manager in the local dashboard
- [x] Batch series command with resume (`kumo series --skip-existing`)
- [x] Translation memory + per-series `glossary.toml`
- [x] Code TODO/FIXME mining in Dream mode

Done in v0.3.0:
- [x] Light-novel / web-novel pipeline (EPUB/TXT/MD/HTML → PDF/EPUB/MD/TXT)
- [x] Long-strip webtoon image export (`--formats long`)
- [x] Rotated/tilted text bubbles + rotated glass plates + contrast halo
- [x] MCP stdio server for AI agents (`kumo mcp`)
- [x] Interactive TUI menu + `kumo studio` (auto-open browser) + native file pickers + Windows installer
- [x] Natural page sorting and junk-file filtering

Done in v0.4.0:
- [x] Multi-stage translation quality engine (fast/balanced/high/ultra) + fidelity audit + critique/revise + QA repair
- [x] Story bible (`story-bible.md`) generation & auto-discovery
- [x] `--translate-only`, Persian orthography polish, MCP quality args, ch135 benchmark vs legacy

Done in v0.5.0:
- [x] Back-translation verification in ultra mode
- [x] Dashboard Translation editor & learning + `kumo learn` / `kumo_qa` CLI + MCP tools
- [x] Parallel vision prefetch + recursive slice splitting + annotation sanitizer
- [x] PDF bookmarks/outlines for novels, zero-copy CBZ, GIF/BMP/TIFF inputs

Next candidates:
- [ ] Copy illustrations from input EPUBs into the translated EPUB and match image anchors
- [ ] PDF outline/bookmarks + clickable TOC for novels (`/Outlines`)
- [ ] Vector-text PDF option for novels (embedded shaped font outlines) to reduce file size
- [ ] Add an EPUB → manga-style full-page image export and vice versa
- [ ] Light theme for the web dashboard (manual toggle)
- [ ] Per-series project file (`kumo.toml`) bundling glossary, style presets and output naming
- [ ] Automatic panel detection to split tall webtoon pages for cleaner reading
- [ ] Local OCR fallback (ONNX) for fully offline annotation
- [ ] Custom TTF fonts (normal/display/Nastaliq paths) for white-label typography
- [ ] Multi-column / vertical-text bubble detection improvements; ellipse/polygon bubble fitting
- [ ] Dream scheduler (`kumo dream --watch` / systemd timer / Task Scheduler generator)
- [ ] CI visual snapshot tests for Persian glyph rendering and novel pages
