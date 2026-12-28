#!/bin/sh
set -eu

here=$(cd "$(dirname "$0")" && pwd)
name=agent-desktop-guest
label=com.agent-desktop.guest
source_app=$here/$name.app
app=$HOME/Applications/$name.app
agent=$app/Contents/MacOS/$name
plist=$HOME/Library/LaunchAgents/$label.plist
domain=gui/$(id -u)
lsregister=/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister

if [ ! -f "$source_app/Contents/MacOS/$name" ]; then
  echo "$name.app is not in this folder, so run agent-desktop sandbox start on the host again." >&2
  exit 1
fi

loaded() {
  launchctl print "$domain/$label" >/dev/null 2>&1
}

mkdir -p "$HOME/Applications" "$HOME/Library/LaunchAgents" "$HOME/Library/Logs"
if cmp -s "$source_app/Contents/MacOS/$name" "$agent"; then
  echo "The guest agent at $app is already current."
else
  if loaded; then
    launchctl bootout "$domain/$label" >/dev/null 2>&1 || true
    tries=0
    while loaded && [ "$tries" -lt 50 ]; do
      sleep 0.1
      tries=$((tries + 1))
    done
  fi
  rm -rf "$app"
  cp -R "$source_app" "$app"
  "$lsregister" -f "$app" >/dev/null 2>&1 || true
  tccutil reset Accessibility "$label" >/dev/null 2>&1 || true
  tccutil reset ScreenCapture "$label" >/dev/null 2>&1 || true
  echo "Installed the guest agent at $app."
fi

cat > "$plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>$label</string>
  <key>ProgramArguments</key>
  <array>
    <string>$agent</string>
  </array>
  <key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  <true/>
  <key>LimitLoadToSessionType</key>
  <string>Aqua</string>
  <key>StandardErrorPath</key>
  <string>$HOME/Library/Logs/$name.log</string>
</dict>
</plist>
PLIST

if loaded; then
  if ! launchctl kickstart -k "$domain/$label"; then
    echo "The guest agent could not be started. Log in to the desktop, open Terminal there, and run this script again." >&2
    exit 1
  fi
else
  if ! launchctl bootstrap "$domain" "$plist"; then
    echo "The guest agent could not be started. Log in to the desktop, open Terminal there, and run this script again." >&2
    exit 1
  fi
fi

sleep 2
if ! launchctl print "$domain/$label" 2>/dev/null | grep -q 'state = running'; then
  echo "The guest agent did not stay running. Another process may hold its port; see $HOME/Library/Logs/$name.log." >&2
  exit 1
fi

# The key comes from this account's own private directory, never from the agent's port: another account in the
# guest can hold that port, and approving its key here would hand it every command the host sends.
if ! guest_key=$("$agent" --print-key); then
  echo "The guest agent key for this account could not be read." >&2
  exit 1
fi
if [ -z "$guest_key" ]; then
  echo "The guest agent printed no key." >&2
  exit 1
fi
case $guest_key in
  *[!0-9a-f]*)
    echo "The guest agent printed a key that is not lowercase hex: $guest_key" >&2
    exit 1
    ;;
esac
if [ "${#guest_key}" -ne 64 ]; then
  echo "The guest agent printed a key that is not 64 characters: $guest_key" >&2
  exit 1
fi

echo
echo "This account's guest agent key is:"
echo "    $guest_key"
echo
echo "Approve it on the host, in the terminal you run agent-desktop from:"
echo "    agent-desktop sandbox start <name> --set agent_key=$guest_key"
echo
echo "Use the sandbox name in place of <name>. Until the host approves this key, no command reaches the guest."
echo "The key belongs to the account that ran this script. If that is not the account the sandbox should use, stop"
echo "the sandbox and run this script again while the intended account is logged in."

echo "One more step in the guest: when macOS asks, open System Settings > Privacy & Security > Accessibility and switch on $name."
echo "For screenshots, switch it on under Screen & System Audio Recording too."
if ! defaults read /Library/Preferences/com.apple.loginwindow autoLoginUser >/dev/null 2>&1; then
  echo "Automatic login is off. Turn it on in System Settings > Users & Groups, or the sandbox cannot reach its desktop when it starts without a window."
fi
