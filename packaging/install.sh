#!/usr/bin/env bash
# Install Lantern BBS as a systemd service. Run from the source tree as root (sudo).
#
#   sudo packaging/install.sh            # build (if needed), install, enable, start
#   sudo packaging/install.sh --uninstall  # stop and remove (keeps /etc/lantern and data)
#
# Layout: binaries in /usr/local/bin, assets in /usr/local/share/lantern, config in
# /etc/lantern, data in /var/lib/lantern, runtime in /run/lantern. The service runs as the
# unprivileged system user "lantern". Re-running upgrades in place and never overwrites
# an existing /etc/lantern/lantern.toml.
set -euo pipefail

cd "$(dirname "$0")/.."
BIN_DIR=/usr/local/bin
SHARE_DIR=/usr/local/share/lantern
CONF_DIR=/etc/lantern
UNIT=/etc/systemd/system/lantern.service

if [[ $EUID -ne 0 ]]; then
  echo "run as root: sudo $0 $*" >&2
  exit 1
fi

if [[ ${1:-} == --uninstall ]]; then
  systemctl disable --now lantern.service 2>/dev/null || true
  rm -f "$UNIT" "$BIN_DIR/lantern-server" "$BIN_DIR/lantern-sysop"
  rm -rf "$SHARE_DIR"
  systemctl daemon-reload
  echo "Removed Lantern. Config ($CONF_DIR) and data (/var/lib/lantern) were kept."
  exit 0
fi

# Build as the invoking user, not root. Always run it: cargo only rebuilds what changed,
# and skipping it would reinstall stale binaries on an upgrade.
if [[ -n ${SUDO_USER:-} ]]; then
  sudo -u "$SUDO_USER" -- bash -lc "cd '$PWD' && cargo build --release -p lantern-server -p lantern-sysop"
else
  cargo build --release -p lantern-server -p lantern-sysop
fi

# File transfers (Xmodem/Zmodem) run lrzsz's sz and rz.
if ! command -v sz >/dev/null || ! command -v rz >/dev/null; then
  if command -v apt-get >/dev/null; then
    apt-get install -y lrzsz
  else
    echo "warning: install lrzsz (sz/rz) or file transfers won't work" >&2
  fi
fi

# Door installs (lantern-server door install/add) download with curl and unpack with unzip.
for tool in curl unzip; do
  if ! command -v "$tool" >/dev/null; then
    if command -v apt-get >/dev/null; then
      apt-get install -y "$tool"
    else
      echo "warning: install $tool or door installs won't work" >&2
    fi
  fi
done

if ! getent group lantern >/dev/null; then
  groupadd --system lantern
fi
if ! getent passwd lantern >/dev/null; then
  useradd --system --gid lantern --home-dir /var/lib/lantern --no-create-home \
    --shell /usr/sbin/nologin --comment "Lantern BBS" lantern
fi

install -m 0755 target/release/lantern-server "$BIN_DIR/lantern-server"
install -m 0755 target/release/lantern-sysop "$BIN_DIR/lantern-sysop"
rm -rf "$SHARE_DIR"
mkdir -p "$SHARE_DIR"
cp -r assets/. "$SHARE_DIR/"
chmod -R a+rX "$SHARE_DIR"

install -d -m 0750 -o root -g lantern "$CONF_DIR"
if [[ ! -e $CONF_DIR/lantern.toml ]]; then
  install -m 0640 -o root -g lantern packaging/lantern.toml "$CONF_DIR/lantern.toml"
  echo "Wrote $CONF_DIR/lantern.toml - edit the board name and areas."
fi

# Door configs (docs/doors.md) and the doors' own files.
# Owned by lantern so `sudo -u lantern lantern-server door install ...` can add doors.
install -d -m 0750 -o lantern -g lantern "$CONF_DIR/doors"
install -d -m 0750 -o lantern -g lantern /var/lib/lantern/doors

# Directory for the example config's UPLOADS library.
install -d -m 0750 -o lantern -g lantern /var/lib/lantern /var/lib/lantern/files /var/lib/lantern/files/uploads

install -m 0644 packaging/lantern.service "$UNIT"
systemctl daemon-reload
systemctl enable lantern.service
systemctl restart lantern.service

# Let the person who ran sudo use the sysop console.
if [[ -n ${SUDO_USER:-} ]] && ! id -nG "$SUDO_USER" | tr ' ' '\n' | grep -qx lantern; then
  usermod -a -G lantern "$SUDO_USER"
  echo "Added $SUDO_USER to group lantern (log out and back in to use lantern-sysop)."
fi

cat <<MSG

Lantern is running:   systemctl status lantern
Logs:                 journalctl -u lantern -f
Create the sysop:     sudo -u lantern lantern-server --config $CONF_DIR/lantern.toml adduser SYSOP --sysop
Sysop console:        lantern-sysop
Add door games:       lantern-server door browse   /   sudo -u lantern lantern-server door install lord
Callers:              telnet <host> 2323   /   ssh -p 2222 new@<host>
MSG
