#!/bin/sh
# Fails on a fixed real-time pause in test code longer than 50 ms that does not say why.
#
# Tests should wait for a condition (a poll that returns the moment it holds), or move a paused
# or injected clock, not sleep. So a sleep inside a loop (a poll's interval) is fine, and so are
# sleeps in a file whose tests run on a paused clock (`start_paused`). A pause that is part of
# the scenario (an app that answers slowly, a stream with a gap) is fine too: mark it with
# `sleep-ok: <why>` on the same line or the line above.
#   scripts/check-test-sleeps.sh
# Checks: Rust `sleep(Duration::from_secs|from_millis(N))` in crates/*/tests and in src test
# modules, Playwright `waitForTimeout`, and shell `sleep N` in the test scripts.
set -eu
cd "$(dirname "$0")/.."
out=$(mktemp)
trap 'rm -f "$out"' EXIT
{
  find crates -path '*/tests/*' -name '*.rs'
  # src files with test modules: only their test part is checked (from `#[cfg(test)]` on)
  grep -rl '#\[cfg(test)\]' crates/*/src --include='*.rs' | sed 's/^/@/'
  ls ui/e2e/*.mjs scripts/test-*.sh scripts/dashboard-*e2e.sh 2>/dev/null
} | while read -r f; do
  from_test=0
  case "$f" in @*) f=${f#@}; from_test=1 ;; esac
  grep -q 'start_paused = true' "$f" && continue
  awk -v f="$f" -v from_test="$from_test" '
    BEGIN { on = !from_test }
    /#\[cfg\(test\)\]/ { on = 1 }
    {
      ok = (index($0, "sleep-ok:") || index(prev, "sleep-ok:"))
      prev = $0
      # a loop opened in the last few lines: this sleep is a poll interval
      if ($0 ~ /(^|[^a-z_])(loop|while|for|until)([^a-z_]|$)|\.tick\(/) looped = NR
      if (!on || ok || (looped && NR - looped <= 20)) next
      ms = -1
      if (match($0, /sleep\(([a-z_]+::)*Duration::from_(secs|millis)\([0-9_]+\)/)) {
        s = substr($0, RSTART, RLENGTH); unit = (s ~ /from_secs/) ? 1000 : 1
        gsub(/[^0-9]/, "", s); ms = s * unit
      } else if (match($0, /waitForTimeout\([0-9_]+/)) {
        s = substr($0, RSTART, RLENGTH); gsub(/[^0-9]/, "", s); ms = s
      } else if (f ~ /\.sh$/ && match($0, /(^|[;&| \t])sleep [0-9.]+/)) {
        s = substr($0, RSTART, RLENGTH); sub(/.*sleep /, "", s); ms = s * 1000
      }
      if (ms > 50) { printf "%s:%d: a %d ms sleep in a test: wait for a condition, or say why (sleep-ok: ...)\n", f, NR, ms; bad = 1 }
    }
    END { exit bad }
  ' "$f" || echo FAIL
done > "$out"
grep -v '^FAIL$' "$out" || true
! grep -q '^FAIL$' "$out"
