#!/bin/bash
# Deploys the Worker, and sends the secrets from the environment. Run `worker-build --release` first.
set -euo pipefail
cd "$(dirname "$0")"
secrets=$(jq --null-input --exit-status '
  $ENV | {APP_CLIENT_SECRET, APP_PRIVATE_KEY, APP_WEBHOOK_SECRET, SESSION_SECRET, ALLOWED_ACCOUNTS}
  | if all(. != null and . != "") then . else error("Set all five secrets first") end')
pnpm exec wrangler deploy
pnpm exec wrangler secret bulk <<< "$secrets"
