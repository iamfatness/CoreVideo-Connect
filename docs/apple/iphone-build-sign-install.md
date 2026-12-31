# Build, sign and install the iPhone app

For the owner, on their own Mac. Nothing in the repo or in CI signs: Xcode's automatic signing makes
the certificate and the provisioning profile on this Mac only. Never export them into the repo or CI.

1. Install Xcode 26.6 from the App Store (the version CI builds with: the `iPhone app compiles`
   job prints it in its "Install toolchain" step), open it once and let it install its components.
   Install Rust with rustup (https://rustup.rs). Install Homebrew (https://brew.sh), then
   `brew install xcodegen`: needed only to regenerate the Xcode project after changing
   `apple/ConnectiPhone/project.yml` (CI uses XcodeGen 2.49.1).
2. Clone the repo and build the core: `git clone https://github.com/iamfatness/CoreVideo-Connect.git`,
   `cd CoreVideo-Connect`, then `apple/scripts/build-core.sh` (about 10 minutes the first time).
3. In Xcode, open Settings → Accounts and sign in with the Apple ID of team 42394L3353 (John Wallace).
   The team is already set in `apple/ConnectiPhone/Config/Base.xcconfig`.
4. Open `apple/ConnectiPhone/ConnectiPhone.xcodeproj`. Select the ConnectiPhone target, open
   Signing & Capabilities and leave "Automatically manage signing" on (Xcode makes the certificate
   and profile on this Mac only; never export them into the repo or CI).
5. Connect the iPhone with a cable and tap Trust on the iPhone. On the iPhone open Settings →
   Privacy & Security → Developer Mode, turn it on, and restart the iPhone when asked.
6. In Xcode, pick the iPhone as the run destination and press Run.
7. On first launch, allow the microphone and local network access.
8. Sign in with Google or Microsoft (the Manage sign-in opens in the system sheet; the sheet's
   https callback needs the apple-app-site-association file, step 10), then tap JOIN on a show in
   Your shows. Or join with a guest link from Manage: open the link on the iPhone (it opens the app
   once universal links work, step 10) or paste it into Guest link on the sign-in card, tap JOIN,
   enter a name, tap JOIN.
9. TestFlight: in Xcode choose Product → Archive, then Distribute App → App Store Connect → Upload.
   The App Store Connect app record uses the bundle ID `io.corevideo.connect`. Export compliance is
   answered in `Info.plist` (`ITSAppUsesNonExemptEncryption` = NO: the app uses encryption only
   through standard protocols, HTTPS/TLS and DTLS-SRTP, which is exempt), so App Store Connect does
   not ask on each upload; if it asks for the record once, give the same answer.
10. Universal links work only after the Worker's apple-app-site-association file is deployed, and
    Apple's CDN can take hours to fetch it. Until then, for a Debug build: copy
    `apple/ConnectiPhone/Config/Local.xcconfig.example` to `apple/ConnectiPhone/Config/Local.xcconfig`
    (it sets `CONNECT_ASSOCIATED_DOMAIN_MODE = ?mode=developer`, appended to both associated-domain
    entries), and on the iPhone turn on Settings → Developer → Associated Domains Development. Release
    builds ignore it.
11. Signed-in sessions end after 12 hours unused or 7 days: the app shows the sign-in card (or, in a
    show, "Signed out" with Sign in). Sign out is in Your shows' top bar and in the panel's Settings
    sheet; it keeps guest-link rejoins.
12. Troubleshooting: "Untrusted Developer" on first launch: on the iPhone open Settings → General →
    VPN & Device Management and trust the developer app. Build errors about `ConnectCoreFFI` or
    missing bindings after pulling: the core is stale; run `apple/scripts/build-core.sh` again.
13. Latency acceptance (plan Task 13): run the lab from `tools/lan-lab/README.md` with a **Debug**
    build from Xcode (a Release build accepts only `connect.corevideo.io` links), join the lab's link,
    then panel Settings → Probe. Pass/fail is **only** the paired result from
    `connect-probe pair`, both directions: **p95 ≤ 75 ms end to end and missed ≤ 10%**. On the wired
    rig (Ethernet hub and wired headset) the Probe report reads **Jitter p95 20.0 ms**: that is the
    expected steady state (a drain to the 10 ms wired floor underruns on the next pop, so the target
    sits at 20), not a fault, and it is already inside the measured latency. Expect about 65-73 ms
    p95 on that basis. If the p95 is over 75, stop and bring the numbers to the owner; the first lever
    is "drop a quiet frame only when the next is buffered" in the core's jitter buffer and playout.
    Probe is in every build today and latches the chosen channel with test chirps on air: it must be
    gated (Debug only, or a confirmation naming the channel) before any crew build.
