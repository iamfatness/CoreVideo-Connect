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
| Incoming call (DECLINE / ANSWER; built as a card with the calls, the panel stays live) | [Call.dc.html](mockups/Call.dc.html) | Task 10 |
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
  a touch the system cancels (Notification Center, an alert) or a key whose view goes away mid-hold
  (rotation, Split View, Stage Manager, a call that ended, a channel made listen-only) sends that
  key's cancel: it goes off if momentary, is never latched by the tap rule (a release within 260 ms
  would be), and no other held key is touched. All talk's cancel is its release only: it never
  latches and never counts toward a double tap. Leaving the foreground releases momentary keys;
  latches stay. An incoming call never releases a key.
- **Latched vs momentary without colour.** A keyed talk key is filled and carries "TALKING" or
  "LATCHED" under "TALK"; VoiceOver reads the value "Talking" / "Latched".
- **Listen-only and disabled keys without colour.** A strip the member may not talk on shows a
  dashed "LISTEN" and "Listen only"; a key that cannot be pressed now (no mic, permission denied,
  link down) is dashed with a crossed-mic icon and is disabled for VoiceOver. The mic chip reads
  "Listen only".
- **Activity.** A channel with talkers is tinted and bordered in its colour and names the talkers;
  a channel not listened to dims its name and reads "Listen off".
- **Tally never colour only** (Task 10): the tally bar and chip carry the text "ON AIR" / "PREVIEW";
  "NO SIGNAL" is a neutral dashed bar or chip with no edge (never a colour from stale data). The
  source name the mockups show ("CAM 2") is not in the panel snapshot, so it is not shown.
- **Latched vs momentary on every key** (Task 10): Reply, All talk, IFB and call keys fill while on
  and carry "TALKING" or "LATCHED", as the talk keys.
