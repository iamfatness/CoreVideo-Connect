import ConnectCore

/// A guest join, in the order the core needs (Review Focus 1): whether the mic may be used goes to
/// the core first, so a member whose permission is denied joins listen-only (talk keys disabled,
/// still hearing); then the audio session and unit start; then the join.
@MainActor
public enum JoinFlow {
    public static func joinGuest(
        _ link: GuestLink, name: String, rejoin: String?, micPermission: MicPermission,
        audio: AudioSessionCoordinator, client: ClientControl
    ) {
        audio.start(micPermission: micPermission)
        client.joinGuest(code: link.code, name: name, rejoin: rejoin)
    }
}
