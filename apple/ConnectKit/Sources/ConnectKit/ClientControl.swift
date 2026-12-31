import ConnectCore

/// What the app drives on a `ConnectClient` (the UniFFI object), as a protocol so the audio
/// session logic and the join flow are tested with a fake, and Debug builds run UI fixtures on a
/// preview client. `ConnectClient` conforms as generated.
public protocol ClientControl: AnyObject {
    func joinGuest(code: String, name: String, rejoin: String?)
    /// Joins `show` with the app session (Task 11; every reconnect places again with it).
    func joinSignedIn(appSession: String, show: String)
    func input(e: PanelInput)
    func setMic(available: Bool)
    /// The Comms ear (Both, or the whole output folded to one ear).
    func setEar(ear: Ear)
    /// Sidetone level in dB, nil = off (the core applies it on headset routes only).
    func setSidetoneDb(db: Float?)
    func setNetwork(kind: NetworkKind)
    func networkChanged()
    func audioInterrupted(began: Bool)
    func routeChanged(route: Route, lostPrevious: Bool)
    func leave()
    /// Probe mode (Task 12): the mic replaced by the probe, `talkChannel` latched; only while live.
    func probeStart(talkChannel: UInt16?)
    /// Leaves probe mode (the latch goes, the mic comes back); the run's report, nil when none ran.
    func probeStop() -> ProbeReport?
}

extension ConnectClient: ClientControl {}
