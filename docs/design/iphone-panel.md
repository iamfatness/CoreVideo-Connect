# iPhone and iPad panel design

The native panel of the Connect app (phase 2 plan Tasks 8-11): one universal app, an iPhone layout
and a dedicated iPad layout (owner 2026-12-26), in Direction A "Running lights"
([web-panel.md](web-panel.md): tokens, red program, green preview and health only, blue private
calls, no explanatory UI copy).

## Approval

**Owner approval 2026-12-26** (the Task 8 gate) on
https://claude.ai/artifact/M3KfWcKX3aXcpMyH6X564d, **all seven screens**. The approved HTML is in
[mockups/](mockups/) (390 x 844 for the iPhone; 1180 x 820 iPad landscape; 820 x 1180 iPad portrait;
the files load the artifact runtime `support.js`, which is not in the repo, and render as static
pages without it):

| Screen | File | Built in |
| --- | --- | --- |
| iPhone: Panel on air | [Main.dc.html](mockups/Main.dc.html) | Task 9 (strips, status, header), Task 10 (tally bar, Comms ear, IFB, Reply, All) |
| iPad landscape: tile grid + sidebar | [Pad.dc.html](mockups/Pad.dc.html) | Task 9 (header, tiles), Task 10 (tally chip, Comms ear, sidebar: IFB, crew, Reply, All-talk; feed tile) |
| iPad portrait: two-column tiles + IFB/call strip | [PadPortrait.dc.html](mockups/PadPortrait.dc.html) | Task 9 (header, tiles), Task 10 (tally bar, Comms ear, IFB + CALL strip, Reply, All-talk) |
| Sign in (Google, Microsoft, Guest link + JOIN) | [Signin.dc.html](mockups/Signin.dc.html) | Task 9 (the guest-link join), Task 11 (sign-in) |
| Your shows | [Shows.dc.html](mockups/Shows.dc.html) | Task 11 |
| Incoming call (sheet: DECLINE / ANSWER) | [Call.dc.html](mockups/Call.dc.html) | Task 10 |
| Mic killed ("MIC OFF · <who>" bar; keys released; any key reopens) | [Killed.dc.html](mockups/Killed.dc.html) | Task 9 (the bar), Task 10 (the crew's Mic off keys) |

No screen is left unmocked. The PNG set the plan listed for Task 8 is no longer a gate.

## Layout (as built in Task 9)

`PanelView` picks the layout by `horizontalSizeClass`; the same `PanelStore` drives both.

- **iPhone (compact width; portrait only).** Header: show name, link icon ("Connected" / "Offline"),
  Settings (44 pt; its sheet holds Leave, Task 10 adds Comms ear and sidetone). Mic chip ("Mic" with a
  live meter, or "Listen only"). Status bars. Strips as full-width rows (at least 72 pt): number badge in the
  channel colour, channel name, the secondary line (talkers in the channel colour, else
  "Listen 80" / "Listen off" / "Listen only"), the talk key on the trailing side (at least 104 x 56 pt). The
  name area is the listen control: a tap toggles listening, a sideways drag sets the level (0-100
  over the node's -60 to +6 dB, as the web panel's slider).
- **iPad (regular width; all four orientations).** One header row: show name, mic chip, link icon,
  the member's name, Settings. Status bars. The tile grid: 3 columns in landscape (2 rows fill the
  screen, as the mockup), 2 columns in portrait (3 rows). Tile: badge and name, the talker line
  ("Quiet" when nobody talks, landscape only, as the mockups), the talk key (at least 96 pt landscape, 84 pt portrait), the listen row (the
  level value is the listen toggle; the bar is tap or drag). A split-view iPad in a compact width
  gets the iPhone layout.
- **Join** (Task 9): "CoreVideo Connect", "Join", Guest link, Name, JOIN ("Joining", "Starting"),
  in the guest-link part of the approved Sign in screen; a universal link fills the link and joins
  when the name is known. A universal link during a show asks "Leave <show>?" (Cancel keeps the
  session).
- **Status bars** (alert colour, one action at most): "Audio interrupted" + "Resume" (the app also
  reactivates once on returning to the foreground: iOS may never end an interruption), "Reconnecting" (attempt), "Media blocked" + "Retry", "No connection" +
  "Retry", "Not started" / "Show full" / "Server error" + "Try again", "Link not valid", "Name not
  accepted", "Update required", "Mic off · <who>". An audio interruption is shown as "Audio
  interrupted", never as a missing mic (the core reports an interruption as a missing mic).

