import ConnectCore
import CryptoKit
import Foundation
import Security

#if canImport(AuthenticationServices)
import AuthenticationServices
#endif

/// The sign-in providers (Manage straight to that provider, as the web's two buttons).
public enum Provider: String, CaseIterable, Sendable {
    case google
    case microsoft

    public var label: String {
        switch self {
        case .google: return "Google"
        case .microsoft: return "Microsoft"
        }
    }
}

public enum AppSignInError: Error, Equatable, Sendable {
    /// The person closed the sign-in sheet.
    case cancelled
    /// The provider or Manage refused, the callback was not this sign-in's (state), or the app code
    /// was refused.
    case failed
    /// The Worker could not be reached or answered something else.
    case unavailable
}

/// The system's web sign-in sheet (`ASWebAuthenticationSession`), as a protocol so the flow is
/// tested with a fake and the Debug UI fixtures run without a network.
@MainActor
public protocol WebAuthenticating: AnyObject {
    /// Opens `url` and returns the https callback URL (`callbackHost` + `callbackPath`) that
    /// completed this session. Throws `AppSignInError.cancelled` when the person cancels.
    func authenticate(url: URL, callbackHost: String, callbackPath: String) async throws -> URL
}

/// Where the app session is kept: the Keychain (`KeychainStore`), never UserDefaults.
public protocol SecretStore: Sendable {
    func set(_ value: String, account: String) throws
    func get(account: String) throws -> String?
    func delete(account: String) throws
}

extension KeychainStore: SecretStore {}

/// The core's account calls (`redeem_app_code`, `fetch_me`, `sign_out`), injectable for tests.
public struct AccountAPI: Sendable {
    public var redeem: @Sendable (_ origin: String, _ code: String, _ verifier: String) async throws -> AppSession
    public var fetchMe: @Sendable (_ origin: String, _ appSession: String) async throws -> Me
    public var signOut: @Sendable (_ origin: String, _ appSession: String) async throws -> Void

    public init(
        redeem: @escaping @Sendable (_ origin: String, _ code: String, _ verifier: String) async throws -> AppSession,
        fetchMe: @escaping @Sendable (_ origin: String, _ appSession: String) async throws -> Me,
        signOut: @escaping @Sendable (_ origin: String, _ appSession: String) async throws -> Void
    ) {
        self.redeem = redeem
        self.fetchMe = fetchMe
        self.signOut = signOut
    }

    public static let live = AccountAPI(
        redeem: { origin, code, verifier in
            try await ConnectCore.redeemAppCode(origin: origin, code: code, verifier: verifier)
        },
        fetchMe: { origin, session in
            try await ConnectCore.fetchMe(origin: origin, appSession: session)
        },
        signOut: { origin, session in
            try await ConnectCore.signOut(origin: origin, appSession: session)
        })
}

/// Every description of an app session leaves the session out (the generated record's default
/// would print the bearer credential): `print`, interpolation, `String(reflecting:)`, `dump`.
extension AppSession: CustomStringConvertible, CustomDebugStringConvertible, CustomReflectable {
    public var description: String {
        "AppSession(session: <redacted>, personName: \(personName), expiresAt: \(expiresAt))"
    }

    public var debugDescription: String { description }

    public var customMirror: Mirror {
        Mirror(self, children: ["session": "<redacted>", "personName": personName, "expiresAt": expiresAt])
    }
}

/// The app session in the Keychain (account `app-session`): the session, the person's name and its
/// absolute end, as one JSON item. Never logged; nothing of it is written anywhere else.
public struct SessionStore: Sendable {
    let store: SecretStore

    public init(_ store: SecretStore) {
        self.store = store
    }

    public func save(_ s: AppSession) throws {
        let json: [String: Any] = ["session": s.session, "person_name": s.personName, "expires_at": s.expiresAt]
        let data = try JSONSerialization.data(withJSONObject: json)
        guard let text = String(data: data, encoding: .utf8) else { throw AppSignInError.failed }
        try store.set(text, account: AppSignIn.account)
    }

    /// The stored session, nil when there is none; a malformed item is deleted.
    public func load() -> AppSession? {
        guard let text = (try? store.get(account: AppSignIn.account)) ?? nil else { return nil }
        guard let data = text.data(using: .utf8),
            let o = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any],
            let session = o["session"] as? String, !session.isEmpty,
            let name = o["person_name"] as? String,
            let expires = (o["expires_at"] as? NSNumber)?.uint64Value
        else {
            clear()
            return nil
        }
        return AppSession(session: session, personName: name, expiresAt: expires)
    }

    public func clear() {
        try? store.delete(account: AppSignIn.account)
    }
}

