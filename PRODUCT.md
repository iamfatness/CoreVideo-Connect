# Product

<!-- impeccable:product-schema 1 -->

## Platform

adaptive

Connect ships a web panel, an iPhone and iPad app (SwiftUI), a Mac app (SwiftUI, macOS 14+, Apple
Silicon) and a Windows app (WinUI 3, Windows 10 22H2+). One shared Rust core (`connect-core`) and one
panel model drive every native client; only the views differ per platform.

## Users

Broadcast and event production crews: producers, directors, technical directors, A1s, camera ops,
stage managers and on-air talent, in the room or remote. On the desktop (Windows and Mac) the user is an
operator at a shared show PC or Mac running CVP, OBS, a rundown and chat; Connect sits beside those
apps and must keep out of their way. A desktop operator usually keys 9 to 12 or more channels in one
show (owner 2027-01-01).

## Product Purpose

A production IP intercom: party lines (up to 128 channels per show), private calls, IFB into talent
ears, program feeds (up to 64 per show), tally, and the pro keys (call signal, reply, remote mic kill,
all-talk). It is the intercom of the CoreVideo ecosystem and a standalone replacement for Unity
Intercom. Success: a crew runs a whole show on it without thinking about it, and nobody ever hears
what they shouldn't.

## Positioning

A personal server-side stereo mix per listener at 75 ms p95 on a wired LAN, tally bound to CVP by
panelist number, and shows, crew and seats run from the same manage.corevideo.io account as the rest
of CoreVideo.

## Operating Context

Live shows, often long. Desktop operators work another app with both hands and talk through global
push-to-talk hotkeys; they glance at Connect, never work inside it. Push-to-talk keys pass through to
the focused app (owner 2027-01-01): Connect listens without taking the key, so crews bind keys CVP and
OBS don't use (F13 to F24, the number pad, foot pedals). Web: 1-9, 0, -, = for strips, ` for the call,
Esc for Off, Shift+A latches all-talk. A tap under 260 ms latches a talk key.

## Capabilities and Constraints

- Desktop (spec 8): global PTT hotkeys that work while CVP or OBS has focus, separate input and output
  device choice (WASAPI on Windows, CoreAudio on Mac), tray or menu-bar presence, a float-on-top mini
  panel, a tally bridge (ATEM, vMix, OBS). No full-screen panel on the desktop (owner 2027-01-01).
- Seven role templates: Producer, Director, TD, Camera, Talent, A1, Stage. IFB ducks feeds by 12 dB
  by default.
- Never on air: nothing the product does may cut a live session.
- Distribution: Windows as a signed installer like CVP; Mac as a notarized direct download.

## Brand Commitments

- Look: Direction A "Running lights" (docs/design/web-panel.md), shared by web, iPhone and iPad. Red
  means on air only; green is preview and health; blue (hue 250) is a private call; violet (hue 300)
  is IFB; a dashed ink edge is tally "No signal". Activity glows; anything merely on is a tint.
  Channel colours keep the show colour's hue at fixed lightness and chroma.
- Type: Barlow, with Barlow Semi Condensed for names, keys and big states (native apps use the system
  face, condensed where the web uses Semi Condensed).
- No explanatory UI copy: labels, values and states only (owner 2026-12-21).

## Evidence on Hand

Approved mockups: web Direction A (D:\dev\connect-mockups\direction-a.html), iPhone and iPad
(docs/design/mockups/, https://claude.ai/artifact/M3KfWcKX3aXcpMyH6X564d). Features overview:
https://claude.ai/artifact/CwoGE8wC9VW9oDLuUFeNV2. No customers, testimonials or measured desktop
latency yet.

## Product Principles

- Judge every screen against pro intercom conventions, not only the mockup.
- Never hear what you shouldn't: talk is gated on the client and on the server.
- The panel serves the show; it never asks for attention it hasn't earned (calls, signals, tally).
- One panel model everywhere; a platform changes the layout, never the meaning.

## Accessibility & Inclusion

VoiceOver on Apple (iphone-panel.md plan); keyboard operation on web and desktop. Colour is never the
only signal: on-air, talking and call states also carry a word or shape.
