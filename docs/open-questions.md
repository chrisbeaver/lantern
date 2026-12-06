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
it does not appear to answer calls. Usable for local screenshots only.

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

### New-user registration hangs
At the New User Menu, `R` does nothing visible on this install; answering Yes to "Name not
on file. Do you want to register as a new user?" does the same. In both cases the program
keeps reading keys (Enter moves the cursor) but draws nothing. This happens although Allow New Users = Yes
and only SYSOP + GUEST exist (Info says the demo allows one more account). The full new-user
application (every prompt in order) is therefore not captured. The prompt wording and order
are in the language file / manual (Name, Location, System Type, Phone, Password, retype,
ANSI terminal type 1–3). Theory: the registration form is drawn only to the remote side, or is blocked by the demo. To try: the 4.5 demo, or a working remote session.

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
Not observed (registration hangs on the demo). Lantern uses the options-editor form style
for it. Field order follows the language file: name, location, system type, phone,
password, password again, terminal type.

## Phase 5

### The flag byte at the start of message lines (resolved)
It is a per-line compression flag: bit 2 = space bit, bit 4 = fragment table, no flag =
literal line. Checked on every line of both demo boards; see `docs/sl-formats.md`.

### Searchlight password hashes
`USER.SL2` keeps a 3-byte hash of each password, so imported users can't sign in with
their old password unless the hash function is recovered from the program.
