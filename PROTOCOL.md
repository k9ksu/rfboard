# RFBOARD on-air protocol, level 1

This is the published description of everything RFBOARD stations send to each other, so
anyone can read an RFBOARD session off the air (FCC Part 97 requires a published format;
nothing here is encrypted). The code that implements it is in `crates/rfboard-core`.
Where this file and the code disagree, that is a bug: report it.

## 1. The big picture

*In plain terms:* an RFBOARD BBS is a station that answers calls, one caller at a time, over
a Data2G ARQ (automatic repeat request) session. ARQ means the modem itself makes sure every
byte arrives, in order, so RFBOARD only has to say what it means. Both ends already know the
shape of every screen tile (bulletins, mail, calendar and so on), so only the values cross the
air, packed as tightly as possible. A typical login and catch-up is tens of bytes.

- Transport: one Data2G ARQ session. The caller (user station) connects to the BBS; the BBS
  never calls anyone (it may run unattended under 97.221(c)). Bandwidth is negotiated by
  Data2G at connect (500 Hz unless both ends and the sysop allow wider).
- Station identification is Data2G's job (callsigns in the ARQ connect and in each burst).
- One session = a stream of messages in each direction (section 3). Either side may send
  whenever the ARQ turn is theirs.
- Session limits: the BBS sets a session length and a wait before the same callsign may call
  again. It tells the caller both at login.

## 2. Packing rules

*In plain terms:* instead of sending numbers and names as text, RFBOARD writes them with as
few bits as they need. A yes/no is one bit; a small number is five bits; a callsign is a single
base-38 number. Bytes are filled from the top bit down.

- **Bit order:** most significant bit first, filling each byte from bit 7 to bit 0. The last
  byte of a message body is padded with zero bits.
- **uvar** (unsigned number): 4-bit groups, most significant group first, each followed by a
  "more" bit (1 = another group follows). 0-15 take 5 bits, up to 255 take 10, up to 4095 take 15.
- **svar** (signed number): zig-zag (`(v << 1) ^ (v >> 63)`), then uvar.
- **bit**: one bit, 1 = yes.
- **call** (callsign, 1-12 characters from `A-Z 0-9 / -`): 4 bits of length, then the whole
  call as one base-38 number (A=0 ... Z=25, 0=26 ... 9=35, `/`=36, `-`=37) in
  ceil(length x log2 38) bits. K9KSU is 4 + 27 = 31 bits.