- **Hold-only keys** (Task 10): IFB keys and All talk never latch on a tap or a hold: any hold, of
  any length, releases on lift. All talk latches on a deliberate double tap (the touch stand-in for
  the web's Shift+A; a haptic), decided at the second lift and only when the second press was itself
  a tap (under 260 ms) starting within 0.35 s of the first, so a tap then a hold stays momentary; or by
  VoiceOver's Latch action, and a press while latched unlatches; IFB
  latches only by VoiceOver's Latch action. Nothing latches later than the touch that asked for it. Reply binds at the press: its release goes to the key the press held, even when the
  target moves meanwhile.
- **Loud failure.** Status bars are in the alert colour with the state in capitals and one action;
  the link icon turns to "Offline" in the alert colour.

## Pro panel (as built in Task 10)

- **iPhone.** A tally bar over the header when the member is bound to a tally source (red "ON AIR",
  green "PREVIEW", dashed "NO SIGNAL", an empty slot on clear), its colour running under the status
  bar, and a 6 pt edge around the screen on program and preview. The Comms ear (Both / Left / Right)
  beside the mic chip. The talent's IFB chip (violet "IFB" and who talks) in the header while an IFB
  to them is keyed. Feeds as rows after the strips (badge "F1", name, "Listen 50" / "No source" /
  "Duck", LISTEN on the trailing side; the name area sets the level as on a strip), then the crew
  ("CALL": first names that call, a Mic off key beside each for a controller; a person transmitting
  is lit). At the foot: the IFB row ("IFB" and the keys, named by talent), the call bars (peer,
  "Calling" while an outgoing call rings, TALK and Hang up once active; an incoming call's card), the dock (REPLY with its
  target, twice the width of ALL).
- **iPad landscape.** The header adds the tally chip, the IFB chip and the Comms ear; feeds are
  tiles in the grid ("F1 Program", "Feed", LISTEN, the level); the 300 pt sidebar holds IFB, CREW
  (the name with its phone icon is one call button, then Mic off), with the calls (bars and an
  incoming call's card) at the top, REPLY (72 pt) and ALL-TALK (64 pt).
- **iPad portrait.** The tally bar, the header with the Comms ear, the 2-column grid, then the
  IFB + CALL strip, the call bars and REPLY / ALL-TALK (72 pt).
- **Incoming call** (all layouts): a card in the look of the mockup (CALL and the show, the caller,
  DECLINE / ANSWER) with the calls, over nothing: the panel stays mounted, undimmed and live, so a
  held key stays held (as the web, controller ruling 2026-12-28). The card stays until the node ends
  the call: the core's 30 s ring timeout stops only the tone, as on the web. Between Answer and the
  call going active the button reads "ANSWERING". The ring tone is the core's.
- **Call signal received:** the strip flashes 3 s (2 Hz; a static highlight under Reduce Motion),
  then holds a 30% tint and a 3 pt border with "Call · <name>" until a tap on the strip (or talking
  on it); the tone is the core's. Sending one: "Call" in the strip's context menu (long press on the
  name area) and its VoiceOver action.
- **Mic killed:** the status bar "MIC OFF · <who>" with OK; the next key press clears it too.
- **Settings sheet:** the show, Sidetone (switch and level, -40 to 0 dB, `connect.sidetone`), Torch
  (only on a device with one; `connect.torch`: lit on program in the foreground), Leave.

Design calls made while building (Task 10):

- The source name ("CAM 2") and the crew's and caller's roles ("Producer", "TD") of the mockups are
  not in the panel snapshot (the roster has no role, tally no source name); they are left out rather
  than invented.
- Reply is outlined in its target channel's colour (the call colour for a call target; web
  parity, and blue stays private calls), not always blue as drawn; with no target it is dashed and
  disabled.
- The mic-killed bar has OK (the web's kill bar) besides "any press clears it".
- iPhone: the crew row is a "CALL" row of first names (as iPad portrait), scrolling with the strips;
  the IFB row is fixed above the dock so it is never scrolled away (web R37).
- No call duration clock: the snapshot carries no call start time.
- The Comms ear is on the panel (as the mockups), not in the Settings sheet.

## Sign-in and Your shows (as built in Task 11)

- **Sign in** (mockup "Sign in"; iPhone and iPad, one centred column up to 480 pt that scrolls under
  large text): "CoreVideo Connect", "Sign in" ("Sign-in failed" in the alert colour after a failure,
  as the web; the retry is the same two buttons), Google and Microsoft (at least 60 pt), "or", Guest
  link and JOIN beside it (the field takes the width; one layout at every size, so typing never
  recreates the field). Google / Microsoft open
  the system sign-in sheet (`ASWebAuthenticationSession`, sharing Safari's cookies) on the Manage
  round trip; "Server unavailable" is a status bar. JOIN opens the guest join with the link (it joins
  at once when the name is known); the guest join has Back. A universal guest link opens the guest
  join too.
- **Your shows** (mockup "Shows"; behaviour as the web's `Shows.tsx`; one column up to 640 pt on the
  iPad): the top bar ("CoreVideo Connect", the person's name, Sign out), "Your shows", then the
  shows in the Worker's order. A live show is a card with a 2 pt border, the LIVE tag (the word,
  with a green dot), the org (multi-org only), the name and the full-width JOIN (at least 60 pt). Other
  shows: the next time ("Today 9:30 PM", else "Sun, Dec 27, 3:00 PM", device locale) and the org
  (multi-org only) over the name (wrapping under large text), JOIN (at least 84 x 44 pt) beside it
  when joinable; a show that cannot be joined has no JOIN and a quieter name. "No
  shows". A Join in flight reads "JOINING" ("STARTING" while the node starts) and disables every
  Join; a join that stops before it is live shows its status bar here ("Not started" + "Try
  again", ...). Asked again every 10 s while on screen in the foreground, not while a Join is in
  flight; an outage keeps the list with "Server unavailable".
- **Ended sessions:** a session the Worker says is gone (12 h unused, 7 days, revoked) or past its
  end shows the sign-in card; mid-show (a reconnect's placement answers 401) the panel keeps the
  "Signed out" bar with "Sign in", which goes to the sign-in card. A Join refused as signed out
  before it is live shows the sign-in card with a "Signed out" status bar (the web's "Signed out"
  card); the next sign-in clears it.
- **Settings sheet** (signed in): Sign out under Leave, asking "Sign out?" (Cancel, Sign out); it
  leaves a signed-in show first. Sign out keeps guest-link rejoins.

Design calls made while building (Task 11):

- The mockup's Google and Microsoft logos are left out (no brand artwork bundled); the buttons are
  the provider names.
- Sign out on Your shows is the mockup's icon button in the top bar (VoiceOver "Sign out"), with no
  confirmation (as the web); the Settings sheet's Sign out asks first because it can leave a show.
- The sign-in card's JOIN leads to the existing guest join (link, name) rather than joining from
  the card, because the mockup's card has no name field. The guest join now scrolls under large
  text (the audit found its link field could clip).
- The guest link fields (sign-in card and guest join) have no placeholder: the mockup's
  "connect.corevideo.io/j#…" placeholder is clipped at large Dynamic Type sizes (the audit), and the
  "Guest link" label above says what goes there.
- Upper-case button text is written in upper case rather than through `.textCase`, which upper-cases
  the VoiceOver label too ("JOIN HARBOUR LIGHTS LIVE").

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

Task 10 adds:

| Control | Label | Value | Traits | Actions |
| --- | --- | --- | --- | --- |
| Reply | "Reply" | "Talking" / "Latched", the target ("Maya Okafor · Production") | button | activate = tap (latch toggle); "Latch" / "Unlatch" |
| All talk | "All talk" | "Talking" / "Latched" | button | activate = latch toggle; "Latch" / "Unlatch" |
| IFB key | "IFB <talent>" | state, the IFB's name | button | activate = latch toggle; "Latch" / "Unlatch" |
| Call bar talk key | "Talk to <peer>" | "Talking" / "Latched" | button | activate = latch toggle |
| Hang up / Answer / Decline | "Hang up", "Answer" ("Answering" once answered), "Decline" | | button | |
| Crew | "Call <name>", "Mic off <name>" | "Talking" | button; Mic off selected for 3 s after the kill | |
| Feed | "F1 <feed>" (iPhone name area) / "<feed> level" (iPad) | "No source" / "Duck", "Listen 50" | adjustable | ±3 dB |
| Feed listen | "Listen <feed>" | the level or "Off" | button, toggle | |
| Tally | "On air", "Preview", "No signal" | | updates frequently | |
| Comms ear | group "Comms ear": "Both", "Left", "Right" | | button; the choice selected | |
| Strip with a call signal | "<n> <channel>" | adds "Call · <name>" | button | activate = acknowledge; "Call" sends one |
| Talent IFB chip | "IFB" | who talks | updates frequently | |
| Settings | "Sidetone", "Sidetone level", "Torch", "Leave" | | switch, adjustable | |

Task 11 adds:

| Control | Label | Value | Traits | Actions |
| --- | --- | --- | --- | --- |
| Sign-in title | "Sign in" / "Sign-in failed" | | header | |
| Providers | "Google", "Microsoft" | | button; not enabled while a sign-in is open | |
| Guest link (sign-in card) | "Guest link" field; "Join" | | | |
| Back (guest join) | "Back" | | button | |
| Your shows | "Your shows" | | header | |
| Show name | its name | | header | |
| Show meta | "Today 9:30 PM · Harbour Lights" | | | |
| Live tag | "Live" | | | |
| Join | "Join <show>" | "Joining" / "Starting" while in flight | button | |
| Sign out | "Sign out" | | button | Settings: asks "Sign out?" |

The UI tests run `performAccessibilityAudit()` on the Debug fixtures `panel-busy`, `panel-idle`,
`panel-talking` and `audio-interrupted` (`PanelUITests.swift`) and on `panel-pro`,
`panel-tally-program`, `panel-tally-nosignal`, `panel-killed` and `panel-ringing` at the default size
and at Dynamic Type XL (`ProPanelUITests.swift`), and on `signin` (and its failed state),
`shows-mixed`, `shows-single`, `shows-empty` and `signed-out-reconnect` at both sizes
(`ShowsUITests.swift`; also the guest join), dark and light, on an iPhone and on an iPad in landscape and portrait
(`apple/ConnectiPhone/UITests/`).
