#!/usr/bin/env bash
# Neither the assistant core nor the llama.cpp helper may open network connections (ADR-009).
set -euo pipefail
cd "$(dirname "$0")/.."
FORBIDDEN='^(reqwest|hyper|hyper-util|ureq|curl|isahc|surf|attohttpc|tokio|async-std|mio|socket2|native-tls|rustls|openssl|h2|tungstenite|websocket|winhttp)$'
check_tree() {
  local label="$1"; shift
  local tree bad
  tree=$(cargo tree "$@" --prefix none --edges normal 2>/dev/null | awk '{print $1}' | sort -u)
  bad=$(echo "$tree" | grep -E "$FORBIDDEN" || true)
  if [ -n "$bad" ]; then echo "check-assistant-deps: network crates in $label: $bad"; exit 1; fi
}
check_tree "sprk-assistant" -p sprk-assistant
check_tree "sprk-assistant-llama" --manifest-path crates/sprk-assistant-llama/Cargo.toml
echo "check-assistant-deps: ok"
