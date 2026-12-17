#!/bin/sh
# One case of the installer's DNS check, run by scripts/test-install-dns.sh. The check's own code is
# cut out of scripts/install/install-server.sh and run here with stand-ins for the questions and the
# machine's addresses. Environment: ROOT (the repo), CASE_DIR (answers, fake DNS), WIZ, IP_VAL,
# LOCAL_IPS, SKIP_DNS, HOST_NAME. Answers are the lines of $CASE_DIR/answers; the answer "fix" points
# the fake DNS at this server and then checks again, like someone who just added the record.
set -u
c_bold="" c_off="" mark_arrow="->"
say() { printf '%s\n' "$*"; }
step() { printf '\n== %s\n' "$*"; }
ok() { printf '  ok: %s\n' "$*"; }
note() { printf '  note: %s\n' "$*"; }
bad() { printf '  bad: %s\n' "$*"; }
warn() { printf '  warn: %s\n' "$*"; }
tty_print() { printf '%s\n' "$1"; }
have_local_ip() { case " $LOCAL_IPS " in *" $1 "*) return 0 ;; esac; return 1; }
read_line() {
  if ! IFS= read -r REPLY <&3; then echo "CANCELLED (no more answers)"; exit 9; fi
  if [ "$REPLY" = fix ]; then printf '%s\n' "$IP_VAL" > "$CASE_DIR/a"; REPLY=""; fi
}
# shellcheck disable=SC1090
. "$CASE_DIR/block.sh"
host="$HOST_NAME" ip_val="$IP_VAL" wiz="$WIZ" skip_dns="${SKIP_DNS:-0}" auto_host=0
exec 3< "$CASE_DIR/answers"
dns_check
echo "RESULT host=$host auto_host=$auto_host"
