import ConnectCore

/// The interface type of a network path (`NWPath`), as the app reads it.
public struct PathSample: Sendable, Equatable {
    public let satisfied: Bool
    public let wired: Bool
    public let wifi: Bool
    public let cellular: Bool

    public init(satisfied: Bool, wired: Bool = false, wifi: Bool = false, cellular: Bool = false) {
        self.satisfied = satisfied
        self.wired = wired
        self.wifi = wifi
        self.cellular = cellular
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

/// `NWPathMonitor` reports many updates that are not a change of network (the same interface
/// again, a path losing and regaining connectivity, interface details). `set_network` is a network
/// change to the core (a rejoin while live), so it is called only when the interface type changes
/// (Task 6 review carry-over).
public struct NetworkPathPolicy: Sendable {
    public private(set) var reported: NetworkKind?

    public init() {}

    /// The kind to report for `sample`, or nil when nothing changed.
    public mutating func update(_ sample: PathSample) -> NetworkKind? {
        guard let kind = sample.kind, kind != reported else { return nil }
        reported = kind
        return kind
    }
}