- **text**: `uvar(len << 1 | c)` then `len` bytes. If `c` = 1 the bytes are an RFCHAT
  compressed line (first byte 0xF0 + model id; order-3 context model with an arithmetic coder,
  frozen model `chat-1`, described in RFCHAT's PROTOCOL.md) of `~` followed by the text with
  each line break written as `~`. If `c` = 0 the bytes are plain UTF-8. Compression is used
  only when it is shorter. At most 8000 characters.
- **bytes**: uvar length then raw bytes (file contents only).
- **time**: minutes since 2020-01-01 00:00 UTC, as uvar.

## 3. Messages

*In plain terms:* each message starts with a byte saying what kind it is and a count of how
long it is, so a station that meets a kind it doesn't know can simply skip it. That keeps old
and new versions able to talk.

Each message on the ARQ stream: **type** (1 byte), **length** (LEB128: 7 bits per byte, low
bits first, top bit = more), then **body** (bit-packed as above). Unknown types are skipped by
their length; codes are never reused.

User station to BBS:

| Type | Name | Body |
|---|---|---|
| 0x01 | Login | uvar protocol level (1); bit has-code; [20 bits authenticator code]; uvar `since`; uvar `since - gated_since` |
| 0x02 | Sign-up | text email |
| 0x03 | Submit | uvar local number; record body (section 4) |
| 0x04 | Delete | uvar record id |
| 0x05 | Fetch | uvar file record id |
| 0x06 | Upload | uvar local number; text name; text about; bit private; bytes data |
| 0x07 | Bye | (empty) |

BBS to user station:

| Type | Name | Body |
|---|---|---|
| 0x81 | Login result | 3 bits status; uvar session seconds left; uvar wait seconds; uvar BBS clock (Unix seconds) |
| 0x82 | Changes | uvar `through`; bit reset; uvar count; then per item: uvar id, bit gone, and if not gone a record body |
| 0x83 | Sync done | uvar head change number |
| 0x84 | Accepted | uvar local number; uvar record id; uvar change number |
| 0x85 | Rejected | uvar local number; text reason |
| 0x86 | File data | uvar record id; bytes data |
| 0x87 | Notice | text |
| 0x88 | Goodbye | text reason (the BBS then ends the session) |

Login status codes: 0 logged in, 1 guest, 2 wrong or reused code, 3 locked out, 4 sign-up
pending, 5 too soon (session ends), 6 refused (session ends). Anything but 0 sees public
content only.

## 4. Records and tiles

*In plain terms:* everything on a BBS (a bulletin, a post, a mail, a calendar event) is a
record that fills in a tile's form. The record says which form, who wrote it and when, and
then gives each field's value in the form's order, packed to its type.

**Record body:** uvar template number; call owner; time created; bit gated; [call gated-to];
then, for template 9, a tile definition; otherwise the template's fields in order.

A gated record is meant to be shown only to the named callsign (plus its writer and the
sysop). It is sent in the clear like everything else; gating only decides what each station
displays and when the BBS sends it (only during a logged-in session of that callsign).

**Fields:** an optional field is preceded by a presence bit. Values by type:

| Type (code) | On air |
|---|---|
| Text (0) | text |
| Number (1), min..max | if the span is at most 65536: `ceil(log2 span)` bits of `value - min`; else uvar of `value - min` |
| Choice (2) | `ceil(log2 n)` bits of the choice index |
| Date (3) | uvar days since 2020-01-01 |
| Time (4) | 11 bits, minutes after midnight |
| Callsign (5) | call |
| Yes/no (6) | bit |
| Reference (7) | uvar id of another record |

**Built-in tiles** (both ends know these; field order is the on-air order, `?` = optional):

| # | Tile | Fields |
|---|---|---|
| 1 | BBS card | name text, sysop call, location? text, welcome text, session minutes 1-240, wait minutes 0-1440, wide yes/no |
| 2 | Bulletin | title text, body text |
| 3 | Board | name text, about? text |
| 4 | Post | board ref, subject text, body text, reply-to? ref |
| 5 | Mail | to call, subject text, body text, reply-to? ref (always gated to `to`) |
| 6 | Event | date, time?, minutes? 0-1440, kind choice (Net, Meeting, Drill, Contest, Class, Other), title text, details? text |
| 7 | File | name text, about? text, size 0-2^30 (contents only on Fetch) |
| 8 | Caller | call |
| 9 | Tile definition | see below |

**New tiles from the BBS** (template 9). The sysop designs a tile once; its definition is
sent once to each station, which then knows it as template `32 + record id`. Definition: text
name; bit wide column; bit users may post; bit entries go to the sysop only; uvar (fields - 1);
then per field: text label, bit optional, 4 bits type code, and for Text a bit "long", for
Number svar min and uvar (max - min), for Choice uvar (n - 2) and n texts, for Reference uvar
template. 1-32 fields, 2-64 choices.

## 5. Sync

*In plain terms:* the BBS numbers every change it makes (a new post, an edit, a deletion)
1, 2, 3 and so on. Each station remembers the last number it has. At login it says that
number, and the BBS sends only what changed since. Deletions are changes too, so stale items
disappear from every copy.

- Every insert, edit or delete on the BBS takes the next change number. A record carries the
  number of its latest change.
- Login carries `since` (the last change this station holds) and `gated_since` (the last
  change it held when it was logged in). Public changes after `since` and the caller's gated
  changes after `gated_since` are sent, in change order, in Changes messages of up to 16
  items, then Sync done.
- A deleted record is sent as `gone`. Old deletion notes are purged after a year; a station
  that is further behind than the oldest kept note gets Changes with `reset` set and starts
  over.
- While the caller is on, anything new on the BBS is sent at once.

## 6. Login

*In plain terms:* the BBS never sends or receives a password. When the sysop approves an
account, they email the user a QR code for a phone authenticator app. To log in, the user
types the 6-digit code the app shows; it changes every 30 seconds and each one works once,
so hearing it on the air is no use to anyone later.

- Codes are standard TOTP (RFC 6238): HMAC-SHA1, 30-second steps, 6 digits, 20-byte key.
  Sent as 20 bits in Login. The key goes to the user by email, never over the air.
- The BBS accepts the current step and one step either side, and only a step later than the
  last one that worked for that callsign.
- After a set number of wrong codes the callsign is locked out for a set time (sysop's
  settings). A wrong code still gets a guest session.
- Sign-up: callsign (from the ARQ connect) and email, sent in the clear. The sysop approves at
  the BBS keyboard.

## 7. Version history

- Level 1 (RFBOARD 0.1.0): first version.
