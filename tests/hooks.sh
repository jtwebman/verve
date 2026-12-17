#!/usr/bin/env bash
# Integration test for the git hooks: a throwaway clone with a stub reviewer and a stub check,
# so it's fast and makes no AI calls. Run by scripts/check.sh.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
t=$(mktemp -d)
trap 'rm -rf "$t"' EXIT
fail() { echo "hooks test FAIL: $*"; exit 1; }

# Stub reviewer: logs each call, answers with $STUB_VERDICT (default PASS).
mkdir "$t/bin"
cat >"$t/bin/claude" <<EOF
#!/usr/bin/env bash
cat >/dev/null
echo review >>"$t/reviews.log"
printf 'No findings.\nVERDICT: %s\n' "\${STUB_VERDICT:-PASS}"
EOF
chmod +x "$t/bin/claude"
export PATH="$t/bin:$PATH" VERVE_REVIEWER=claude
unset CLAUDECODE GIT_DIR GIT_INDEX_FILE GIT_WORK_TREE
touch "$t/reviews.log"
reviews() { wc -l <"$t/reviews.log" | tr -d ' '; }

# Test commits use `git add -f`, so whatever .gitignore the clone has can't hide the test files.
# A clone of the repo's history (VERVE_REPO when run on a snapshot) carrying the gate files from
# $root, with a check that fails only if "$fx/FAIL_CHECK" exists.
git clone -q "${VERVE_REPO:-$root}" "$t/repo"
cd "$t/repo"
fx="hooks-fixture-$$-$RANDOM"   # fixture files live here, so nothing already in the repo collides
git config user.name "hooks test"
git config user.email "hooks-test@example.invalid"
rm -rf .githooks scripts && mkdir -p .githooks scripts   # exactly the gate under test, nothing left over
cp "$root"/.githooks/* .githooks/
cp "$root"/scripts/{review.sh,snapshot.sh,agent-guard.py,setup-hooks.sh} scripts/
printf '#!/usr/bin/env bash\ncd "${1:-.}"\n! ls hooks-fixture-*/FAIL_CHECK >/dev/null 2>&1\n' >scripts/check.sh
git add -A -f
git commit -q -m "test setup"
git init -q --bare "$t/remote.git"
git remote set-url origin "$t/remote.git"
git push -q origin HEAD:refs/heads/main
bash scripts/setup-hooks.sh >/dev/null
mkdir "$fx"

commit() { git add -A -f && git commit -q -m "$1" >"$t/out" 2>&1; }
has_trailer() { git log -1 --format='%(trailers:key=AI-Review,valueonly)' | grep -q '^pass by claude'; }

# 1. A normal commit is reviewed once and stamped; pushing reuses the review and the check.
echo one >"$fx/a.txt"
commit one || fail "normal commit: $(cat "$t/out")"
has_trailer || fail "normal commit has no AI-Review trailer"
[ "$(reviews)" = 1 ] || fail "expected 1 review, got $(reviews)"
git push -q origin HEAD:refs/heads/main 2>"$t/out" || fail "push of a reviewed commit: $(cat "$t/out")"
[ "$(reviews)" = 1 ] || fail "push re-reviewed an already reviewed commit"

# 2. A blocking review stops the commit.
echo two >"$fx/a.txt"
STUB_VERDICT=BLOCK commit blocked && fail "a BLOCK verdict let the commit through"
git reset -q --hard

# 3. A failing check stops the commit.
touch "$fx/FAIL_CHECK"
commit failing && fail "a failing check let the commit through"
rm "$fx/FAIL_CHECK"
git reset -q --hard

# 4. A commit made with --no-verify is reviewed and checked at push instead.
echo three >"$fx/a.txt"
git add -A -f && git commit -q --no-verify -m "skipped hooks"
before=$(reviews)
STUB_VERDICT=BLOCK git push -q origin HEAD:refs/heads/main 2>/dev/null && fail "pushed a --no-verify commit its review blocked"
git push -q origin HEAD:refs/heads/main 2>"$t/out" || fail "push of a --no-verify commit after review: $(cat "$t/out")"
[ "$(reviews)" -gt "$before" ] || fail "--no-verify commit wasn't reviewed at push"

# 5. An amended commit (new tree, old trailer) is re-reviewed at push; a BLOCK stops the push.
echo four >"$fx/a.txt"
commit four || fail "commit four: $(cat "$t/out")"
echo four-changed >"$fx/a.txt"
git add -A -f && git commit -q --amend --no-edit --no-verify
before=$(reviews)
STUB_VERDICT=BLOCK git push -q origin HEAD:refs/heads/main 2>/dev/null && fail "pushed an amended commit its review blocked"
git push -q origin HEAD:refs/heads/main 2>"$t/out" || fail "push of a re-reviewed amend: $(cat "$t/out")"
[ "$(reviews)" -gt "$before" ] || fail "amended commit wasn't re-reviewed"

# 6. An amended commit whose new tree fails the check can't be pushed.
echo c >"$fx/c.txt"
commit c || fail "commit c: $(cat "$t/out")"
touch "$fx/FAIL_CHECK"
git add -A -f && git commit -q --amend --no-edit --no-verify
git push -q origin HEAD:refs/heads/main 2>/dev/null && fail "pushed a commit that fails the check"
git reset -q --hard origin/main

# 7. Unstaged edits to the gate block commits and pushes.
echo "# edit" >>.githooks/pre-push
echo five >"$fx/a.txt" && git add -f "$fx/a.txt"
git commit -q -m five 2>/dev/null && fail "committed with unstaged edits to the gate"
git push -q origin HEAD:refs/heads/main 2>/dev/null && fail "pushed with uncommitted edits to the gate"
git checkout -q -- .githooks/pre-push
git reset -q --hard

# 8. Merge commits are reviewed and stamped too.
git checkout -q -b "hooks-test-side-$$"
echo side >"$fx/b.txt"
commit side || fail "commit on side: $(cat "$t/out")"
git checkout -q -
echo six >"$fx/a.txt"
commit six || fail "commit six: $(cat "$t/out")"
git merge -q --no-ff "hooks-test-side-$$" -m "merge side" >"$t/out" 2>&1 || fail "merge: $(cat "$t/out")"
has_trailer || fail "merge commit has no AI-Review trailer"
git push -q origin HEAD:refs/heads/main 2>"$t/out" || fail "push with a merge: $(cat "$t/out")"

# 9. An empty editor message still aborts the commit (the trailer must not rescue it).
echo seven >"$fx/a.txt" && git add -f "$fx/a.txt"
GIT_EDITOR='f() { sed -i.bak "/^[^#]/d" "$1"; }; f' git commit -q 2>/dev/null && fail "an emptied message still committed"
git reset -q --hard

# 10. The same, when the editor leaves only some of git's comment lines.
echo eight >"$fx/a.txt" && git add -f "$fx/a.txt"
GIT_EDITOR='f() { sed -i.bak "/^[^#]/d; /Please enter/d" "$1"; }; f' git commit -q 2>/dev/null && fail "a comments-only message still committed"
git reset -q --hard

# 11. A message of only "#" lines gets no trailer (so git's empty-message abort still works).
echo nine >"$fx/a.txt" && git add -f "$fx/a.txt"
git commit -q -m "#123" >"$t/out" 2>&1 || fail "commit #123: $(cat "$t/out")"
git log -1 --format=%B | grep -q AI-Review && fail "trailer added to a comments-only message"
git reset -q --hard origin/main

echo "hooks test ok"
