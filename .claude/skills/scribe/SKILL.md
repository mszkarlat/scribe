---
name: scribe
description: Open scribe in a herdr pane beside Claude, on a file or folder, by default the one just changed in this session.
disable-model-invocation: true
argument-hint: "[file or folder]"
allowed-tools: Bash(.claude/skills/scribe/open-pane.sh:*)
---

Open scribe on one target with `.claude/skills/scribe/open-pane.sh "<target>"`. Run it once, from the project root.

Choose the target:

1. If the user gave one (`$ARGUMENTS`), use it as is.
2. Otherwise, if you wrote or edited exactly one file in this session, use that file.
3. Otherwise, if you changed several files, use the git repository root and pass `--diff` first: `open-pane.sh --diff "<repo root>"`. scribe then opens it listing only the changed files, each marked against git's HEAD.
4. Otherwise, use the current directory.

After it runs, reply in one line saying what was opened. If the script fails, show its message and do not retry with another method.