/// The app's own sign-in (spec decision 10, Worker `src/web/auth.ts` app branch): a PKCE S256
/// round trip through Manage in the system's web sign-in sheet, the https callback
/// `https://connect.corevideo.io/app/signed-in?code=&state=` checked against this sign-in's state
/// before any redeem, then `redeem_app_code` and the session into the Keychain. Driven from the main
/// actor (`start`).
public final class AppSignIn {
    public static let origin = LinkPolicy.productionOrigin
    public static let callbackHost = "connect.corevideo.io"
    public static let callbackPath = "/app/signed-in"
    /// The Keychain account of the app session.
    public static let account = "app-session"

    let origin: URL
    let api: AccountAPI
    let store: SecretStore
    private let web: WebAuthenticating
    private let random: (Int) throws -> [UInt8]
    private var inFlight = false

    @MainActor
    public init(
        origin: URL = AppSignIn.origin,
        web: WebAuthenticating,
        api: AccountAPI = .live,
        store: SecretStore = KeychainStore(),
        random: @escaping (Int) throws -> [UInt8] = AppSignIn.secureRandom
    ) {
        self.origin = origin
        self.web = web
        self.api = api
        self.store = store
        self.random = random
    }

    /// Signs in with `provider` and stores the session. Throws `AppSignInError`.
    @MainActor
    public func start(provider: Provider) async throws -> AppSession {
        guard !inFlight else { throw AppSignInError.failed }
        inFlight = true
        defer { inFlight = false }

        let verifier = try secret()
        let state = try secret()
        let url = try Self.signInURL(
            origin: origin, provider: provider, challenge: Self.challenge(verifier: verifier), state: state)
        let callback = try await web.authenticate(url: url, callbackHost: Self.callbackHost, callbackPath: Self.callbackPath)
        // The state is checked before anything else is read from the callback.
        let code = try Self.code(from: callback, state: state)

        let session: AppSession
        do {
            session = try await api.redeem(origin.absoluteString, code, verifier)
        } catch let e as AccountError {
            switch e {
            case .InvalidCode, .SignedOut: throw AppSignInError.failed
            case .Unavailable, .Network: throw AppSignInError.unavailable
            }
        } catch {
            throw AppSignInError.unavailable
        }
        do {
            try SessionStore(store).save(session)
        } catch {
            // Not kept, so not left live at the Worker either.
            try? await api.signOut(origin.absoluteString, session.session)
            throw AppSignInError.failed
        }
        return session
    }

    // MARK: - PKCE, state and the callback

    /// `base64url(SHA256(verifier))` (RFC 7636 S256).
    public static func challenge(verifier: String) -> String {
        base64url(Data(SHA256.hash(data: Data(verifier.utf8))))
    }

    /// `count` bytes from `SecRandomCopyBytes`.
    public static func secureRandom(_ count: Int) throws -> [UInt8] {
        var bytes = [UInt8](repeating: 0, count: count)
        let st = bytes.withUnsafeMutableBytes { SecRandomCopyBytes(kSecRandomDefault, count, $0.baseAddress!) }
        guard st == errSecSuccess else { throw AppSignInError.failed }
        return bytes
    }

    /// An `/app/signed-in` URL, on any host: it never opens the app outside its own sign-in session
    /// (not an applink), so one that arrives anyway (a pasted or opened link) is ignored.
    public static func isStrayCallback(_ url: URL) -> Bool {
        var path = url.path
        while path.count > 1 && path.hasSuffix("/") { path.removeLast() }
        return path == callbackPath
    }

    /// A 43-character base64url secret (32 random bytes), as the Worker requires for the state and
    /// the verifier.
    private func secret() throws -> String {
        let bytes = try random(32)
        guard bytes.count == 32 else { throw AppSignInError.failed }
        return Self.base64url(Data(bytes))
    }

    static func signInURL(origin: URL, provider: Provider, challenge: String, state: String) throws -> URL {
        var c = URLComponents()
        c.scheme = origin.scheme
        c.host = origin.host
        c.port = origin.port
        c.path = "/auth/signin"
        c.queryItems = [
            URLQueryItem(name: "provider", value: provider.rawValue),
            URLQueryItem(name: "app", value: "1"),
            URLQueryItem(name: "app_challenge", value: challenge),
            URLQueryItem(name: "app_state", value: state),
        ]
        guard let url = c.url else { throw AppSignInError.failed }
        return url
    }

