import ConnectCore
import Foundation

/// The member's comms preferences on this device (`UserDefaults`), as the web panel keeps them:
/// `connect.ear` (`both|left|right`, the web's key and values, default Both), `connect.sidetone`
/// (a level in dB; absent = off) and `connect.torch` (the tally torch, off by default).
public enum CommsPrefs {
    public static let earKey = "connect.ear"
    public static let sidetoneKey = "connect.sidetone"
    public static let torchKey = "connect.torch"
    /// Sidetone levels the panel offers (the core caps sidetone at 0 dB).
    public static let sidetoneRange: ClosedRange<Float> = -40...0
    /// The level sidetone starts at when switched on.
    public static let sidetoneDefaultDb: Float = -20

    public static func ear(_ d: UserDefaults) -> Ear {
        Ear(stored: d.string(forKey: earKey)) ?? .both
    }

    public static func setEar(_ e: Ear, _ d: UserDefaults) {
        d.set(e.stored, forKey: earKey)
    }

    /// The sidetone level, nil when off (absent, not a number or not finite).
    public static func sidetoneDb(_ d: UserDefaults) -> Float? {
        guard let n = d.object(forKey: sidetoneKey) as? NSNumber else { return nil }
        return clampSidetone(n.floatValue)
    }

    /// Stores a level (clamped), or removes the key (off) for nil or a non-finite level.
    public static func setSidetoneDb(_ db: Float?, _ d: UserDefaults) {
        if let v = db.flatMap(clampSidetone) {
            d.set(v, forKey: sidetoneKey)
        } else {
            d.removeObject(forKey: sidetoneKey)
        }
    }

    public static func torch(_ d: UserDefaults) -> Bool {
        d.bool(forKey: torchKey)
    }

    public static func setTorch(_ on: Bool, _ d: UserDefaults) {
        d.set(on, forKey: torchKey)
    }

    private static func clampSidetone(_ v: Float) -> Float? {
        guard v.isFinite else { return nil }
        return min(max(v, sidetoneRange.lowerBound), sidetoneRange.upperBound)
    }
}

extension Ear {
    /// Both, Left, Right: the picker's order.
    public static let all: [Ear] = [.both, .left, .right]

    /// The `connect.ear` value (the web's).
    public var stored: String {
        switch self {
        case .both: return "both"
        case .left: return "left"
        case .right: return "right"
        }
    }

    public init?(stored: String?) {
        switch stored {
        case "both": self = .both
        case "left": self = .left
        case "right": self = .right
        default: return nil
        }
    }

    /// The picker's label.
    public var label: String {
        switch self {
        case .both: return "Both"
        case .left: return "Left"
        case .right: return "Right"
        }
    }
}

/// When the tally torch is lit: on program only, only when the member switched it on, and only
/// while the app is in the foreground (spec 7: "optional torch flash on program").
public enum TorchPolicy {
    public static func lit(tally: Tally?, enabled: Bool, foreground: Bool) -> Bool {
        enabled && foreground && tally == .program
    }
}
