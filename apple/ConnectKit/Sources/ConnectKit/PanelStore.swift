import ConnectCore
import Foundation

/// The panel and the client state for the UI: the `ClientListener` a `ConnectClient` is made with.
///
/// The core calls the listener on its own `cc-client` thread (never a real-time one); every
/// callback hops to the main actor through the main queue, so the UI sees them in the order the
/// core sent them.
@MainActor
public final class PanelStore: ObservableObject {
    /// The latest panel snapshot (nil before the first one).
    @Published public private(set) var panel: PanelSnapshot?
    /// The client's state. A new store reads `.stopped(.left)` (idle) until the first join.
    @Published public private(set) var state: ClientState
    /// A guest join minted a rejoin credential `(code, rejoin)`: keep it (Keychain) and pass it to
    /// the next `joinGuest` with that code.
    public var rejoinHandler: ((String, String) -> Void)?

    public init(state: ClientState = .stopped(reason: .left), panel: PanelSnapshot? = nil) {
        self.state = state
        self.panel = panel
    }
}

extension PanelStore: ClientListener {
    public nonisolated func onState(state: ClientState) {
        DispatchQueue.main.async {
            MainActor.assumeIsolated { self.state = state }
        }
    }

    public nonisolated func onPanel(panel: PanelSnapshot) {
        DispatchQueue.main.async {
            MainActor.assumeIsolated { self.panel = panel }
        }
    }

    public nonisolated func onRejoin(code: String, rejoin: String) {
        DispatchQueue.main.async {
            MainActor.assumeIsolated { self.rejoinHandler?(code, rejoin) }
        }
    }
}
