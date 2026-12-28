import ConnectCore

/// A guest join, in the order the core needs (Review Focus 1): whether the mic may be used goes to
/// the core first, so a member whose permission is denied joins listen-only (talk keys disabled,
/// still hearing); then the audio session and unit start; then the join. The Comms ear and the
/// sidetone level reach the core first of all, so the first audio is already in the chosen ear.
@MainActor
public enum JoinFlow {
    public static func joinGuest(
        _ link: GuestLink, name: String, rejoin: String?, micPermission: MicPermission,
        ear: Ear = .both, sidetoneDb: Float? = nil,
        audio: AudioSessionCoordinator, client: ClientControl
    ) {
        client.setEar(ear: ear)
        client.setSidetoneDb(db: sidetoneDb)
        audio.start(micPermission: micPermission)
        client.joinGuest(code: link.code, name: name, rejoin: rejoin)
    }
}
