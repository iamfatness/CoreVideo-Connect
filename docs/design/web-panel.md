# Web panel design: Direction A "Running lights"

Owner pick from the Task 9 design round (three directions, 2026-12-19). The real panel in `web/`
follows this document; the mockup it came from is `mockups/direction-a.html` (open it in a browser,
use the state switcher bottom right) with screenshots `mockups/a-*.png`.

Product notes the mockups were built against: crews glance at the panel between other tasks, often
in a dark control room, sometimes on a phone in a venue; guests join from a link with no account. A
crew member must find and key the right channel in under a second without looking twice. Every
assigned channel is visible at once, with no group paging.

## Principles

- Glanceable first: talk state and activity readable from across a desk.
- Every channel at once.
- Big, unambiguous talk keys; a live mic is never subtle.
- Loud failure: connection and mic problems are shown, not hidden.
- No explanatory UI copy (owner rule): labels, values, actions and status only. No subtitles,
  helper sentences, reassurance lines or descriptions of how things work. A status line a person
  acts on is fine and stays short.
- Colour is never the only carrier: every strip has its number and name, talk state has a label.

## Layout

Desktop (wider than 1100 px). The phase 1 rows (Keys, Feeds), the tally edge and the pro keys are
under "Phase 1 additions" at the end.

The **dock** (items 1-2, plus the call rows while a call exists) is sticky: it never scrolls out of
view, so an open mic, an alert or a ringing call is always on screen, on a phone too. It is capped at
half the screen height (it scrolls inside itself past that); on phones and short (landscape) screens
the call row is one compact line with 48 px keys (Hang up shows its icon only).

1. **Top bar** (surface, 1 px bottom rule): brand mark and show name; the member's name; keyboard
   legend (`1`-`9` Talk, `⇧` Latch, `Esc` Off); mic chip (mic name and a live level meter, or "Listen only" in
   the alert colour); link chip (control round trip in ms, or "Offline"); Leave.
   While any key is on, a full-width **live bar** covers the top bar: inverse colours, mic icon,
   "Mic on", the keyed channel names joined with " + ", the mic meter and an **Off** button (44 px)
   that drops every talk key and call key at once (also `Esc`).
2. **Alert bars** (only when needed, under the top bar, tinted with the alert colour): one line of
   status and one action.
