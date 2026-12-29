import ConnectCore
import Foundation

/// The signed-in person (phase 2 plan Task 11): the sign-in card or Your shows, over the app session
/// in the Keychain (`AppSignIn`). As the web's signed-in pages: a session the Worker says is gone
/// (`fetch_me` SignedOut, a client `Stopped { SignedOut }`) or past its life is deleted and the
/// sign-in card shows; an outage keeps the session ("Server unavailable"); sign out deletes the
/// session first, then tells the Worker. Guest rejoin credentials are never touched.
@MainActor
public final class Account: ObservableObject {
    public enum Stage: Equatable, Sendable {
        case signIn
        case shows
    }

    public enum Status: Equatable, Sendable {
        /// "Sign-in failed" (the card's title, as the web).
        case signInFailed
        /// "Server unavailable".
        case unavailable
        /// "Signed out": a signed-in join was refused because the session is gone (web: the
        /// "Signed out" card leading to Sign in). Shown once; the next sign-in clears it.
        case signedOut
    }

    /// Your shows is asked again this often while it is on screen (web `ME_REFRESH_VISIBLE_MS`).
    public static let refreshInterval: Duration = .seconds(10)

    @Published public private(set) var stage: Stage
    @Published public private(set) var personName: String
    @Published public private(set) var me: Me?
    @Published public private(set) var status: Status?
    @Published public private(set) var signingIn = false

    private let signer: AppSignIn
    private let now: () -> Date
    private var session: AppSession?
    /// Bumped whenever the session ends or a join starts: a `fetch_me` answer from before is dropped.
    private var generation = 0

    public init(signIn: AppSignIn, now: @escaping () -> Date = Date.init) {
        signer = signIn
        self.now = now
        let stored = SessionStore(signIn.store).load()
        if let s = stored, Double(s.expiresAt) > now().timeIntervalSince1970 {
            session = s
            stage = .shows
            personName = s.personName
        } else {
            if stored != nil { SessionStore(signIn.store).clear() }
            stage = .signIn
            personName = ""
        }
    }

    /// The app session for `join_signed_in`, nil when signed out.
    public var appSession: String? { session?.session }

    /// The Worker origin of the session.
    public var origin: URL { signer.origin }

    public func signIn(_ provider: Provider) async {
        guard !signingIn, stage == .signIn else { return }
        if status == .signedOut { status = nil }
        signingIn = true
        defer { signingIn = false }
        do {
            let s = try await signer.start(provider: provider)
            session = s
            personName = s.personName
            me = nil
            status = nil
            stage = .shows
            generation += 1
            await refresh()
        } catch AppSignInError.cancelled {
            // The card stays as it was.
        } catch AppSignInError.unavailable {
            status = .unavailable
        } catch {
            status = .signInFailed
        }
    }

    /// Asks the Worker for Your shows once.
    public func refresh() async {
        guard stage == .shows, let s = session else { return }
        guard Double(s.expiresAt) > now().timeIntervalSince1970 else {
            sessionEnded()
            return
        }
        let gen = generation
        do {
            let m = try await signer.api.fetchMe(signer.origin.absoluteString, s.session)
            guard gen == generation, session?.session == s.session else { return }
            me = m
            personName = m.personName
            status = nil
        } catch AccountError.SignedOut {
            guard gen == generation, session?.session == s.session else { return }
            sessionEnded()
        } catch {
            guard gen == generation, session?.session == s.session else { return }
            status = .unavailable
        }
    }

    /// Asks every `refreshInterval` until cancelled (the view's task: on screen and in the
    /// foreground, not while a join is in flight).
    public func refreshWhileVisible(
        sleep: (Duration) async throws -> Void = { try await Task.sleep(for: $0) }
    ) async {
        while !Task.isCancelled {
            await refresh()
            do {
                try await sleep(Self.refreshInterval)
            } catch {
                return
            }
        }
    }

    /// A join started: an answer still in flight must not change the page.
    public func cancelPendingRefresh() {
        generation += 1
    }

    /// The session is gone (the Worker said so, or a client stopped with `SignedOut`): the
    /// Keychain item is deleted and the sign-in card shows, with "Signed out" when `signedOut` (a
    /// join was refused).
    public func sessionEnded(signedOut: Bool = false) {
        SessionStore(signer.store).clear()
        session = nil
        me = nil
        status = signedOut ? .signedOut : nil
        stage = .signIn
        generation += 1
    }

    /// Sign out: the Keychain item goes first, then `sign_out` (the Worker revokes the grant). The app
    /// is signed out whatever the Worker answers.
    public func signOut() async {
        let s = session
        sessionEnded()
        personName = ""
        if let s {
            try? await signer.api.signOut(signer.origin.absoluteString, s.session)
        }
    }
}
