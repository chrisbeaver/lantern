# Importing a Searchlight board

Lantern can take over an original Searchlight BBS (versions 4.5 and 5.1 have been
checked): its users, message areas and messages, including private mail. Point it at
the board's directory, the one that holds `USER.SL2` and `SUBBOARD.SL2`:

```bash
# See what's there first (changes nothing)
sudo -u lantern lantern-server import searchlight /srv/oldbbs/SLBBS --dry-run

# Import
sudo -u lantern lantern-server import searchlight /srv/oldbbs/SLBBS
```

File names are matched regardless of case, and subboard paths recorded on the old system
(`C:\SLBBS\SUBS\`) are found under the directory you give.

## After the import

**Message areas.** Lantern's areas are listed in the config file, so the import prints a
`[[message_area]]` entry for each new area. Add them to `/etc/lantern/lantern.toml` and
restart Lantern; until then the imported areas are kept but hidden. Each area keeps its
Searchlight access level for both reading and posting; adjust as you like. Searchlight's
`BULLETIN` area usually has access 254 (it was read through the Bulletins command), so
only callers with level 254 or more will see it until you lower it.

**Passwords.** Searchlight stored only a 3-byte hash of each password, and its hash
function isn't known, so imported users can't sign in with their old password. Their
accounts are locked (signing in says to ask the sysop) until you set a password:

```bash
echo 'new-password' | sudo -u lantern lantern-server passwd "JANE CALLER"
```

The old hash is kept with the account in case it can be checked in a later version.

**What carries over.** Users: name, location, system type, phone, access levels, daily
time limit, help level, screen length, first and last call, number of calls. Messages:
sender, recipient, subject, date (read as this machine's local time), times read, and
the text, with Searchlight's embedded colour codes (`\LR` ... `\NO`) kept; Lantern's
message reader shows them in colour. Mail goes to Lantern's mailbox. Not carried over:
aliases, reply threading, file areas, QWK and netmail settings.

**Running it again** is safe: users already on file (by name, any case) and messages
already in an area (same sender, subject and time) are skipped. New messages are
numbered after the ones already in the area.

The file formats are described in [sl-formats.md](sl-formats.md).
