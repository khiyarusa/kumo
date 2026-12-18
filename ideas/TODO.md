# KUMO ideas

Done in v0.2.0:
- [x] Glossary manager in the local dashboard
- [x] Batch series command with resume (`kumo series --skip-existing`)
- [x] Translation memory + per-series `glossary.toml`
- [x] Code TODO/FIXME mining in Dream mode

Next candidates:
- [ ] Add EPUB export for translated chapters
- [ ] Add a light theme to the web dashboard (with a manual toggle)
- [ ] Per-series project file (`kumo.toml`) bundling glossary, style presets and default output naming
- [ ] Automatic panel detection to split tall webtoon pages for cleaner reading
- [ ] WebP / AVIF page output alongside JPEG
- [ ] Speech-bubble shape estimation (ellipse/polygon) for even better text fitting and rotated/tilted bubbles
- [ ] Load custom TTF fonts (normal/display/Nastaliq paths) for white-label typography
- [ ] Local OCR fallback (ONNX) for fully offline annotation
- [ ] CI tests comparing rendered Persian glyph snapshots and visual diffs
- [ ] Glossary-aware name-gender inference for Persian verb agreement (e.g. «رفتم/رفتی»)
- [ ] `kumo dream --watch` scheduler / systemd timer generator for nightly runs