3. **Crew row**: label "Crew", then one pill per other person on the show (green dot, name); a pill
   calls that person. It scrolls with the grid. While a call exists, call rows take its place inside
   the dock (see States); the in-call talk key is a full talk key (96 px, 72 px on a phone), green,
   with the `` ` `` key cap.
4. **Channel grid**: 6 columns of tiles (2 rows for 12 channels), 12 px gaps.

Tile, top to bottom:

- header: strip number badge in the channel colour, channel name, key cap (`1`-`9`, `0`, `-`, `=`);
- talker line: the names of the others talking on the channel;
- the talk key (a muted channel-colour outline at rest, "TALK"; filled in the channel colour while
  on, with "Talking" or "Latched" under it); a listen-only assign has no talk key, its listen row
  sits at the foot of the tile;
- listen row: headphone toggle (a channel-colour tint and icon while listening, crossed out when
  off) and the level slider (-60 to +6 dB, filled to the level in a muted channel colour).

Activity is the brightest thing on the panel. Solid channel colour is kept for the strip badge, your
own live key and talkers: while anyone talks on a channel its tile **glows** (the background mixes
in the channel colour, 42% light, 55% dark) and gets a 3 px channel-colour border. Everything that
is merely "on" at rest (listening, levels, idle talk keys) is tinted, not filled. A channel that is
not being listened to dims its name and talker line and glows at only 8%.

Mid widths (721-1100 px): 4 columns, keyboard legend hidden.

Phone (720 px and below, container query; 390 px reference with no horizontal scroll): the top bar
wraps (brand on its own line, then mic chip, link chip, Leave as an icon); member name and keyboard
legend hidden; tiles in 2 columns with 72 px talk keys; key caps hidden; the call row's buttons
fill the width (48 px tall; the call talk key 72 px, full width).

## Colour, type, shape

- Tokens in OKLCH on `:root`, light and dark (dark follows `prefers-color-scheme`; `data-theme`
  forces either). Ground, surface, raise, line, three inks, inverse, ok / warn / bad.
- Channel colour: the hue of the show's `#rrggbb` colour at the theme's lightness and chroma
  (`oklch(from <colour> 50%/76% 0.16/0.15 h)`; light is 50%, not the mockup's 56%, so small labels on a filled key pass AA), so every channel reads at the same weight; text on
  it uses `--on-ch`. Browsers without relative colour syntax use the show's colour as is.
- Type: Barlow (400-700) for text and numbers (tabular), Barlow Semi Condensed (600-700) for show
  name, channel names, talk keys and big states. Self-hosted (`@fontsource`), no font CDN.
- Radii: tiles 14 px, keys 10 px, chips and buttons 8 px, pills 20 px. Focus ring 3 px in the
  inverse ink, 2 px offset.
- Motion: background and border transitions of 60-150 ms; the incoming-call phone icon rings
  (only without `prefers-reduced-motion: reduce`).

## Keyboard map

| Key | Strip |
| --- | --- |
| `1`-`9` (top row or numpad) | strips 1-9 |
| `0` | strip 10 |
| `-` | strip 11 |
| `=` | strip 12 |

- Hold: momentary talk while the key is down.
- Shift+key: latch; Shift+key again unlatches.
- A tap shorter than 260 ms latches (keys and pointer alike); pressing a latched key unlatches it.
- Strips are positions in the show's channel order, not channel ids.
- On the focused talk key, Space or Enter toggles the latch.
- Window blur or a hidden tab releases momentary keys; latches stay.
- Keys are ignored while typing in a text field.
- `Esc`: **Off**, every talk key (held or latched) and every call key off at once; works anywhere,
  even in a text field.
- `` ` `` (Backquote, left of `1`): talk on the active private call; hold talks, a tap under 260 ms
  latches, as on the strips. Not a channel key, so it never collides with strips 1-12.

Pointer and touch: press and hold talks, a tap under 260 ms latches, a press on a latched key
unlatches. Talk keys suppress text selection, the context menu and scrolling while pressed.

## States and copy

| State | What shows | Copy |
| --- | --- | --- |
| Join | Card: brand row, title, Name field, Mic select with level meter, Headphones select (where the browser can route output), Join | "CoreVideo Connect", "Join", "Name", "Mic", "Headphones", "Join" |
| Join, mic blocked | Mic field shows status and an action | "Mic blocked" / "No mic", "Allow mic" |
| Joining | Join button busy | "Joining" (or "Busy" while rate limited) |
| Starting (node booting, Worker 202) | Card: big state, progress toward the usual minute, elapsed clock, "~1:00" | "Starting" |
| Not started (still booting after 3 minutes) | Big state and retry | "Not started", "Try again" |
| At capacity (Worker 503, node `show_full`) | Big state and retry (no retry loop) | "Show full", "Try again" |
| Link problems | Big state | "Link not valid", "Link used up", "No link", "Not on this show" |
| Join errors the person can retry | Status line on the join card | "Name not accepted", "No connection", "Server error", "Server unavailable", "Join refused" |
| Panel idle | Top bar, crew row, grid | "Talk", "Crew" |
| Talkers active | Tiles glow, talker names on the strip | names |
| My key on | Live bar over the top bar; my talk key filled | "Mic on", channel names, "Talking" / "Latched", "Off" |
| Incoming call | Call row in the dock, tinted green, phone icon rings; a two-tone ring every 2 s on the panel's output device; the tab title reads `Call · <name> · …` (`Call · …` when the name is unknown); both stop on answer, decline, end or after 30 s. If the browser will not play the ring (no gesture on the page yet), the call row pulses green and the title flips between `Call · <name>` and the full title | caller name, "Answer", "Decline" |
| Calling | Call row | name, "Calling", "Hang up" |
| In call | Call row with a clock and a full-size talk key (`` ` ``) | name, `m:ss`, "Talk" / "Talking" / "Latched", "Hang up" |
| Listen only (no mic or permission denied) | Mic chip in the alert colour; alert bar; talk keys dashed and disabled with a crossed mic | "Listen only", "Mic blocked" / "No mic", "Allow mic" |
| Connection lost | Alert bar; panel desaturated; link chip "Offline"; every key released | "Reconnecting · attempt N", "Retry now" |
| Media never connected (node's 20 s limit) | Alert bar, no automatic retry | "Audio did not connect", "Retry" |
| Reconnect refused | Alert bar | "Link used up", "Link not valid", "Not on this show", "Retry" |

Errors are distinct: a node's "media did not connect" (UDP blocked) is not a lost connection, and
neither is a refused link.

## Behaviour that shapes the design

- Talk gating, client side (Gate 1): the mic track is enabled only while a talk key is down or
  latched or a call key is down. The meter in the mic chip reads a clone of the mic, so it moves
  while the sent track is off.
- Losing the control socket or the media releases every key and call at once; reconnecting goes
  back through the Worker (1, 2, 4, 8, then every 10 s) and keeps the operator's listens and levels.
  Reconnects (and reloads in the same tab) rejoin with the `rejoin` credential from the first join,
  so a one-use link is not used up by them.
- In a tab holding a rejoin credential the name bound at the first join is used; an edited name in the
  join form is ignored until a fresh link is opened.
- Moving a level slider never switches listening on.
- A `Draining` refusal from the node sends the client back to the Worker once, which places the show
  on another node.
- The guest code lives only in the link's fragment (`/j#<code>`) and is posted in a JSON body; it is
  never put in a URL path or query.

## Deviations from the mockup

- The join card's title is "Join": the show name is not known before the Worker places the guest,
  and the guest's role (shown under the show name in the mockup) is not in the join token.
- The top bar shows the member's name and, since phase 1, its role ("Kim Hale · Producer").
- Strips 10-12 have key caps (`0`, `-`, `=`; owner ruling after the round).
- Crew pills have no role line and every pill is online (the roster lists live sessions only).
- "At capacity" shows no seat count: the Worker's 503 carries none.
- The tile glow is static: on (full mix) while anyone talks on the channel, off otherwise. The mockup
  moved it with the talker's level, but the node sends only who is talking (`Talking`), not a
  per-channel level, in phase 0 (controller ruling: static glow accepted for phase 0).
- The Headphones select starts with "Default" (the system output).
- Offline, the panel is desaturated only; the mockup also faded it to 62% opacity, which took labels
  below AA contrast (axe).
- The in-call row has a hold-to-talk key (the node carries call audio only while the call key is
  down).

### Comms fixes after the first critique (2026-12-23, `comms-ui-critique.md` phase 0 items)

These change Direction A on purpose; each answers a way a live operator gets hurt:

- **Sticky dock** (top bar and live bar, alert bars, call rows). The mockup's header scrolled away;
  on a phone the 12 strips are about 3.5 screens, so a latched key became a hidden open mic and a
  ringing call went unseen.
- **Off in the live bar, and `Esc`.** One move to be sure you are off air; the mockup needed one
  unlatch per key. Pro panels have the same kill.
- **Incoming call rings** (WebAudio two-tone, on the chosen output, set before playback and moved if
  the output changes mid-ring) **and flags the tab title**. The mockup's only cue was a small rotating
  icon, which an operator watching a camera never sees. Browsers hold audio until the page has had a
  gesture, so the ring's audio unlocks on the first pointer or key press (the Join click counts);
  after a reload or an automatic rejoin with no gesture yet, the call row pulses and the title flips
  instead (colour only, no motion under reduced-motion).
- **Compact call row on phones and short screens, dock capped at half the screen.** A full 72 px
  call key plus the top bar took a third of a portrait phone and most of a landscape one.
- **Full-size call talk key with a hotkey** (`` ` ``). The mockup's call key was a small button
  with no key; during a private call it is the key pressed most.
- **Quiet at rest, bright on activity.** Listening (the normal state) is a tint, not a solid block;
  idle talk-key outlines and level fills are muted; the talker glow is stronger (42% / 55%, 3 px
  border). In the mockup 36 always-on saturated controls out-shone the glow.
- **No "LISTEN" plate.** A 96 px dead box on listen-only assigns read as a disabled button; the
  listen row stays.

## Phase 1 additions: feeds, IFB, tally, pro keys

Phase 1 Task 7 (plan `2026-12-24-connect-phase1-manage-features.md`). Mockup states "Producer",
"Talent on air" and "Mic killed" in `mockups/direction-a.html`; the real panel's screenshots of every
state (desktop and phone, light and dark, each axe-checked) are in `target/e2e-browser/shots/` after
`npx playwright test` (the CI `e2e-browser` artifact).

The rules of Direction A hold: activity is the brightest thing on screen (a lit key, a glowing strip,
the tally frame, the talent's IFB chip), everything merely "on" is a tint, and nothing a person keys
ever moves. New rows exist exactly when the member has the grant, so they are laid out once at join
and never appear or vanish with activity; states change colour and text in place, and the two
alerts that come and go (mic killed, IFB in the ear) sit where nothing below them moves.

### Layout

Order under the dock: crew row, **Keys** row, **Feeds** row, channel grid.

- **Keys row** (label "Keys"; present when the member may talk on any channel, has all-talk, or may
  key an IFB). Talk-class keys, 196 x 72 px (2 per row, 64 px tall, on a phone), icon left, key cap
  top right:
  - **Reply**: second line is the bound target, "<name> · <channel>" (or "<name> · Call"); "—" with
    no target (dashed, disabled). Outlined in the target channel's colour, filled while held. A
    target whose session has left shows the channel alone and still replies there.
  - **All talk**: ink outline (it is every channel, so it has no channel colour), filled while on.
    Guarded: hold only; a tap never latches it; Shift+A (or Space/Enter on the focused key) latches
    on purpose. Strips light at every listener, as any talker's do.
  - **IFB keys**, one per IFB the member may key, in show order: the talent's name large (the person
    the operator looks for), the IFB's name under it; IFB colour (violet, hue 300, at the theme's
    channel lightness). Lit (glow and border) while someone else keys the same IFB.
- **Feeds row** (label "Feeds"; one card per feed the member may hear or publish, 340 px, full width
  on a phone): programme icon in the feed colour, name, status at the right ("Live" with a green
  dot; "No source" in the alert colour with a hollow dot, dashed card border and a grey icon; for the
  publisher "Sending" / "No audio"); listen row (headphone toggle, level -60..+6 dB, pan L..R with
  its value "L 40" / "C" / "R 40"); for the publisher an input select ("Default" and the inputs)
  and a **Publish** toggle (filled in the feed colour while publishing; "In use" when another
  session holds the feed). While an IFB is keyed into this member's ear each listened feed shows a
  "Duck" badge (IFB colour).
- **Tally edge** (members bound to a tally PIN): program = red, preview = green (broadcast
  standard; the tally page's red / yellow preview / green off-air scheme is deliberately not
  copied). A 6 px frame inside the viewport, above everything, never catching the pointer, plus a
  top-bar chip right after the member's name: "On air" (solid red) or "Preview" (solid green).
  "No signal" is the chip outlined and dashed in the alert colour, no frame: a colour is never
  shown from stale data (nor after a lost link). Clear shows nothing but keeps the chip's slot, so
  the top bar never reflows.
- **IFB ear** (talent): a solid IFB-colour chip "IFB" with the names talking into the ear, beside
  the tally chip, while any IFB to this member is keyed.
- **Call signal**: a "Call" key (flash icon, 30 px) in the header of every strip the member may talk
  on. Pressed: the key fills for 3 s and every Call key holds off 3 s (the node takes one per 3 s per
  member). Received: the strip flashes (channel colour, 2 Hz, 3 s; under reduced motion a steady
  50% tint) with a 3 px channel border, the talker line reads "Call · <name>" when nobody is
  talking, and a three-beep 1760 Hz tone plays on the panel's output (unlike the two-tone call ring).
- **Mic kill** (controllers): each crew pill gets a joined "Mic off" key; it fills in the alert
  colour while that person transmits (talk, IFB or all-talk) and is outlined for 3 s after the kill
  lands. The killed member gets the **kill bar** over the top bar (like the live bar: nothing
  moves): solid alert colour, crossed mic, "Mic off", the controller's name, "OK". Every key is
  already off; the bar stays until the member presses any key or OK. A press inside the node's
  500 ms guard is cleared again by the node's repeated `MicKilled`, which shows the bar again.
- **Update required**: an alert bar with "Reload" when the node refuses the protocol version (and
  the join card says "Update required" with "Reload").

Phone: the tally and IFB chips share the brand line (a fixed 34 px line; the show name truncates),
so the top bar stays two lines whatever their state; the IFB chip drops the names; the crew
"Mic off" keys are the icon alone; the Keys row is two columns; feed cards are full width.

### States and copy (phase 1)

| State | What shows | Copy |
| --- | --- | --- |
| Feed live | Card status, green dot | feed name, "Live" |
| Feed without a source | Dashed card, hollow alert dot | "No source" |
| Publishing | Publish filled; status | "Publish", "Sending" / "No audio" |
| Feed held by another session | Beside Publish | "In use" |
| Talent, IFB in the ear | IFB chip (solid), "Duck" on listened feeds | "IFB", names, "Duck" |
| Tally program / preview | 6 px frame and chip | "On air" / "Preview" |
| Tally no signal | Dashed alert chip, no frame | "No signal" |
| Tally clear | Nothing (slot kept) | none |
| Reply | Key with its target | "Reply", "<name> · <channel>" / "—" |
| All talk | Key; live bar | "All talk" |
| IFB key | One key per IFB | talent name, IFB name |
| Call signal sent / received | Call key filled 3 s / strip flashes 3 s and the tone | "Call", "Call · <name>" |
| Controller | Mic off key on each crew pill | "Mic off" |
| Mic killed | Kill bar over the top bar | "Mic off", controller name, "OK" |
| Protocol refused | Alert bar | "Update required", "Reload" |

The live bar lists everything keyed: "All talk + Production + IFB Eva Lind + <call peer>".

### Keyboard map (phase 1)

Never an F-key and never a phase 0 key (1-9, 0, -, =, Backquote, Esc, Shift).

| Key | Does |
| --- | --- |
| R | Reply: hold talks to the bound target; a tap under 260 ms latches that channel's key, as on its strip |
| A | All talk, held only; Shift+A latches (and unlatches) |
| Z X C V B N M | IFB keys 1-7 in the member's IFB order (the bottom letter row from the left, under the resting left hand); hold talks, a tap latches, Shift latches |
| Esc | Off: also drops IFB, all-talk and reply keys |

### Comms-domain check (Task 7 step 8)

Judged against RTS / Clear-Com / Riedel keypanel function, not look:

- IFB to the right talent in under a second: the key is named by the talent, sits in a fixed row
  above the grid, and has a fixed hotkey; on a desktop the whole panel is on one screen.
  Recorded for the owner: on a phone the Keys row scrolls with the grid (the sticky dock holds only
  the top bar, alerts and calls), so a producer on a phone scrolls up to reach IFB.
- A killed mic is unmistakable to its owner: a solid alert bar covers the top bar with the
  controller's name, every key drops and the live bar goes; the controller sees the target's pill
  key go dark (it lights only while the target transmits), then an outline for 3 s.
- Tally across a desk: a 6 px full-viewport frame and a labelled chip; "No signal" is never a
  colour. Tally green and the call row's green share a hue family; they differ by place (a frame
  round the whole screen against a row in the dock) and by label. Recorded for the owner: the tally
  green could be pushed further from the ok green.
- A feed that lost its source: dashed card, "No source" in the alert colour, within the node's 3 s
  liveness rule.
- Reply shows its bound target before it is pressed and keys exactly that target until released,
  as a keypanel's reply does. All-talk cannot latch by accident.
- Call signal: strip flash and a distinct tone, as a keypanel's call light and tone.
