#!/usr/bin/env bash
# Records a manual test session of AI-DNS 4 on Linux; see TESTING.md. Run as root.
set -u

repo="$(cd "$(dirname "$0")/../.." && pwd)"
cli="${1:-}"
if [ -z "$cli" ]; then
    for candidate in "$repo/target/release/ai-dns-cli" "$repo/target/debug/ai-dns-cli" "$(command -v ai-dns || true)"; do
        if [ -n "$candidate" ] && [ -x "$candidate" ]; then cli="$candidate"; break; fi
    done
fi
[ -n "$cli" ] && [ -x "$cli" ] || { echo "ai-dns-cli not found; build it or pass its path"; exit 1; }
[ "$(id -u)" -eq 0 ] || { echo "Run this script with sudo."; exit 1; }

session="$repo/tests/manual/sessions/$(date +%Y%m%d_%H%M%S)"
mkdir -p "$session"
journal="$session/journal.txt"
tools='winws|nfqws|tpws|goodbyedpi|ciadpi|byedpi|spoofdpi|zapret|openvpn|wireguard|amneziawg|v2ray|nekoray|hiddify|outline|happ|clash|sing-box|xray|warp|dnscrypt|adguard'

note() { echo "$(date '+%Y-%m-%d %H:%M:%S') $*" >> "$journal"; }
ask() { printf '\n  %s\n  > ' "$1" >&2; IFS= read -r answer || answer=""; printf '%s' "$answer"; }

snapshot() {
    {
        echo "== resolvectl"; resolvectl status 2>&1 || echo "not available"
        echo "== resolved drop-in"; cat /etc/systemd/resolved.conf.d/ai-dns.conf 2>&1
        echo "== resolv.conf"; ls -l /etc/resolv.conf; cat /etc/resolv.conf 2>&1
        echo "== browser policies"
        for dir in /etc/opt/chrome/policies/managed /etc/chromium/policies/managed /etc/opt/edge/policies/managed /etc/brave/policies/managed; do
            echo "-- $dir/ai-dns.json"; cat "$dir/ai-dns.json" 2>&1
        done
        echo "== hosts"; sha256sum /etc/hosts; grep -v '^\s*$' /etc/hosts | grep -v '^\s*#' ; grep '^# AIDNS' /etc/hosts
        echo "== /var/lib/ai-dns"; find /var/lib/ai-dns -printf '%P %s\n' 2>&1 | sort
        echo "== ledger"; cat /var/lib/ai-dns/ledger.json 2>&1
        echo "== settings"; cat /etc/ai-dns/settings.json 2>&1
        echo "== timer"; systemctl is-enabled ai-dns-check.timer 2>&1
        echo "== default routes"; ip route show default 2>&1; ip -6 route show default 2>&1
        echo "== tools"; ps -eo comm | grep -Ei "$tools" | sort -u
    } > "$1" 2>&1
}

note "Session started. $(uname -sr), $("$cli" --version), $cli"
note "Git: $(git -C "$repo" log -1 --format='%h %s' 2>/dev/null)"
snapshot "$session/00-initial.txt"
note "Tester: $(ask 'Опишите обстановку перед тестом (VPN, zapret, какая сеть):')"

labels=("enable" "status" "disable" "update" "enable --test-only" "enable --dry-run" "disable --dry-run" "disable --full")
step=0
while true; do
    printf '\n  AI-DNS: тестовая сессия\n  %s\n' "$session"
    for i in "${!labels[@]}"; do printf '  %d  %s\n' "$((i + 1))" "${labels[$i]}"; done
    printf '  N  Заметка\n  0  Завершить\n'
    choice="$(ask 'Выбор:')"
    case "$choice" in
        0) break ;;
        n|N) note "Tester: $(ask 'Заметка:')"; continue ;;
        [1-8]) ;;
        *) continue ;;
    esac
    label="${labels[$((choice - 1))]}"
    step=$((step + 1))
    folder="$session/$(printf '%02d' "$step")-${label// /}"
    mkdir -p "$folder/logs"
    snapshot "$folder/before.txt"
    note "Step $step started: $label"
    marker="$(mktemp)"
    started=$(date +%s)
    read -ra args <<< "$label"
    "$cli" --language ru "${args[@]}"
    code=$?
    find /var/lib/ai-dns/logs -name '*.log' -newer "$marker" -exec cp {} "$folder/logs/" \; 2>/dev/null
    rm -f "$marker"
    note "Step $step finished: exit code $code after $(( $(date +%s) - started )) s"
    snapshot "$folder/after.txt"
    diff -u "$folder/before.txt" "$folder/after.txt" > "$folder/diff.txt"
    [ -s "$folder/diff.txt" ] || echo "No differences." > "$folder/diff.txt"
    printf '\n  Код завершения %s. Различия: %s\n' "$code" "$folder/diff.txt"
    note "Tester: $(ask 'Что вы увидели? Открываются ли сервисы в браузере? (Enter: пропустить)')"
done

snapshot "$session/99-final.txt"
note "Session finished."
printf '\n  Сессия сохранена: %s\n' "$session"