Design calls made while building (Task 9):

- The mockup sizes (rows, keys, tiles) are minimums: no text is truncated, so rows, keys and tiles
  grow under large Dynamic Type sizes (the accessibility audit).
- Leave in the Settings sheet asks "Leave <show>?" (Cancel, Leave), as a universal link during a
  show does.

- Type is the system face (SF Pro) on Dynamic Type text styles, condensed width where the mockup
  uses Barlow Semi Condensed; the app bundles no fonts. Colours are the web tokens (OKLCH, light and
  dark); channel colours take the show colour's hue at the theme's lightness and chroma, and text in
  a channel colour on a light surface uses a darker lightness (0.42) so small labels keep contrast.
- The iPhone mockup has no visible listen control; the strip's name area is it (tap, drag,
  VoiceOver toggle and adjustable).
- The iPad mockups have no Settings button; one is added at the end of the header for Leave (and
  Task 10's Comms ear and sidetone).

## Comms-domain check

- **One-handed with a headset on.** Talk keys are on the trailing (thumb) side of every iPhone row,
  at least 104 x 56 pt; the iPad keys span the tile (at least 96 / 84 pt tall). Hold talks, a tap under 260 ms
  latches, a press on a latched key unlatches (the core's rule, as the web panel). Touches in the
  strip list are delivered at once (`delaysContentTouches` off) so a held key never starts late;
  a cancelled touch releases the key. Leaving the foreground releases momentary keys; latches stay.
- **Latched vs momentary without colour.** A keyed talk key is filled and carries "TALKING" or
  "LATCHED" under "TALK"; VoiceOver reads the value "Talking" / "Latched".
- **Listen-only and disabled keys without colour.** A strip the member may not talk on shows a
  dashed "LISTEN" and "Listen only"; a key that cannot be pressed now (no mic, permission denied,
  link down) is dashed with a crossed-mic icon and is disabled for VoiceOver. The mic chip reads
  "Listen only".
- **Activity.** A channel with talkers is tinted and bordered in its colour and names the talkers;
  a channel not listened to dims its name and reads "Listen off".
- **Tally never colour only** (Task 10): the tally bar and chip carry the text "ON AIR" / "PREVIEW"
  and the source name, as the mockups.
- **Loud failure.** Status bars are in the alert colour with the state in capitals and one action;
  the link icon turns to "Offline" in the alert colour.

## VoiceOver plan

Both layouts expose the same controls with the same names, so an iPad in either orientation reads
as an iPhone does.

| Control | Label | Value | Traits | Actions |
| --- | --- | --- | --- | --- |
| Talk key | "Talk <channel>" | "Talking", "Latched" or none | button; not enabled when it cannot be pressed | activate = latch toggle; "Latch" / "Unlatch" |
| Strip listen (iPhone name area) | "<n> <channel>" | talkers, "Listen 80" / "Listen off", "Listen only" | button, toggle | activate = listen on/off; adjustable = level ±3 dB |
| Tile header (iPad) | "<n> <channel>" | | header | |
| Listen toggle (iPad) | "Listen <channel>" | the level (0-100) or "Off" | button, toggle | activate |
| Level bar (iPad) | "<channel> level" | 0-100 | adjustable | ±3 dB |
| Mic chip | "Mic" or "Listen only" | | | |
| Link icon | "Connected" / "Offline" | | image | |
| Settings | "Settings" | | button | opens the sheet with "Leave" |
| Status bar | its status ("Audio interrupted", ...) | detail | updates frequently | its action button ("Resume", "Retry", "Try again") |
| Leave prompt | "Leave <show>?" | | alert | "Cancel", "Leave" |
| Join | "Guest link", "Name" fields; "Join" / "Joining" / "Starting" | | | |

Task 10 adds: the keys row (Reply with its target, All talk, IFB keys: same pattern as talk keys,
with a latch action), calls (Answer / Decline / Hang up, the call talk key), the crew (call and
controllers' Mic off), tally ("On air, <source>" / "Preview, <source>"), Comms ear (a three-way
picker: "Both", "Left", "Right") and sidetone.

The UI tests run `performAccessibilityAudit()` on the Debug fixtures `panel-busy`, `panel-idle` and
`panel-talking`, dark and light, on an iPhone and on an iPad in landscape and portrait
(`apple/ConnectiPhone/UITests/PanelUITests.swift`).
