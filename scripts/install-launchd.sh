#!/bin/bash
# Installs or updates mergefloor as a launchd agent on macOS. It starts at login and restarts after a crash.
set -euo pipefail
label=com.mergefloor.dashboard
root=$(cd "$(dirname "$0")/.." && pwd)
port=${PORT:-4870}
plist=$HOME/Library/LaunchAgents/$label.plist
log=$HOME/Library/Logs/mergefloor.log
domain=gui/$(id -u)

export PATH=/opt/homebrew/bin:/usr/local/bin:$PATH
node=$(command -v node)
gh auth token >/dev/null || { echo "Run 'gh auth login' first." >&2; exit 1; }

# Install first. If this fails, the running service stays up.
cd "$root"
pnpm install --frozen-lockfile --prod

# The app was named repo-pace before version 0.10.0. Stop the old agent and take its data.
old=io.github.tupe12334.repo-pace
share=$HOME/.local/share
if [ -f "$HOME/Library/LaunchAgents/$old.plist" ]; then
  launchctl bootout "$domain/$old" 2>/dev/null || true
  for _ in $(seq 20); do launchctl print "$domain/$old" >/dev/null 2>&1 || break; sleep 0.5; done
  rm "$HOME/Library/LaunchAgents/$old.plist"
fi
# Move the database last, so a second run tries again after a failed move. The WAL files go first.
if [ -f "$share/repo-pace/repo-pace.db" ] && [ ! -e "$share/mergefloor/mergefloor.db" ]; then
  mkdir -p "$share/mergefloor"
  for suffix in -wal -shm ""; do
    [ -e "$share/repo-pace/repo-pace.db$suffix" ] && mv "$share/repo-pace/repo-pace.db$suffix" "$share/mergefloor/mergefloor.db$suffix"
  done
fi

launchctl bootout "$domain/$label" 2>/dev/null || true
for _ in $(seq 20); do launchctl print "$domain/$label" >/dev/null 2>&1 || break; sleep 0.5; done
if lsof -nP -iTCP:"$port" -sTCP:LISTEN; then echo "Port $port is in use." >&2; exit 1; fi

cat > "$plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>Label</key><string>$label</string>
  <key>ProgramArguments</key><array>
    <string>$node</string>
    <string>--disable-warning=ExperimentalWarning</string>
    <string>$root/src/server.ts</string>
  </array>
  <key>WorkingDirectory</key><string>$root</string>
  <key>EnvironmentVariables</key><dict>
    <key>PATH</key><string>/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin</string>
    <key>PORT</key><string>$port</string>
  </dict>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><true/>
  <key>ThrottleInterval</key><integer>10</integer>
  <key>StandardOutPath</key><string>$log</string>
  <key>StandardErrorPath</key><string>$log</string>
</dict></plist>
PLIST
launchctl bootstrap "$domain" "$plist"

for _ in $(seq 30); do
  if curl -fsS "http://localhost:$port/api/dashboard" >/dev/null 2>&1; then echo "Running: http://localhost:$port"; exit 0; fi
  sleep 1
done
echo "The server did not answer. Read $log" >&2
exit 1
