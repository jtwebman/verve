#!/usr/bin/env python3
"""PreToolUse guard for Claude Code and Codex: agents may not skip or fake Verve's git hooks.

Reads the hook payload (JSON) on stdin. Exit 2 blocks the tool call; the message on
stderr goes back to the agent. Run with no stdin args via `--self-test` to check the rules.
"""
import json
import os
import re
import subprocess
import sys

RULES = [
    (r"--no-veri", "`--no-verify` skips the hooks (format, lint, tests, AI review)."),
    (r"\bgit\b[^|;&\n]*(\s-C\s|--git-dir|--work-tree)[^|;&\n]*\b(commit|push)\b", "Run git commit/push from inside this repo, not with -C/--git-dir/--work-tree."),
    (r"\bgit\b[^|;&\n]*\bcommit\b[^|;&\n]*\s-[a-zA-Z]*n[a-zA-Z]*\b", "`git commit -n` skips the hooks."),
    (r"(?i)core\.hookspath(?![\s=]+\.githooks(?=$|[\s;&|'\"]))", "Changing `core.hooksPath` disables the repo hooks."),
    (r"\bgit\b[^|;&\n]*\bpush\b[^|;&\n]*(\s--force|\s-[a-zA-Z]*f[a-zA-Z]*\b|\s\+\S)", "Force-pushing is not allowed for agents."),
    (r"verve-reviews", "The AI review records are written only by the hooks."),
]

EDIT_WORDS = r"\b(rm|mv|cp|chmod|sed\s+-i|tee|truncate|ln)\b|>\s*\S*(\.githooks|scripts/(check|review)\.sh)"


def strings(x):
    if isinstance(x, str):
        yield x
    elif isinstance(x, dict):
        for v in x.values():
            yield from strings(v)
    elif isinstance(x, list):
        for v in x:
            yield from strings(v)


def problems(cmd):
    out = []
    cmd = cmd.replace('"', " ").replace("'", " ")  # the shell drops quotes, so `"-n"` is `-n`
    for pattern, why in RULES:
        if re.search(pattern, cmd):
            out.append(why)
    # Shell edits to the gate itself (editing it with the editor tools is fine and gets reviewed).
    if re.search(r"\.githooks/|scripts/(check|review)\.sh|scripts/agent-guard\.py", cmd) and re.search(EDIT_WORDS, cmd):
        out.append("Don't change the hooks or check scripts from the shell; edit them as files so the change is reviewed.")
    if re.search(r"\bgit\b[^|;&\n]*\b(commit|push)\b", cmd):
        try:
            hp = subprocess.run(["git", "config", "core.hooksPath"], capture_output=True, text=True).stdout.strip()
        except OSError:
            hp = ""
        if hp != ".githooks":
            out.append("Git hooks aren't enabled in this clone. Run `bash scripts/setup-hooks.sh` first.")
        else:
            top = subprocess.run(["git", "rev-parse", "--show-toplevel"], capture_output=True, text=True).stdout.strip()
            hooks = ["pre-commit", "commit-msg", "pre-merge-commit", "pre-push"]
            if not top or not all(os.access(os.path.join(top, ".githooks", h), os.X_OK) for h in hooks):
                out.append("This checkout has no .githooks (an old branch?), so commits here would skip the gate. Don't commit or push from it.")
    return out


def main():
    if sys.argv[1:] == ["--self-test"]:
        bad = ["git commit --no-verify -m x", "git commit -anm x", "git -c core.hooksPath=/dev/null commit -m x",
               "git push --force origin main", "git config CORE.HOOKSPATH /tmp", "git push -uf origin main", "git commit --no-veri -m x", "git -C ../other commit -m x", 'git commit "-n" -m x', "git push origin '+main'", "git -c core.hooksPath=.githooks-disabled commit -m x", "git push --force-if-includes origin main", "git push origin +main", "echo PASS > .git/verve-reviews/a.txt",
               "rm .githooks/pre-commit", "sed -i '' s/x/y/ scripts/review.sh"]
        good = ["git config core.hooksPath .githooks", "cargo test", "git status", "git log -n 5", "git push -u origin main", "cat scripts/review.sh"]
        for c in bad:
            assert [p for p in problems(c) if "aren't enabled" not in p], c
        for c in good:
            assert not [p for p in problems(c) if "aren't enabled" not in p], c
        print("agent-guard self-test ok")
        return 0
    try:
        payload = json.load(sys.stdin)
    except (ValueError, OSError):
        return 0  # not a payload we understand; don't break the agent
    found = []
    for s in strings(payload.get("tool_input", payload)):
        found += problems(s)
    if found:
        print("Blocked by verve agent-guard:\n- " + "\n- ".join(dict.fromkeys(found)), file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main())
