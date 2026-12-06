# Searchlight data file formats

What `lantern-import` needs to read a Searchlight BBS (versions 4.5 and 5.1 checked) into
Lantern. Worked out from the Searchlight Programmer's Library reference (SLTPU 7.0c,
written for Searchlight 3.5; it documents record layouts but not tree, index or text
compression details) and by reading the demo boards in `vendor/searchlight/`. Where this
file and SLTPU disagree, this file describes what 4.5/5.1 actually write.

All integers are little-endian. Strings are Turbo Pascal `string[N]`: one length byte,
then N bytes of room (CP437); only the first `length` bytes count. Dates are 3 bytes,
`year - 1900, month, day` (so 2026 is 126); times are 2 bytes, `hour, minute`.

## Record files (`*.SL2`, `SUBS/*.HDR`, `SUBS/*.MSG`)

Every record file starts with the same 12 bytes:

| Offset | Size | Field |
|---|---|---|
| 0 | 2 | `0x000A` (format marker) |
| 2 | 2 | record size in bytes |
| 4 | 4 | offset of record 1 |
| 8 | 4 | entry count (not reliable for counting live records; scan instead) |

Records follow at `offset + (n - 1) * size`, numbered from 1 as Searchlight's own
pointers count them. The file-type header (SLTPU's `*Header` records: tree root, pads)
sits between byte 12 and the first record. The offset skips anything else before the
records too: in a `.HDR` file it is 8332 (140 + 32 × 256), stepping over the message
index. An importer can ignore the trees and linked lists and scan every record,
keeping the live ones.

SLTPU (3.5) shows the header starting with the tree root; 4.5/5.1 put this 12-byte
prefix first. Values seen:

| File | Record size | Offset |
|---|---|---|
| `USER.SL2` | 256 | 140 |
| `SUBBOARD.SL2` | 160 | 141 |
| `SUBS/*.HDR` | 256 | 8332 |
| `SUBS/*.MSG` | 256 | 140 |

Tree/list records start with a 17-byte leaf: `status` (255 = deleted), then four `i32`
pointers (left, right, previous, next). Treat any status but 255 as live: user and
message records use 0, but live `SUBBOARD.SL2` records also carry 19 or 192 there
(the 4.5 demo's MAIL, BULLETIN, USER and SETUP). Deleted records are chained into a
free list through the first pointer.

## Users: `USER.SL2`

256-byte records after a 140-byte header. Fields used by the importer, at offsets
within the record:

| Offset | Type | Field |
|---|---|---|
| 0 | leaf (17) | `status` 0 = live |
| 17 | string[25] | real name (the login name) |
| 43 | string[25] | alias |
| 69 | 3 bytes | password: a 3-byte hash, not the password (see below) |
| 72 | i16 | checksum of the name: the sum of its bytes (SYSOP = 414) |
| 74 | date | first call |
| 77 | date | last call |
| 80 | time | time of last call |
| 82 | i32 | number of calls |
| 86 | string[20] | location |
| 107 | string[15] | system type |
| 123 | string[12] | phone number |
| 199 | u8 | screen length (0 = continuous) |
| 200 | u8 | help level: 0 expert, 1 intermediate, 2 novice |
| 201 | u8 | ANSI mode: 0 generic, 1 Procomm, 2 standard |
| 202 | 4 bytes | access attributes A-X (a Pascal set) |
| 206 | i16 | message system access level |
| 208 | i16 | file system access level |
| 210 | u8 | download:upload ratio |
| 211 | i16 | daily time limit, minutes |
| 213 | i16 | per-session time limit |
| 215 | date | access expiry date |

Checked against the 5.1 reference board: SYSOP has levels 255/255 and 1440 minutes,
GUEST 0/0 and 30 minutes, both screen length 24. Between location and the access
fields come preferences, mail prompt flags, last mail date, netmail address, internal
protocol, last subboard (`string[8]`), file protocol and mail logging, in SLTPU's
`UserType` order; after them, transfer counters and QWK settings.

### Passwords

The 3-byte value is not the password and the hash function is unknown, so imported
users can't sign in with their old password. Known pairs (reference installs):
`REFPASS` → `52 1C A6`, `TESTPASS` → `A4 2C A7`. The third byte matches length + 0x9F
in both, which may be a coincidence. The first two bytes are not any CRC-16 (every
polynomial, init 0 or FFFF, either bit order, either byte order and final XOR 0 or
FFFF was tried against both pairs). Generating more pairs needs the BBS's own
Options → Info screen; `CONFIG.EXE` has no password editor. Lantern keeps the old hash
with the imported user so this can be revisited.

## Subboards: `SUBBOARD.SL2`

160-byte records. After the leaf: `string[8]` name (also the file name of the
subboard's `.HDR`/`.MSG`/`.MBR`), `string[40]` DOS path to those files (e.g.
`\SLDEMO\SUBS\`; resolve it against the board's own directory, case-insensitively),
`string[40]` description, `i16` access level, then attribute sets and flags. `MAIL` is
private mail. Paths may carry a drive (`C:\SLBBS\SUBS\`) and name the board's
original location; resolve them by trying the path's trailing components under the
board directory.

## Messages: `SUBS/<name>.HDR` and `SUBS/<name>.MSG`

**`.HDR`**: 140-byte header: the 12-byte prefix, then the subboard record (128 bytes:
access, attributes, `string[40]` name, sub-sysop, limits, then flags; the byte at file
offset 94 is `compress`, 1 = lines may be compressed). Then the message index (32
records' worth), then 256-byte message headers from the prefix's offset. A message
header:

| Offset | Type | Field |
|---|---|---|
| 0 | u8 | status: 0 = message, 255 = deleted |
| 1 | i32 ×2 | sequential number, universal ID |
| 9 | i32 ×2 | next-header pointers |
| 17 | i32 | first text block in the `.MSG` file |
| 21 | string[25] | from |
| 47 | i32 | sender's user record (local) |
| 51 | string[25] | to |
| 77 | i32 | receiver's user record (local) |
| 81 | string[40] | subject |
| 122 | time | time posted |
| 124 | date | date posted |
| 127 | i32 ×2 | times read, times replied to |

Threading fields (reply-to, thread first/next) follow, in SLTPU's `HeaderType` order.

**`.MSG`**: 140-byte header, then 256-byte text blocks, numbered from 1:
`copies` (u8, 255 = free), `string[250]` data, `i32` next block (0 = end). A message's
text is the concatenation of its chain.

### Message text

The text is a stream of lines, each ending in CR (13). Read it byte by byte; splitting
on CR is wrong, because a run-length count can be 13.

- An empty line is a lone CR.
- `0x01 n` is a run of `n` spaces (no character byte follows; `n` can be any value,
  including 13). It is the same in every kind of line.
- Colours are inline two-character codes such as `\lr`, `\gr`, `\no`; they are text
  (see Embedded colour codes).

**Each line is compressed on its own.** A line may start with a flag byte whose bits
say which encodings the line uses; a line without one is literal CP437. The
subboard's `compress` setting only allows compression: with it on, Searchlight still
writes a line literally, unflagged, when compressing would gain nothing (`products.`)
or would clash with its characters (box drawing).

| Flag | Bytes 0x80-0xFF | Bytes 3-31 (not 13, 26) |
|---|---|---|
| none | literal CP437 | literal (a TAB is a TAB) |
| 2 | a space, then the low 7 bits | literal |
| 4 | literal CP437 (`■` bullets) | fragments |
| 6 | a space, then the low 7 bits (which may be a fragment) | fragments |

So bit 1 (2) is the space bit and bit 2 (4) the fragment table. Checked on every line
of both demo boards: no unflagged line holds a fragment code, every flagged line uses
compression, and the bit rule reads the 49 lines where it differs from "all encodings
on" correctly (flag-4 lines with `■` bullets, flag-2 email headers with a TAB).

Fragments, for codes 3-31 (13 and 26 stand for themselves): codes 3-12
`th he in es re an te er or to`, 14-25 `le CR se ou at is nd il en co ed ti`, 27-31
`it the you and ing`. The table is in `BBS.EXE`, `CONFIG.EXE` and `LOGIN.EXE` alike:
29 slots of 4 bytes (a `string[3]`), starting with `02 't' 'h' 00`. Slot 12 holds the
letters `CR` and decodes as those two letters.

## Embedded colour codes

Message text (and other text files) can carry two-character colour codes after a
backslash. They are case-insensitive (the demo board writes them in lower case):

| Code | Colour | Code | Colour | Code | Colour | Code | Colour |
|---|---|---|---|---|---|---|---|
| `\BK` | black | `\RD` | red | `\DG` | dark grey | `\LR` | light red |
| `\BL` | blue | `\MG` | magenta | `\LB` | light blue | `\YE` | yellow |
| `\GR` | green | `\BR` | brown | `\LG` | light green | `\LM` | light magenta |
| `\CY` | cyan | `\GY` | grey | `\LC` | light cyan | `\WH` | white |

`\IV` swaps foreground and background (`\BL\IV\WH` gives white on blue), `\BI`
blinks, `\NO` returns to the normal text colour, and `\\` is a literal backslash.
Without ANSI the codes are removed rather than shown. Lantern's message reader prints
bodies as plain text, so it needs to render these for imported messages to look right.
