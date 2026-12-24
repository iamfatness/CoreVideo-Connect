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

Calls (since Task 7 fix round 2) lie in a **call bar** fixed over the foot of the page (shadow above,
at most 40% of the screen; its measured height, which grows with a second call, is the grid's
bottom padding, so the last strip always scrolls clear of it), so a
call starting or ending moves no strip and no key (owner rule; `comms.spec.ts` checks every strip's
and key's box before, while ringing, in the call and after, desktop and phone).

The **dock** (items 1-2, and on a phone the compact Keys row) is sticky: it never scrolls out of
view, so an open mic, an alert or a ringing call is always on screen, on a phone too. It is capped at
half the screen height (it scrolls inside itself past that); on phones and short (landscape) screens
the call row is one compact line with 48 px keys (Hang up shows its icon only).

1. **Top bar** (surface, 1 px bottom rule): brand mark and show name; the member's name; keyboard
   legend (`1`-`9` Talk, `⇧` Latch, `Esc` Off); Comms ear chip (headphones icon and a compact Both / Left / Right
   segmented radio group, the same per-device setting as the join card, switched live); mic chip (mic name and a live level meter, or "Listen only" in
   the alert colour); link chip (control round trip in ms, or "Offline"); Leave.
   While any key is on, a full-width **live bar** covers the top bar: inverse colours, mic icon,
   "Mic on", the keyed channel names joined with " + ", the mic meter and an **Off** button (44 px)
   that drops every talk key and call key at once (also `Esc`).
2. **Alert bars** (only when needed, under the top bar, tinted with the alert colour): one line of
   status and one action.
3. **Crew row**: label "Crew", then one pill per other person on the show (green dot, name); a pill
   calls that person. It scrolls with the grid and stays in the page while calls exist (phase 1:
   controllers' Mic off keys live on it); the call rows go into the call bar (see States); the in-call
   talk key is a full talk key (96 px, 72 px on a phone), blue (the call colour, R38),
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
| Join | Card: brand row, title, Name field, Mic select with level meter, Headphones select (where the browser can route output), Comms ear (three-way segmented radio group, Both by default, remembered on the device), Join. Phones (480 px and under): 16 px gutters, 20 px card padding, the mic meter under its select | "CoreVideo Connect", "Join", "Name", "Mic", "Headphones", "Comms ear", "Both", "Left", "Right", "Join" |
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
| Incoming call | Call row in the call bar, tinted blue (the call colour), phone icon rings; a two-tone ring every 2 s on the panel's output device; the tab title reads `Call · <name> · …` (`Call · …` when the name is unknown); both stop on answer, decline, end or after 30 s. If the browser will not play the ring (no gesture on the page yet), the call row pulses blue and the title flips between `Call · <name>` and the full title | caller name, "Answer", "Decline" |
| Calling | Call row | name, "Calling", "Hang up" |
| In call | Call row with a clock and a full-size talk key (`` ` ``) | name, `m:ss`, "Talk" / "Talking" / "Latched", "Hang up" |
| Listen only (no mic or permission denied) | Mic chip in the alert colour; alert bar; talk keys dashed and disabled with a crossed mic | "Listen only", "Mic blocked" / "No mic", "Allow mic" |
| Connection lost | Alert bar; panel desaturated; link chip "Offline"; every key released | "Reconnecting · attempt N", "Retry now" |
| Media never connected (node's 20 s limit) | Alert bar, no automatic retry | "Audio did not connect", "Retry" |
| Reconnect refused | Alert bar | "Link used up", "Link not valid", "Retry"; "Not on this show" (no action: Leave) |
| Signed out (signed-in reconnect after sign-out) | Alert bar, no automatic retry | "Signed out", "Sign in" |
| Sign-in card / failed | Card with two equal buttons (see "Signed-in joins") | "Sign in" / "Sign-in failed", "Google", "Microsoft" |
| Your shows | Top bar with name and Sign out; one row per show (see "Signed-in joins") | "Your shows", "Live", next time, "Join", "No shows", "Sign out", "Sign-out failed" |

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

Phase 1 Task 7 (plan `2026-12-24-connect-phase1-manage-features.md`), with the Task 7 review fixes
and controller rulings R37-R41 (2026-12-24). Mockup states "Producer", "Talent on air", "Tally
preview", "Tally no signal" and "Mic killed" in `mockups/direction-a.html`; the real panel's
screenshots of every state (desktop and phone, light and dark, each axe-checked) are in
`target/e2e-browser/shots/` after `npx playwright test` (the CI `e2e-browser` artifact).

The rules of Direction A hold: activity is the brightest thing on screen (a lit key, a glowing strip,
the tally frame, the talent's IFB chip, a transmitting person's pill), everything merely "on" is a
tint, and nothing a person keys ever moves. New rows exist exactly when the member has the grant, so
they are laid out once at join and never appear or vanish with activity; states change colour and
text in place, and the transient alerts (mic killed, IFB in the ear) sit where nothing below moves.

### Colour roles

| Colour | Means | Used for |
| --- | --- | --- |
| Red (`--tally-pgm`) | On air | Tally program frame and chip only |
| Alert (`--bad`) | Something is wrong or was done to you | Alert bars, kill bar, "No source", "Mic blocked", a refused Call key |
| Green (`--tally-pvw`, `--ok`) | Preview; healthy | Tally preview; small health signs only: online dots, the feed's live dot, the link chip, meters |
| Blue (`--call`, hue 250) | A private call | Call row, ring, Answer, the in-call talk key (R38; it was green) |
| Violet (`--ifb`, hue 300) | IFB | IFB keys, the talent's IFB chip, "Duck" |
| Ink, dashed | No data | Tally "No signal" (R39: never red) |
| Channel colours | Channels and feeds | Strips, feed cards, the Reply key's target |

### Layout

Order under the dock: crew row, **Keys** row, **Feeds** row, channel grid. On a phone the Keys row
moves into the dock (below).

- **Crew row**: now always in the page, also while a call or a ring exists (the call rows go into
  the call bar over the foot of the page), so a controller's Mic off keys are always there. A pill **lights** (inverse
  colours, like the live bar) while that person transmits (talk, IFB or all-talk), for everyone.
- **Keys row** (label "Keys"; present when the member may talk on any channel, has all-talk, or may
  key an IFB). Talk-class keys, 196-300 x 72 px, icon left, key cap top right:
  - **Reply**: second line is the bound target, "<name> · <channel>" (or "<name> · Call"); "—" with
    no target (dashed, disabled). Outlined in the target channel's colour, filled while held. A
    target whose session has left shows the channel alone and still replies there.
  - **All talk**: ink outline (it is every channel, so it has no channel colour), filled while on.
    Guarded: hold only; a tap never latches it; Shift+A (or Space/Enter on the focused key) latches
    on purpose. Strips light at every listener, as any talker's do.
  - **IFB keys**, one per IFB the member may key, in show order: the talent's name large (the person
    the operator looks for), the IFB's name under it; IFB colour. Lit (glow and border) while someone
    else keys the same IFB. **Hold only** (R40): a tap never latches an IFB; Shift+key (or
    Space/Enter on the focused key) latches on purpose.
- **Phone dock keys** (R37; widths up to 720 px, and landscape phones by height up to 520 px, as
  the compact call row): when the member has Reply, All talk or IFB keys, the Keys row rides in the
  sticky dock as compact 48 px keys, 3 columns on a portrait phone (more in landscape, Reply takes
  two), at most two rows (it scrolls inside itself past that). Names wrap (up to three lines), never
  truncated (checked with seven IFBs to long names); icons, key caps and the second text line are
  hidden, except the Reply target, which replaces the word "Reply" once there is one. The dock stays
  at most half the screen in portrait and landscape.
- **Feeds row** (label "Feeds"; one card per feed the member may hear or publish, 340 px, full width
  on a phone): programme icon in the feed colour, name, status at the right ("Live" with a green
  dot; "No source" in the alert colour with a hollow dot, dashed card border and a grey icon; for the
  publisher "Sending" / "No audio"); listen row (headphone toggle, level -60..+6 dB, pan L..R with
  its value "L 40" / "C" / "R 40"); for the publisher an input select ("Default" and the inputs), a
  **Publish** toggle (filled in the feed colour while publishing) and, while publishing, the input's
  level meter. Beside Publish: "In use" when another session holds the feed, "Input blocked" when
  the browser refuses the input, "No input" when there is none or it cannot be sent. While an IFB is
  keyed into this member's ear each listened feed shows a "Duck" badge.
- **Tally edge** (members bound to a tally PIN): program = red, preview = green (broadcast
  standard; the tally page's red / yellow preview / green off-air scheme is deliberately not
  copied). A 6 px frame inside the viewport, above everything, never catching the pointer, plus a
  top-bar chip right after the member's name: "On air" (solid red) or "Preview" (solid green).
  "No signal" is a neutral chip, ink text with a dashed ink border and a hollow dot, no frame (R39:
  red only ever means on air): a colour is never shown from stale data (nor after a lost link).
  Clear shows nothing but keeps the chip's slot, so the top bar never reflows.
- **IFB ear** (talent): a solid IFB-colour chip "IFB" with the names talking into the ear, beside
  the tally chip, while any IFB to this member is keyed.
- **Call signal**: a "Call" key (flash icon, 28 px) on the talker line of every strip the member may
  talk on (in the header it truncated strip names). Pressed: the key fills for 3 s and every Call key
  holds off 3 s (the node takes one per 3 s per member); if the node still refuses it
  (`RateLimited`, another device of the same member) the key shows dashed in the alert colour, never
  "sent". Received (R41): the tone plays once (three beeps, 1760 Hz, on the panel's output, unlike
  the two-tone call ring), the strip flashes 3 s (channel colour, 2 Hz; a steady tint under reduced
  motion), then **holds** a steady 30% tint and a 3 px channel border, the talker line reading
  "Call · <name>" when nobody talks, until the recipient acknowledges: a click on the strip, or
  talking on that channel (its key, Shift-latch, its hotkey, or a Reply on it).
- **Mic kill** (controllers): each crew pill gets a joined, quiet "Mic off" key (it turns to the
  alert colour on hover), always present, calls or not; the pill itself lights while the person
  transmits, and the Mic off key is outlined in the alert colour for 3 s after the kill lands. The
  killed member gets the **kill bar** over the top bar (like the live bar: nothing moves): solid
  alert colour, crossed mic, "Mic off · <controller>", "OK". Every key is already off; the bar stays
  until the member presses any key or OK. A press inside the node's 500 ms guard is cleared again by
  the node's repeated `MicKilled`, which shows the bar again.
- **Update required**: an alert bar with "Reload" when the node refuses the protocol version (and
  the join card says "Update required" with "Reload").

Phone: the tally and IFB chips share the brand line (a fixed 34 px line; the show name truncates),
so the top bar stays two lines whatever their state; the IFB chip drops the names; the crew
"Mic off" keys are the icon alone; feed cards are full width.

### States and copy (phase 1)

| State | What shows | Copy |
| --- | --- | --- |
| Feed live | Card status, green dot | feed name, "Live" |
| Feed without a source | Dashed card, hollow alert dot | "No source" |
| Publishing | Publish filled, input meter, status | "Publish", "Sending" / "No audio" |
| Feed held by another session | Beside Publish | "In use" |
| Feed input refused / missing | Beside Publish | "Input blocked" / "No input" |
| Talent, IFB in the ear | IFB chip (solid), "Duck" on listened feeds | "IFB", names, "Duck" |
| Tally program / preview | 6 px frame and chip | "On air" / "Preview" |
| Tally no signal | Neutral dashed chip, no frame | "No signal" |
| Tally clear | Nothing (slot kept) | none |
| Reply | Key with its target | "Reply", "<name> · <channel>" / "—" |
| All talk | Key; live bar | "All talk" |
| IFB key | One key per IFB | talent name, IFB name |
| Call signal sent | Call key filled 3 s | "Call" |
| Call signal refused (rate limited) | Call key dashed, alert colour | "Call" |
| Call signal received | Strip flashes 3 s and the tone, then holds until clicked or talked on | "Call · <name>" |
| Someone transmits | Their crew pill lit | name |
| Controller | Mic off key on each crew pill, calls or not | "Mic off" |
| Mic killed | Kill bar over the top bar | "Mic off · <controller>", "OK" |
| Protocol refused | Alert bar | "Update required", "Reload" |

The live bar lists everything keyed: "All talk + Production + IFB Eva Lind + <call peer>".

### Keyboard map (phase 1)

Never an F-key and never a phase 0 key (1-9, 0, -, =, Backquote, Esc, Shift).

| Key | Does |
| --- | --- |
| R | Reply: hold talks to the bound target; a tap under 260 ms latches that channel's key, as on its strip |
| A | All talk, held only; Shift+A latches (and unlatches) |
| Z X C V B N M | IFB keys 1-7 in the member's IFB order (the bottom letter row from the left, under the resting left hand); held only, Shift latches (and unlatches) |
| Esc | Off: also drops IFB, all-talk and reply keys |

### Behaviour notes

- The feed uplink's encoding stays inactive until a track is published: an idle but active second
  audio sender made Chrome's voice arrive with some bursts weak or smeared (root cause unknown; see
  `web/src/net/session.ts`). `feeds.spec.ts` proves a panel that publishes and talks at once is
  heard on 15 of 15 bursts.
- One publish change at a time; a replaced capture is always stopped; a failed capture or track
  switch says why and never leaves a capture running. After a reconnect the panel re-publishes its
  feed; if the node still holds it for the old session (`Busy`) it retries once after 1 s.

### Comms-domain check (Task 7 step 8, after fix round 1)

Judged against RTS / Clear-Com / Riedel keypanel function, not look:

- IFB to the right talent in under a second: the key is named by the talent, has a fixed hotkey,
  and is always on screen (a fixed row on a desktop, the sticky dock on a phone). Hold only, like a
  panel's IFB key, so a tap never leaves a talent's ear open.
- A killed mic is unmistakable to its owner: a solid alert bar covers the top bar ("Mic off ·
  <controller>"), every key drops and the live bar goes. The controller sees the target's pill go
  dark, then the Mic off key outlined for 3 s; the kill is reachable during calls and rings.
- Tally across a desk: a 6 px full-viewport frame and a labelled chip; "No signal" is neutral, never
  a colour. Calls are blue, so green on screen is only tally preview or a small health sign.
- A feed that lost its source: dashed card, "No source" in the alert colour, within the node's 3 s
  liveness rule.
- Reply shows its bound target before it is pressed and keys exactly that target until released.
  All-talk and IFB cannot latch by accident.
- Call signal: a keypanel's call light holds until answered; here the strip holds until clicked or
  talked on, after a 3 s flash and one tone.

## Signed-in joins (signed-in joins plan Task 6)

Crew sign in with their CoreVideo account (Google or Microsoft, through Manage) at `/` and land on
their shows. Guests keep `/j#<code>`; the guest join card gains a quiet "Sign in" action under Join.

- **Sign-in card** (`/`, signed out): the join card's frame (brand row, title "Sign in") and two
  equal buttons, "Google" and "Microsoft" (links to `/auth/signin?provider=…`, straight to that
  provider). **Failed sign-in** (`/signin/failed`): the same card titled "Sign-in failed" in the
  alert colour; the two buttons are the retry. No other copy.
- **Your shows** (`/`, signed in): the top bar holds the brand mark, the person's name and "Sign out"
  (text kept on phones too: on a shared machine it must be findable). Under the title "Your shows",
  one row per show in the Worker's order: live first, then scheduled by start, then the rest.
  - Live: a 2 px inverse-ink border, an inverse "Live" tag with a small health dot (live is the
    inverse ink, as the live bar: never red, which is tally program and alerts) and the large Join
    (68 px, 60 px on a phone, inverse fill) on the right. A crew member at call time sees tonight's
    show as the first, boldest row and joins in one tap.
  - Scheduled and open (from 2 h before the start): its next time ("Wed 24 Dec, 10:30") and an
    outlined Join (48 px).
  - Not open: its next time, or nothing when unscheduled; the name in the second ink; no Join.
  - The org name sits on each row only when the person is in more than one org.
  - Empty: "No shows". A failed sign-out stays on the page with "Sign-out failed" (the page never
    looks signed out while the session lives).
  - Every Join is named for screen readers ("Join Harbour Lights Live"); while one is in flight it
    reads "Joining" and the others are disabled. The page asks the Worker again every 10 s while it is
    visible (30 s hidden) and at once when the tab becomes visible or focused, so a show that opens or
    goes live gets its Join without a reload. Only the latest answer counts, and none once a Join
    started: a late answer never replaces the panel.
  - Three live shows, their Joins and Sign out fit a 360 × 740 phone without scrolling (a11y spec).
- **Signed-in panel**: the same panel; the top bar shows the person's name, on phones too
  (truncated). Leave returns to Your shows (still signed in). Sign-out (here or in another tab) never touches a connected panel; a
  reconnect is a new join, and once signed out it stops with the alert bar "Signed out" and a
  "Sign in" action instead of Retry. "Not on this show" stops it with no action (retrying cannot
  succeed; Leave is in the top bar).
- Joining from Your shows: "Starting" as for guests; "Signed out" (Sign in) and "Not on this show"
  (Back) as state cards; "Server error" / "No connection" / "Server unavailable" as a status line on
  Your shows; "Not started" and "Show full" as state cards with "Try again".
- The mic is asked for once Your shows is up (not on the sign-in card), so Join goes straight to a
  panel that can talk.

### Comms-domain check (Task 6 step 7)

Judged as a comms engineer at call time, a crew member on a phone:

- Tonight's show in one tap: sign-in lands on Your shows with the live show first, the boldest row
  and the largest key on screen; Join goes straight to the panel (the mic was asked for on Your
  shows), so the next press is a talk key. Up to three live shows and Sign out fit a 360 px phone
  without scrolling.
- Live from later at a glance: live rows carry a 2 px inverse border, the inverse "Live" tag and the
  filled Join; an open scheduled show has an outlined Join and its time; a later show has its time,
  a second-ink name and no Join. Colour never carries it alone (tag, border, key size, label).
- Another org's show: never listed unless the person is crew there; when the person is in more than
  one org every row names its org, so two orgs' same-named shows are told apart.
- Shared venue machine: Sign out stays labelled on phones; a failed sign-out says so and the page does
  not pretend to be signed out; the next person signs in and sees only their own shows.
- Never on air: signing out (here or in another tab) leaves a connected panel talking; only its next
  reconnect stops, with "Signed out" and Sign in on the alert bar.
- Recorded, not fixed: times follow the browser's locale (12 h in en-US); Your shows refreshes every
  10 s while visible, so a show that opens may take up to 10 s to show its Join.
