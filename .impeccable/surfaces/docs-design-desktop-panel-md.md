---
version: 1
slug: "docs-design-desktop-panel-md"
primary_target: "docs/design/desktop-panel.md"
related_targets: []
---

# Desktop panel (Windows + Mac)

Scope: the Connect desktop app's surfaces: floating key panel (sizes), tray / menu-bar menu, setup window (show, audio, hotkeys, tally bridge), call and signal toasts, join/sign-in.
Mode: Operate. Audience: operators at a shared show PC or Mac beside CVP, OBS, rundown and chat; 9-12+ channels. Job: key talk without looking, glance for who is talking, tally, IFB and calls.
Constraints: Running lights tokens (web styles.css); dark by default (control-room light); no explanatory copy; PTT keys pass through; no full screen; red only for on air.
Owner 2027-01-01: "Needs to be an app that can float around and move to where someone wants to use it."

## Direction contract

THESIS: Connect on the desktop is a hardware key panel you can pick up and put anywhere: one small, free-floating window of keys that stays legible at a glance and never takes over the screen. It refuses the docked toolbar and the full-screen console.

OWN-WORLD: Running lights on the dark ground: surface keys with a channel swatch and a hotkey cap, talking = key filled in the channel colour, hearing = channel-colour ring with a soft glow, off = dimmed; violet IFB, blue call, a 3 px red window edge only while on air; Barlow Semi Condensed names and states.

STORY: The operator sees who is talking and whether they are on air, keys by hotkey or click, answers calls from a toast, and moves or resizes the panel wherever it suits the show.

FIRST VIEWPORT: A 392 px wide floating window over other apps: slim title bar (show, ON AIR, link, pin, settings), mic row, a 3 x 4 key grid with F13-F24 caps, IFB and call keys at the foot. Sizes: 3 x 4, 2 x 6 tall, 6 x 2 wide, and a collapsed talk-light.

FORM: dealt lead 4 of 7 (Desk key panel), seed:02a81ec1a3217c40.

FINISH: "unreviewed and undocumented is unfinished; this build ends with the finish review, the verdict, DESIGN.md, and every shipping raster carrying its provenance"
