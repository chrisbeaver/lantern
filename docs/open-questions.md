# Open questions

Things the reference install could not show us, or that we have not resolved yet.
Add an entry instead of guessing.

## Phase 0

### Remote session goes silent after the connect banner (blocker, cause unknown)
After a call connects, Searchlight 5.1ß sends the connect banner (and sometimes the ANSI/RIP
probes), then stops sending to the line. The local console carries on normally, and local
keyboard input works.

Reproduced with every combination tried:
- emulators: DOSBox-X 2024.03.01 and classic DOSBox 0.74-3
- line: softmodem (RING/ATA/CONNECT) and nullmodem
- drivers: Searchlight's built-in UART driver and the BNU 1.70 FOSSIL driver
- settings: locked 19200/57600, flow control on/off, output buffering 32/0, EMS on/off,
  `&D0`/`&D2`, CPU core/type/cycles

Ruled out:
- Emulator serial output in general. Classic DOSBox delivers all 3240 bytes of a 60-line
  `ECHO ... > COM1` test when the client is connected before the writes start.
  (An earlier note blamed DOSBox-X based on this test. That was wrong: that test started
  writing before the client connected, so its data loss proved nothing.)
- A slow-baud trickle. Nothing more arrives over 2 minutes.

Not yet ruled out: Searchlight deciding the session is local-only (demo restriction, or a
carrier/CTS reading at a check point), or a status-line/flag setting.

Side findings to keep:
- The DOSBox modem ignores `&C1`, so DCD never drops and hangups aren't noticed.
- With BNU, External Port Number must be 1.

### 4.5 demo is local-only
`demo450.zip` installs a RIP-graphics local showcase (auto-login as SYSOP on the console);
it does not appear to answer calls. Usable for local screenshots only. After Goodbye →
Reset it reaches the waiting-for-call screen, and ENTER gives a normal local login (name
prompt, NEW, GUEST). Set "Local RIP for Local Logins" = No in CONFIG for ANSI.

### Captures come from the local console
Because of the remote-session problem, reference screens are captured from the sysop
console (`tools/capture/local.py` decodes screenshots into .ans). This is what a colour-ANSI
caller sees, except:
- Row 25 is the sysop status line; captures keep rows 1–24 (`local-*` keep all 25).
- Transfers: locally, Download/Upload open "Local Download/Upload" boxes. What a remote
  caller sees ("Ready to send via Zmodem…", block counts) is known only from the language
  file wording, not observed.
- We cannot observe the exact escape sequences Searchlight sends (cursor-movement style,
  whether it clears with ESC[2J, line-by-line redraws). The decoded .ans files describe the
  final screen, not the byte stream.

### New-user registration on the 5.1 demo (resolved: use the 4.5 demo)
On the 5.1 demo, `R` at the New User Menu (and Yes to "Name not on file. Do you want to
register as a new user?") never registers anyone. This is the demo build, not our setup.
In LOGIN.EXE (file offset ~0x715E) the Register choice checks a demo flag. A registered
copy calls the registration routine. The demo copy only calls the "maximum number of new
user entries for this DEMO version" message, when the user file holds 3 or more records
(it always does: USER.SL2 is preallocated to 16), and then returns. The message goes
through a plain Pascal `Write`, which doesn't reach the local console, so locally nothing
seems to happen. Ruled out along the way: DOSBox 0.74 vs DOSBox-X with SHARE, a hidden
black-on-black form, and the USER.SL2 header counts (patched on a scratch copy: no
change). We did not patch the binary or use an activation code.

The **4.5 demo** (`vendor/searchlight/4.5`, `SLDEMO\LOGIN.EXE`) refuses only once the user
file reaches 22 records, so registration works. With CONFIG → RIP General Setup → "Local
RIP for Local Logins" = No it runs in ANSI locally. The full flow (form, retype, errors,
terminal selection, first logon) was captured there as `newuser45-*`. The setup is in
`docs/reference/setup.md`; the flow is in `behavior.md` §5a. 4.5 and 5.1 share the strings
and the new-user menu layout, so we treat 4.5 as the reference for this screen.

### Node-to-node chat and paging another node
Needs a second node running at the same time (the demo allows 2). Not attempted yet: it
needs two DOSBox instances sharing `C:\SLBBS` with SHARE loaded, each with its own node
number. Captured so far: paging the sysop and the sysop↔caller split-screen chat.

### Door launch / return (resolved locally)
Captured with our own TESTDOOR.COM added via CONFIG → Menu Editor. A .BAT door does not work
under DOSBox 0.74: its built-in shell starts interactively instead of running the batch.

## Phase 1

### What a remote caller saw between connect and the welcome screen
Only the console side was observable. The language file has "ANSI Auto-Detected. (Press D
to disable ANSI or Enter for RIP)." and "Do you have a Color Screen (Yes/No/Disable)?",
so a detected caller was probably asked about colour. Lantern detects with `ESC[6n` and
goes straight to colour; revisit if a remote session can be captured.

### The new-user application form
Now observed on the 4.5 demo (see "New-user registration on the 5.1 demo" above). Lantern's
form (`session/register.rs`) differs from it as follows. These are open, not yet changed:
- Searchlight's form has only Real Name, [Alias, if alias prompting is on], Location, System
  Type, Phone No., Password (`<not shown>`). Lantern has the same order but no alias.
- Searchlight asks for the password again *after* the form, on a `>` line under it, not as
  a form field. A wrong retype offers retry (blank Enter quits to the re-enter question).
- Terminal type is a separate cleared page (1 Generic / 2 ProComm / 3 Full,
  `Enter Terminal Type [1-3]:`) after validation, not a form field.
- Every validation error prints under the form, followed by a `re-enter your registration
  information? Yes/No` lightbar. Yes keeps the typed values; No → New User Menu.
- Real Name and Alias are upper-cased while typing.
- After saving: a "registration information has been saved, use Options to change it"
  notice and `Press [ENTER]:`, then the normal logon sequence as the new user.
