# Desktop panel design (Windows and Mac)

The Connect desktop app (phase 4 Windows first, phase 3 Mac after it; owner 2027-01-01: Windows moves
ahead of Mac while there is no Mac to hand). One design for both; each is built in its own native
toolkit (WinUI 3 on Windows, SwiftUI on Mac) on the shared `connect-core` and panel model. Look:
Direction A "Running lights" ([web-panel.md](web-panel.md) tokens, dark by default for control-room
light; red only for on air, green preview and health, blue private call, violet IFB; no explanatory
UI copy). Product brief: [PRODUCT.md](../../PRODUCT.md).

## Owner rulings (2027-01-01)

- **No full-screen panel.** The desktop app shares a show PC with CVP, OBS, a rundown and chat, so the
  panel is "an app that can float around and move to where someone wants to use it".
- **Push-to-talk keys pass through** to the focused app. Connect listens without taking the key (no
  low-level keyboard hook); crews bind keys CVP and OBS don't use (F13-F24, the number pad, pedals).
- **Desktop operators key 9 to 12 or more channels** in a show: the panel is sized for 12 keys.
- Layout chosen from three dealt options (floating desk key panel, tray-only, edge ribbon): the
  floating desk key panel.

## Approval

**Owner approval 2027-01-01** ("approved looks good") on
https://claude.ai/artifact/Ee1u4qa6BHdxUJcmHTzmsH, all nine artboards. The approved HTML is in
[mockups/desktop/](mockups/desktop/) (the files load the artifact runtime `support.js`, which is not in
the repo, and render as static pages without it).

| Artboard | File | Shows |
| --- | --- | --- |
| Panel, 3 x 4, on air | [Main.dc.html](mockups/desktop/Main.dc.html) | 392 px window: title bar (show, ON AIR, link, pin, Setup, hide), mic row, 12 keys, IFB and Call keys |
| Sizes | [Sizes.dc.html](mockups/desktop/Sizes.dc.html) | Column 2 x 6, Row 6 x 2, Talk light (on air talking, off air with a talker, idle) |
| On the show PC | [Scene.dc.html](mockups/desktop/Scene.dc.html) | The panel floating over the operator's other apps |
| Calls, signals, alerts | [Alerts.dc.html](mockups/desktop/Alerts.dc.html) | Incoming call (Decline, Answer), call signal (Reply), IFB in your ear, mic turned off by someone; panel reconnecting on preview; key flashing for a call signal |
| Tray and menu bar | [Tray.dc.html](mockups/desktop/Tray.dc.html) | Icon states (connected, talking, on air, offline); Windows tray menu; Mac menu-bar menu; Size submenu |
| Join | [Join.dc.html](mockups/desktop/Join.dc.html) | Guest link and name, Your shows; signed out, Google and Microsoft take the Your shows column (as the approved iPhone Sign in screen) |
| Setup: Hotkeys | [SetupHotkeys.dc.html](mockups/desktop/SetupHotkeys.dc.html) | 12 strip keys, Call talk, IFB, Reply, All talk, All off, Show panel; a row recording a key |
| Setup: Audio | [SetupAudio.dc.html](mockups/desktop/SetupAudio.dc.html) | Microphone and headphones (separate devices), level, Comms ear, sidetone, echo removal, exclusive mode, link |
| Setup: Tally bridge | [SetupTally.dc.html](mockups/desktop/SetupTally.dc.html) | ATEM / vMix / OBS, address and status, switcher input to crew member (panelist number), live ON AIR / PREVIEW |

## Panel

- One small floating window. It moves anywhere, onto any monitor, snaps to screen edges and corners,
  and remembers its size and place per monitor layout. **Keep on top** is a pin in the title bar and a
  tray-menu item. Closing or hiding the panel keeps the show connected (listen continues); the tray or
  menu-bar icon brings it back.
- Sizes: **3 x 4** (default), **Column 2 x 6**, **Row 6 x 2**, **Talk light** (a 44 px pill: ON AIR
  when on air, the channel you are talking on or the current talker, mic meter, open button). More
  than 12 channels: further keys scroll inside the grid (keys stay at size).
- Key: channel swatch and name (Barlow Semi Condensed, ellipsis when long), hotkey cap top right, the
  second line is the state: TALK (key filled in the channel colour), the talker's name (channel-colour
  ring and glow), the listen level, or Off (dimmed). Channel colours take the show colour's hue at the
  theme's lightness and chroma, as the web.
- Tally: a 3 px edge on the whole window, red ON AIR, green PREVIEW, and the ON AIR / PREVIEW badge
  in the title bar; dashed ink edge = tally "No signal" (as the web).
- Status inside the panel (one at most, alert colour): Reconnecting (attempt), No connection + Retry,
  Mic off · <who>, and the web's other stopped states.
- Keys follow the web panel's rules (web-panel.md keyboard map): hold talks, a tap under 260 ms
  latches, pressing a latched key unlatches, All off turns every talk and call key off.

## Around the panel

- **Pop-ups** (native notifications are not used: they can be silenced by Focus / Do Not Disturb):
  small always-on-top cards beside the panel, or at the screen corner when the panel is hidden.
  Incoming call (Decline, Answer with the Call talk hotkey), call signal (Reply), IFB in your ear
  (with the program duck), mic turned off by someone else. A call signal also flashes its key.
- **Tray (Windows) and menu bar (Mac):** the icon shows connected, talking (channel colour), on air
  (red) or offline (dashed). Menu: show name, ON AIR, link; Show panel, Size, Keep on top; Reply, All
  off, Mic off; Setup, Leave show, Quit.

## Setup window

A normal window (left navigation: Show, Audio, Hotkeys, Tally bridge, Account), used before the show,
never needed during it.

- **Hotkeys:** one key per strip position (1-12 by default F13-F24) and Call talk, IFB, Reply, All
  talk, All off, Show panel (defaults Num 0, Num 1, Num ., Num +, Pause, Ctrl+Shift+C). Click a key,
  press the new one. Keys pass through to the focused app.
- **Audio:** microphone and headphones chosen separately (WASAPI on Windows, CoreAudio on Mac), input
  level, Comms ear Both / Left / Right, sidetone, echo removal (on by default), exclusive mode (the
  spec's opt-in low-latency mode), the link time and path.
- **Tally bridge:** ATEM, vMix or OBS; address; the switcher's name once connected; each switcher input
  bound to a crew member by panelist number; live ON AIR / PREVIEW per input.
- **Join** is its own window at launch when no show is joined: guest link and name, Your shows when
  signed in, Google and Microsoft when not.
