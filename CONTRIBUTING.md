# Contributing to KUMO

Thanks for helping! Please keep PRs focused and small.

1. `cargo fmt --all`
2. `cargo clippy --all-targets -- -D warnings`
3. `cargo test`
4. If you touch rendering, run `kumo demo -o /tmp/kumo-demo` and attach the output image/PDF in your PR.
5. Never commit real API keys, tokens, cookies or copyrighted manga pages.

Ideas are welcome in `ideas/` or via issues. Persian typography/translation style improvements should update `docs/TRANSLATION.md` and `src/translate.rs`.
