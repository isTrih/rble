#!/usr/bin/env bash
# Ubuntu 24.04, systemd. Never start a network service during installation.
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ $EUID != 0 ]]; then echo "Run with sudo after building." >&2; exit 1; fi
test -x build/rble-server
install -Dm644 ops/rble.sysusers /etc/sysusers.d/rble.conf
systemd-sysusers /etc/sysusers.d/rble.conf
install -d -m 0750 -o root -g rble /etc/rble
install -d -m 0750 -o rble -g rble /var/lib/rble
if [[ ! -e /etc/rble/rble.ini ]]; then
  install -o root -g rble -m 0640 ops/rble.ini /etc/rble/rble.ini
fi
install -Dm755 build/rble-server /usr/local/bin/rble-server
install -Dm644 LICENSE /usr/local/share/doc/rble/LICENSE
install -Dm644 ops/rble.service /etc/systemd/system/rble.service
systemctl daemon-reload
echo 'Review /etc/rble/rble.ini, then run sudo systemctl enable --now rble.'
