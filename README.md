<p align="center">
  <img src="site/assets/lantern.svg" alt="" width="96">
</p>

<h1 align="center">Lantern BBS</h1>

<p align="center">
  <em>A light left on for late-night callers.</em><br>
  <a href="https://blog.chrisbeaver.net/lantern/"><strong>Website &amp; documentation</strong></a>
  ·
  <a href="https://blog.chrisbeaver.net/lantern/install.html">Install</a>
  ·
  <a href="https://blog.chrisbeaver.net/lantern/roadmap.html">Roadmap</a>
  ·
  <a href="https://blog.chrisbeaver.net/lantern/doors.html">Doors</a>
  ·
  <a href="https://blog.chrisbeaver.net/lantern/import.html">Import</a>
</p>

<p align="center">
  <a href="https://github.com/chrisbeaver/lantern/actions/workflows/ci.yml"><img src="https://github.com/chrisbeaver/lantern/actions/workflows/ci.yml/badge.svg?branch=main" alt="CI"></a>
  <a href="https://github.com/chrisbeaver/lantern/actions/workflows/doors.yml"><img src="https://github.com/chrisbeaver/lantern/actions/workflows/doors.yml/badge.svg?branch=main" alt="Doors"></a>
  <a href="#license"><img src="https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue" alt="License: MIT OR Apache-2.0"></a>
  <img src="https://img.shields.io/badge/rust-1.100-orange?logo=rust" alt="Rust 1.100">
  <img src="https://img.shields.io/badge/platform-Linux-lightgrey?logo=linux&logoColor=white" alt="Platform: Linux">
</p>

Lantern is a multi-node bulletin board system for telnet and SSH, written in Rust. It is built
so that anyone who called a Searchlight BBS in the 1990s feels at home within ten seconds:
lightbar menus, a full-screen message editor, node-to-node chat, file libraries with Zmodem,
and classic DOS doors. It runs as an ordinary systemd service on a modern Linux box.

It is a clean-room reimplementation inspired by Searchlight BBS (Frank LaRosa, 1987–1999). It
recreates the experience, not the code: no original code, text or artwork ships with Lantern.

## Features

- **Telnet and SSH** on one board, with full telnet option negotiation (NAWS, TTYPE, ECHO, SGA, BINARY)
- **Lightbar menus defined as data** in TOML; every caller-facing string is in one editable table
- **Message areas and private mail**, new-message scans and a full-screen editor with quoting
- **File libraries** with search, plus Xmodem and Zmodem transfers through `lrzsz`
- **Doors in one command**: `sudo -u lantern lantern-server door install lord` downloads, sets up and
  tests a door game. Browse a catalog of about 300 classic doors, or add any door from a
  .zip or URL. Native Linux versions are preferred; DOS doors run under DOSEMU2.
- **Multi-node**: who's online, paging and split-screen chat
- **Bring your old board**: `lantern-server import searchlight` carries an original Searchlight
  4.5 or 5.1 board's users, message areas, messages and mail over, colour codes and all
- **Sysop console**: a local terminal UI to watch nodes, chat, kick and edit users
- **Runs like a modern service**: unprivileged user, FHS paths, journald logging, SQLite and argon2

## Quick start

```bash
git clone https://github.com/chrisbeaver/lantern.git
cd lantern
cargo run -p lantern-server -- --config ./dev/lantern.toml

# in another terminal
syncterm telnet://localhost:2323     # or: ssh -p 2222 new@localhost
```

To install it as a service, run `sudo packaging/install.sh`. The
[install guide](https://blog.chrisbeaver.net/lantern/install.html) covers the details.

Then add some door games:

```bash
lantern-server door browse                     # the catalog: search it, filter by --linux
sudo -u lantern lantern-server door install lord          # Legend of the Red Dragon, set up and tested
sudo -u lantern lantern-server door add ~/Downloads/mygame.zip   # any door you have, from a file or URL
```

The [doors guide](https://blog.chrisbeaver.net/lantern/doors.html) covers every way to add one.

## Status

Phases 0–4 are done: reference captures, login, new-user registration and menus, messages and
files, multi-node chat with the sysop console and systemd packaging, and Zmodem transfers with
native and DOS doors (LORD and Trade Wars 2002 run end to end, two nodes at once). Phase 5 is in
progress: importing an original Searchlight board works; QWK and FidoNet are next. See the
[roadmap](https://blog.chrisbeaver.net/lantern/roadmap.html).

## Contributing

`make check` runs `cargo fmt`, `clippy -D warnings` and the full test suite. Read the
[design and architecture notes](https://blog.chrisbeaver.net/lantern/design.html) before
building a screen.

The website lives in `site/`. To build and preview it locally:

```bash
uv run --no-project --with-requirements site/requirements.txt python3 site/build.py
python3 -m http.server -d _site 8123
```

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in
this project by you, as defined in the Apache-2.0 license, shall be dual-licensed as above,
without any additional terms or conditions.
