# Install & configure

Lantern runs on Linux (Debian and Ubuntu, x86_64 and arm64, are the reference targets) as an
unprivileged `lantern` user under systemd. It never needs root to run: only the installer does.

## Try it from the source tree

You need a stable Rust toolchain (the repo pins the version in `rust-toolchain.toml`) and,
for file transfers, `lrzsz`.

```bash
git clone https://github.com/chrisbeaver/lantern.git
cd lantern
cargo run -p lantern-server -- --config ./dev/lantern.toml
```

`dev/lantern.toml` keeps everything under `./dev/data/`, so a local run never touches
`/var/lib/lantern`. Then call the board from another terminal:

```bash
syncterm telnet://localhost:2323      # best: full ANSI colour and CP437 line drawing
telnet localhost 2323                 # quick sanity check
ssh -p 2222 new@localhost             # SSH callers get the same screens
```

SSH users named in `ssh.anonymous_users` (by default `new`, `bbs` and `guest`) skip the
SSH password and land at the board's own login prompt, which is how new callers sign up.
Everyone else, `SYSOP` included, signs in over SSH with their board name and password.

Lantern makes its SSH host keys on first start: Ed25519, and RSA for BBS terminals that can't
use Ed25519. They live in the data directory; keep them when you move the board to another
machine, or callers will be warned that the host key changed.

### Checks before a commit

```bash
make check        # cargo fmt --check, clippy -D warnings, cargo test --workspace
```

The integration tests open real TCP connections to a spawned server, so they cover
sign-up, messaging across nodes, chat, the sysop console, transfers and doors end to end.

## Install as a service

From the source tree:

```bash
sudo packaging/install.sh              # build, install, enable and start
sudo packaging/install.sh --uninstall  # stop and remove (keeps config and data)
```

The script builds as you (not root), creates the `lantern` system user, installs the
binaries and assets, writes `/etc/lantern/lantern.toml` if there isn't one yet, and
enables `lantern.service`. Re-running it upgrades in place and never overwrites your config.

| What | Where |
|------|-------|
| Binaries | `/usr/local/bin/lantern-server`, `/usr/local/bin/lantern-sysop` |
| Screens, menus, strings | `/usr/local/share/lantern/` |
| Config | `/etc/lantern/lantern.toml`, door configs in `/etc/lantern/doors/` |
| Data (SQLite, uploads, doors) | `/var/lib/lantern/` |
| Per-node scratch, sysop socket | `/run/lantern/` |
| Logs | journald: `journalctl -u lantern -f` |

After the first install, create the sysop account and open the console:

```bash
sudo -u lantern lantern-server --config /etc/lantern/lantern.toml adduser SYSOP --sysop
lantern-sysop     # watch nodes, chat, page, kick, edit users
```

The installer adds you to the `lantern` group so you can reach the sysop socket; log out and
back in once for that to take effect.

### Add some doors

Door games install with one command each, run as the `lantern` user. Lantern downloads
the game, sets it up, adds it to the doors menu and checks it works:

```bash
lantern-server door browse                 # about 300 classic doors; try --linux or a search word
sudo -u lantern lantern-server door install lord      # Legend of the Red Dragon
sudo -u lantern lantern-server door install tw2002    # Trade Wars 2002
sudo -u lantern lantern-server door add mygame.zip    # any door you have, from a file or URL
sudo systemctl restart lantern             # pick up the new doors
```

See [Doors](doors.html) for every way to add one.

### Coming from Searchlight

If you're moving an original Searchlight board (4.5 or 5.1) over, import its users, message
areas and mail, then give each imported caller a new password (Searchlight's password hashes
can't be carried over):

```bash
sudo -u lantern lantern-server import searchlight /srv/oldbbs/SLBBS --dry-run   # look first
sudo -u lantern lantern-server import searchlight /srv/oldbbs/SLBBS
echo 'new-password' | sudo -u lantern lantern-server passwd "JANE CALLER"
```

The import prints a `[[message_area]]` entry for each new area to add to `lantern.toml`.
See [Import a Searchlight board](import.html) for what carries over.

### Ports 23 and 22

Lantern listens on 2323 (telnet) and 2222 (SSH) by default. To answer on the classic ports,
change `telnet.listen` / `ssh.listen`, then run `sudo systemctl edit lantern` and add:

```ini
[Service]
AmbientCapabilities=CAP_NET_BIND_SERVICE
CapabilityBoundingSet=CAP_NET_BIND_SERVICE
```

Restart with `sudo systemctl restart lantern`. The server still runs as `lantern`, never as
root, and upgrades keep this setting. If the machine's own SSH server is on port 22, move one
of them first.

### Behind nginx

nginx can answer on ports 23 and 22 for Lantern, which then needs no extra privileges and
listens only on this machine. Telnet and SSH aren't HTTP, so this uses nginx's stream module,
and callers are routed by port rather than by host name.

```bash
sudo apt install libnginx-mod-stream
sudo install -D -m 0644 packaging/nginx-stream.conf /etc/nginx/streams-enabled/lantern.conf
```

Add this to the end of `/etc/nginx/nginx.conf`, outside the `http` block:

```nginx
stream {
    include /etc/nginx/streams-enabled/*.conf;
}
```

In `/etc/lantern/lantern.toml`, move Lantern to the ports nginx forwards to and turn on
`proxy_protocol`, so the log shows callers' own addresses instead of nginx's:

```toml
[telnet]
listen = "127.0.0.1:12323"
proxy_protocol = true

[ssh]
listen = "127.0.0.1:12222"
proxy_protocol = true
```

If the machine's own SSH server is on port 22, move one of them first. Then apply both:

```bash
sudo systemctl restart lantern
sudo nginx -t && sudo systemctl reload nginx
```

## Runtime dependencies

```bash
sudo apt install lrzsz      # Xmodem and Zmodem transfers (sz / rz)
sudo apt install curl unzip # door installs (the install script adds these)
```

DOS doors need DOSEMU2 (on Ubuntu, from the dosemu2 PPA: `dosemu2`, `fdpp`, `comcom64`).
See [Doors](doors.html) for the full setup.

## Customising the board

- **Menus are data.** Layout, hotkeys, help text and access levels live in
  `assets/menus/*.toml`; the server implements the commands they name.
- **Every word is yours.** All caller-facing text lives in `assets/strings.toml`, with
  colour markup such as `{heading}` and `{input}`. Point `paths.strings` at your own copy to
  reword the board without touching code.
- **Screens** are CP437 `.ans` files in `assets/screens/`; draw your own welcome screen.

## The configuration file

This is the example `lantern.toml` the installer puts in `/etc/lantern/`, straight from
`packaging/lantern.toml`:

```toml
{{include packaging/lantern.toml}}
```