    /// The app code of this sign-in's callback. Exactly one state equal to `state` (compared in
    /// constant time over equal lengths) before anything else; then `error` fails, else exactly one
    /// well-formed code.
    static func code(from url: URL, state: String) throws -> String {
        guard url.scheme?.lowercased() == "https", url.host?.lowercased() == callbackHost, url.port == nil,
            url.user == nil, url.password == nil, isStrayCallback(url),
            let c = URLComponents(url: url, resolvingAgainstBaseURL: false), c.fragment == nil
        else { throw AppSignInError.failed }
        let items = c.queryItems ?? []
        let states = items.filter { $0.name == "state" }
        guard states.count == 1, let got = states[0].value, sameSecret(got, state) else {
            throw AppSignInError.failed
        }
        if items.contains(where: { $0.name == "error" }) { throw AppSignInError.failed }
        let codes = items.filter { $0.name == "code" }
        guard codes.count == 1, let code = codes[0].value, isSecret(code) else { throw AppSignInError.failed }
        return code
    }

    /// Equal strings, without returning early on the first differing byte.
    static func sameSecret(_ a: String, _ b: String) -> Bool {
        let x = Array(a.utf8)
        let y = Array(b.utf8)
        guard x.count == y.count else { return false }
        var diff: UInt8 = 0
        for i in 0..<x.count { diff |= x[i] ^ y[i] }
        return diff == 0
    }

    static func isSecret(_ s: String) -> Bool {
        s.utf8.count == 43
            && s.utf8.allSatisfy { b in
                (b >= 0x41 && b <= 0x5A) || (b >= 0x61 && b <= 0x7A) || (b >= 0x30 && b <= 0x39) || b == 0x2D || b == 0x5F
            }
    }

    static func base64url(_ d: Data) -> String {
        d.base64EncodedString()
            .replacingOccurrences(of: "+", with: "-")
            .replacingOccurrences(of: "/", with: "_")
            .replacingOccurrences(of: "=", with: "")
    }
}

#if canImport(AuthenticationServices)
/// `ASWebAuthenticationSession` with the https callback `connect.corevideo.io/app/signed-in`
/// (Associated Domains `webcredentials:`), sharing Safari's cookies
/// (`prefersEphemeralWebBrowserSession = false`: the Manage and provider sign-ins carry over).
@available(iOS 17.4, macOS 14.4, *)
@MainActor
public final class SystemWebAuthenticator: NSObject, WebAuthenticating, ASWebAuthenticationPresentationContextProviding {
    private let anchor: @MainActor () -> ASPresentationAnchor
    private var session: ASWebAuthenticationSession?

    public init(anchor: @escaping @MainActor () -> ASPresentationAnchor) {
        self.anchor = anchor
    }

    public func authenticate(url: URL, callbackHost: String, callbackPath: String) async throws -> URL {
        guard session == nil else { throw AppSignInError.failed }
        return try await withCheckedThrowingContinuation { (cont: CheckedContinuation<URL, Error>) in
            MainActor.assumeIsolated { self.begin(url: url, callbackHost: callbackHost, callbackPath: callbackPath, cont) }
        }
    }

    private func begin(url: URL, callbackHost: String, callbackPath: String, _ cont: CheckedContinuation<URL, Error>) {
        let once = Once(cont)
        let s = ASWebAuthenticationSession(url: url, callback: .https(host: callbackHost, path: callbackPath)) {
            [weak self] url, error in
            let result: Result<URL, Error>
            if let url {
                result = .success(url)
            } else if let e = error as? ASWebAuthenticationSessionError, e.code == .canceledLogin {
                result = .failure(AppSignInError.cancelled)
            } else {
                result = .failure(AppSignInError.failed)
            }
            DispatchQueue.main.async {
                MainActor.assumeIsolated {
                    self?.session = nil
                    once.resume(result)
                }
            }
        }
        s.prefersEphemeralWebBrowserSession = false
        s.presentationContextProvider = self
        session = s
        if !s.start() {
            session = nil
            once.resume(.failure(AppSignInError.failed))
        }
    }

    public nonisolated func presentationAnchor(for session: ASWebAuthenticationSession) -> ASPresentationAnchor {
        MainActor.assumeIsolated { anchor() }
    }

    /// The continuation resumed at most once (the completion and a failed start both end it).
    @MainActor
    private final class Once {
        private var cont: CheckedContinuation<URL, Error>?

        init(_ cont: CheckedContinuation<URL, Error>) {
            self.cont = cont
        }

        func resume(_ r: Result<URL, Error>) {
            cont?.resume(with: r)
            cont = nil
        }
    }
}
#endif
