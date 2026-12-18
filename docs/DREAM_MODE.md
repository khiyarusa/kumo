# KUMO Dream 🌙

Inspired by [sleepytoken](https://github.com/erkamyaman/sleepytoken): use leftover AI capacity overnight to turn unfinished ideas into concrete specs and (optionally) let a coding agent build them while you sleep.

## Workflow

1. **Mine** — KUMO scans:
   - your pin queue: `~/.kumo/queue.md` (`kumo pin "idea"`)
   - `TODO.md`, `IDEAS.md`, `NOTES.md`, `ROADMAP.md`, `BACKLOG.md`, `PLAN.md` in `--workspace`
   - `ideas/*.md`
   - extra files/folders in `dream.sources`
   - source-code comments containing `TODO`, `FIXME`, `XXX` or `HACK` (bounded to depth 4, files ≤ 220 KB, skipping `target`, `node_modules`, build/VCS folders, capped at 50 hits / 4000 files)
   - `- [ ]` checkboxes, `TODO:` / `Idea:` / `Next:` / `FIXME:` lines, and list items under idea/todo/next headings.
   Duplicate ideas are merged and scored (pin queue + frequency + action keywords + code TODOs).
2. **Pick** — if an AI API key is configured and `dream.use_ai_picker = true`, the model picks the best `--max-tasks` ideas and writes `SPEC.md`, an ordered plan and a ready-to-run `PROMPT.md` (in your UI language). Without AI it ranks locally and uses a clean template.
3. **Build (optional)** — pass `--agent '<command>'` or set `dream.agent_command`:
   - `{prompt}` expands to the task prompt and `{prompt_file}` to the absolute path of `PROMPT.md`. Both are injected through environment variables (`KUMO_PROMPT` / `KUMO_PROMPT_FILE`) with shell-quote-aware expansion — the prompt text is never inlined into the shell command, so quotes, newlines, `$()` or backticks in your notes cannot break the command. A command with no placeholder receives `"${KUMO_PROMPT}"` as its last argument.
   - Prefer `{prompt_file}` for wrappers, nested shells or scripts; use `{prompt}` only at a single shell level (e.g. `claude -p "{prompt}"` or `codex exec {prompt}`). Do **not** put `{prompt}` inside `sh -c "..."` or `eval`, because the inner shell would re-parse the prompt text.
   - Runs in the task folder with timeout (`dream.run_minutes`), **capped by the remaining `--duration` / `--until` budget**; stdout/stderr captured to `agent.log`, stdin closed.
   - After each run KUMO writes `DONE.md` and makes a local git checkpoint (`git commit --no-verify`).
   - Example: `kumo dream --workspace . --agent 'claude -p "{prompt_file}"'` (or `codex exec ...`, or your own script).
4. **Report** — `REPORT.md` is written at the end (and `kumo report` prints the latest). It lists each task's status, source, folder and number of local checkpoints.

## Output layout

```
~/.kumo/dreams/2026-12-17/
  REPORT.md
  01-add-a-command-palette/
    TASK.md SPEC.md PROMPT.md NOTES.md DONE.md agent.log
  ...
```

## Safety

- Dream mode never pushes, opens PRs, publishes, sends messages, signs up for anything, or spends money.
- **Prompt rules are appended to every task** (`DREAM_SAFETY_RULES` in `src/dream.rs`): stay inside the task folder, no `git push` / PRs / releases / publishing / spending, never read or commit secrets (`.env`, keys, credential stores), keep changes minimal and tested, update `NOTES.md`.
- **Sanitized environment for the external agent:** variables are stripped before spawning when they start with `KUMO_`; are `GH_TOKEN`, `GITHUB_TOKEN`, `GIT_ASKPASS`, `SSH_AUTH_SOCK`, publish/registry tokens (`NPM_TOKEN`, `CARGO_REGISTRY_TOKEN`, `PYPI_TOKEN`, ...), `DOCKER_*`, `KUBE*`; start with `AWS_`, `AZURE_`, `GOOGLE_`, `GCP_`; or end with `_KEY`, `_SECRET`, `_TOKEN`, `_PASSWORD`/contain `PASSWORD`. `GIT_TERMINAL_PROMPT=0`, `KUMO_DREAM=1`, `KUMO_SAFE=1` and `KUMO_TASK_DIR` are pinned.
  - Vendor LLM auth needed by the agent CLI itself (`ANTHROPIC_*`, `CLAUDE_*`, `OPENAI_*`, `CODEX_*`) is intentionally kept so subscription/API logins continue to work.
- External agents only receive the prompt you configure; treat your notes as untrusted input if they come from other people.
- Every task is isolated in its own folder with its own git history; review diffs before merging. The task folder's git repo has no remote, so pushing is not possible even if an agent tried.
- The time budget (`--duration` / `--until`) is checked between tasks and each agent run is capped by the remaining budget.

## CLI

```bash
kumo pin "add a command palette to the dashboard"
kumo ideas --workspace .
kumo dream --workspace . --duration 90m --max-tasks 3 --dry-run
kumo dream --workspace . --until 07:30 --agent 'claude -p "{prompt_file}"'
kumo dream --workspace . --mock            # spec-only, no AI picker, no external agent needed
kumo report
```
