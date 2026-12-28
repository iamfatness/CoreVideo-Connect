import ConnectCore

/// A network path (`NWPath`), as the app reads it.
public struct PathSample: Sendable, Equatable {
    public let satisfied: Bool
    public let wired: Bool
    public let wifi: Bool
    public let cellular: Bool
    /// The path's interfaces (`NWPath.availableInterfaces`: name and index), in order.
    public let interfaces: [String]
    /// The path's gateways (`NWPath.gateways`), in order.
    public let gateways: [String]

    public init(
        satisfied: Bool, wired: Bool = false, wifi: Bool = false, cellular: Bool = false,
        interfaces: [String] = [], gateways: [String] = []
    ) {
        self.satisfied = satisfied
        self.wired = wired
        self.wifi = wifi
        self.cellular = cellular
        self.interfaces = interfaces
        self.gateways = gateways
    }

    /// The core's network kind (wired Ethernet first), nil when the path has no connectivity.
    public var kind: NetworkKind? {
        guard satisfied else { return nil }
        if wired { return .wired }
        if wifi { return .wiFi }
        if cellular { return .cellular }
        return .other
    }
}

/// What a path update means to the core.
public enum PathChange: Sendable, Equatable {
    /// The interface type changed: `set_network(kind)` (the jitter floor, and a network change).
    case kind(NetworkKind)
    /// The same interface type, but a different path: connectivity came back after a gap, or the
    /// interface or its gateway changed (another Wi-Fi network, a new lease): `network_changed()`.
    case changed
}

/// `NWPathMonitor` reports many updates that change nothing (the same path again). `set_network` is
/// deduplicated by interface type (Task 6 review carry-over) and real changes of the same type go to
/// `network_changed` (the core debounces them into one rejoin, and only while live).
public struct NetworkPathPolicy: Sendable {
    public private(set) var reported: NetworkKind?
    private var lost = false
    private var interfaces: [String] = []
    private var gateways: [String] = []

    public init() {}

    /// What `sample` changed, or nil when nothing did.
    public mutating func update(_ sample: PathSample) -> PathChange? {
        guard let kind = sample.kind else {
            lost = reported != nil
            return nil
        }
        defer {
            lost = false
            interfaces = sample.interfaces
            gateways = sample.gateways
        }
        if kind != reported {
            reported = kind
            return .kind(kind)
        }
        if lost || sample.interfaces != interfaces || sample.gateways != gateways {
            return .changed
        }
        return nil
    }

    /// Applies `sample` to the client: `set_network` or `network_changed`, or nothing.
    public mutating func apply(_ sample: PathSample, to client: ClientControl?) {
        switch update(sample) {
        case .kind(let k)?: client?.setNetwork(kind: k)
        case .changed?: client?.networkChanged()
        case nil: break
        }
    }
}
