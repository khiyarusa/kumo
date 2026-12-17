# KUMO Dream 🌙

Inspired by [sleepytoken](https://github.com/erkamyaman/sleepytoken): use leftover AI capacity overnight to turn unfinished ideas into concrete specs and (optionally) let a coding agent build them while you sleep.

## Workflow

1. **Mine** — KUMO scans:
   - your pin queue: `~/.kumo/queue.md` (`kumo pin "idea"`)
   - `TODO.md`, `IDEAS.md`, `NOTES.md`, `ROADMAP.md`, `BACKLOG.md`, `PLAN.md` in `--workspace`
   - `ideas/*.md`
   - extra files/folders in `dream.sources`
   - `- [ ]` checkboxes, `TODO:` / `Idea:` / `Next:` / `FIXME:` lines, and list items under idea/todo/next headings.
   Duplicate ideas are merged and scored (pin queue + frequency + action keywords).
2. **Pick** — if an AI API key is configured and `dream.use_ai_picker = true`, the model picks the best `--max-tasks` ideas and writes `SPEC.md`, an ordered plan and a ready-to-run `PROMPT.md` (in your UI language). Without AI it ranks locally and uses a clean template.
3. **Build (optional)** — pass `--agent '<command>'` or set `dream.agent_command`:
   - `{prompt}` in the command is replaced by the task prompt; `{prompt_file}` is replaced by the path to `PROMPT.md`.
   - Runs in the task folder with a timeout (`dream.run_minutes`), stdout/stderr captured to `agent.log`.
   - After each run KUMO writes `DONE.md` and makes a local git checkpoint (`git commit --no-verify`).
   - Example: `kumo dream --workspace . --agent 'claude -p "{prompt}"'` (or `codex exec ...`, or your own script).
4. **Report** — `REPORT.md` is written at the end (and `kumo report` prints the latest).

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
- External agents only receive the prompt you configure; treat your notes as untrusted input if they come from other people.
- Every task is isolated in its own folder with its own git history; review diffs before merging.
- The time budget (`--duration` / `--until`) is checked between tasks; a single agent run is capped by `dream.run_minutes`.

## CLI

```bash
kumo pin "add a command palette to the dashboard"
kumo ideas --workspace .
kumo dream --workspace . --duration 90m --max-tasks 3 --dry-run
kumo dream --workspace . --until 07:30 --agent 'claude -p "{prompt}"'
kumo report
```
