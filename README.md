# RFBOARD

A modern twist on the 1980s dial-up BBS, for HF radio over the
[Data2G](https://github.com/arodland/Data2G) modem. One caller at a time over an ARQ session,
with old-school session limits. Both ends run the RFBOARD app and already know the shape of
every screen tile, so only packed values cross the air: a login and catch-up is usually tens
of bytes. The on-air format is published in [PROTOCOL.md](PROTOCOL.md).

By K9KSU. An offshoot of RFCHAT. GPLv3.

## 0.1.0: evaluation build (loopback, no radio)

This build runs a practice BBS and a user station side by side on one computer, joined by a
**simulated** Data2G ARQ link with real timing (connect, bursts, turnarounds, block sizes for
500 Hz and 2400 Hz, good/fair/poor conditions). No radio or modem is used.

Two windows open:

- **User station**: the 3-column screen (side columns stay put; the middle has pages you
  swipe with the arrows, the dots, Left/Right keys or a trackpad). Drag tiles by their grip to
  move them anywhere. Write posts, mail and check-ins offline; they wait in the Outbox and go
  on your next call. The on-air size of what you write shows as you type.
- **BBS sysop**: what the sysop sees at the BBS keyboard: who is on the air, sign-ups to
  approve, users, bulletins, boards, calendar, files, the tile designer and the settings
  (session length, wait between calls, wide bandwidth, login lockout, clean-up rules).

Things to try:

1. In the user window, enter your callsign and press **Sign up** (email is sent in the clear).
   Watch the call happen and the BBS's public content arrive.
2. In the sysop window, approve the sign-up. You get the QR code and email text to send.
3. On the Users page, open your callsign and press **Clear wait** (sessions have a wait
   between calls), then **Current code**. That shows what your authenticator app would show;
   type it in the user window and Connect. Your welcome mail arrives (it's gated to you).
4. Fill in the **Weekly check-in** tile, post on a board, mail SIM1AB, then call again and
   see how few bytes a second sync takes. The Frame log tile shows every message and its size.
5. Design a new tile in the sysop's **Tiles** page; the user station offers it on the next call.

The practice members SIM1AB, SIM2CD, SIM3EF and SIM4GH are approved, so you can change the
user station's callsign to one of them and use **Current code** to log in as them.
**Reset practice data** (sysop Settings) starts over.

## Building

Windows installers are built by GitHub Actions ("Windows installers" workflow) on every push to
a `build-*` branch, or from the Actions tab. Download them from the run's Artifacts.

Locally: `npm ci`, then `npx tauri build` (or `cargo build -p rfboard` for a debug build).
Tests: `cargo test -p rfboard-core`.

Layout: `crates/rfboard-core` (on-air format, sync, login, BBS and user engines, simulated
link, practice data), `src-tauri` (desktop shell), `ui` (plain HTML/JS screens).
