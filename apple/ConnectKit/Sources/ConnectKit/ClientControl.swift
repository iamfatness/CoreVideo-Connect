import ConnectCore

/// What the app drives on a `ConnectClient` (the UniFFI object), as a protocol so the audio
/// session logic and the join flow are tested with a fake, and Debug builds run UI fixtures on a
/// preview client. `ConnectClient` conforms as generated.
public protocol ClientControl: AnyObject {
    func joinGuest(code: String, name: String, rejoin: String?)
    func input(e: PanelInput)
    func setMic(available: Bool)
    func setNetwork(kind: NetworkKind)
    func networkChanged()
    func audioInterrupted(began: Bool)
    func routeChanged(route: Route, lostPrevious: Bool)
    func leave()
}

extension ConnectClient: ClientControl {}
