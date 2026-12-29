import ConnectCore
import CryptoKit
import Foundation
import XCTest

@testable import ConnectKit

/// The app's own sign-in (phase 2 plan Task 11): PKCE S256 from 32 random bytes, the state checked
/// before any redeem, the session in the Keychain only, and the account stages over it (Your shows,
/// an expired or revoked session back to the sign-in card, sign out).
@MainActor
final class AppSignInTests: XCTestCase {
    // MARK: - PKCE and the sign-in URL

    func testChallengeIsS256OfVerifier() async throws {
        // RFC 7636 appendix B.
        XCTAssertEqual(
            AppSignIn.challenge(verifier: "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM")

        let rig = SignInRig()
        rig.web.reply = .echoState(code: SignInRig.code)
        _ = try await rig.signIn.start(provider: .google)

        let url = try XCTUnwrap(rig.web.urls.first)
        let q = SignInRig.query(url)
        let verifier = try XCTUnwrap(rig.api.redeemed.first?.verifier)
        XCTAssertEqual(verifier.count, 43, "verifier = 32 bytes, base64url without padding")
        XCTAssertTrue(verifier.allSatisfy { $0.isLetter || $0.isNumber || $0 == "-" || $0 == "_" })
        let digest = SHA256.hash(data: Data(verifier.utf8))
        let expected = Data(digest).base64EncodedString()
            .replacingOccurrences(of: "+", with: "-")
            .replacingOccurrences(of: "/", with: "_")
            .replacingOccurrences(of: "=", with: "")
        XCTAssertEqual(q["app_challenge"], [expected])
        XCTAssertFalse(url.absoluteString.contains(verifier), "the verifier never leaves the app")
        // The verifier and the state come from the random source (32 bytes each), and differ.
        XCTAssertEqual(rig.randomCalls, [32, 32])
        XCTAssertNotEqual(q["app_state"], [verifier])
    }

    func testSignInURLIsTheAppRoundTrip() async throws {
        let rig = SignInRig()
        rig.web.reply = .echoState(code: SignInRig.code)
        _ = try await rig.signIn.start(provider: .microsoft)

        let url = try XCTUnwrap(rig.web.urls.first)
        XCTAssertEqual(url.scheme, "https")
        XCTAssertEqual(url.host, "connect.corevideo.io")
        XCTAssertEqual(url.path, "/auth/signin")
        let q = SignInRig.query(url)
        XCTAssertEqual(q["provider"], ["microsoft"])
        XCTAssertEqual(q["app"], ["1"])
        XCTAssertEqual(q["app_state"]?.first?.count, 43)
        XCTAssertEqual(q["app_challenge"]?.first?.count, 43)
        XCTAssertEqual(rig.web.callbacks.first?.host, "connect.corevideo.io")
        XCTAssertEqual(rig.web.callbacks.first?.path, "/app/signed-in")
    }

    func testSecureRandomIsFresh() throws {
        let a = try AppSignIn.secureRandom(32)
        let b = try AppSignIn.secureRandom(32)
        XCTAssertEqual(a.count, 32)
        XCTAssertEqual(b.count, 32)
        XCTAssertNotEqual(a, b)
    }

    // MARK: - The callback

    func testStateMismatchNeverRedeems() async {
        let cases: [(String, SignInRig.Reply)] = [
            ("another state", .fixed { _ in "https://connect.corevideo.io/app/signed-in?code=\(SignInRig.code)&state=\(SignInRig.otherState)" }),
            ("no state", .fixed { _ in "https://connect.corevideo.io/app/signed-in?code=\(SignInRig.code)" }),
            ("state twice", .fixed { s in "https://connect.corevideo.io/app/signed-in?code=\(SignInRig.code)&state=\(s)&state=\(SignInRig.otherState)" }),
            ("state prefix", .fixed { s in "https://connect.corevideo.io/app/signed-in?code=\(SignInRig.code)&state=\(s.dropLast())" }),
            ("another host", .fixed { s in "https://connect.example.com/app/signed-in?code=\(SignInRig.code)&state=\(s)" }),
            ("another path", .fixed { s in "https://connect.corevideo.io/j?code=\(SignInRig.code)&state=\(s)" }),
            ("http", .fixed { s in "http://connect.corevideo.io/app/signed-in?code=\(SignInRig.code)&state=\(s)" }),
            ("code twice", .fixed { s in "https://connect.corevideo.io/app/signed-in?code=\(SignInRig.code)&code=\(SignInRig.code)&state=\(s)" }),
            ("short code", .fixed { s in "https://connect.corevideo.io/app/signed-in?code=abc&state=\(s)" }),
            ("no code", .fixed { s in "https://connect.corevideo.io/app/signed-in?state=\(s)" }),
            // Fix round 1 (review M2): shapes the code refuses, pinned.
            ("userinfo host", .fixed { s in "https://connect.corevideo.io@evil.example/app/signed-in?code=\(SignInRig.code)&state=\(s)" }),
            ("user and password", .fixed { s in "https://u:p@connect.corevideo.io/app/signed-in?code=\(SignInRig.code)&state=\(s)" }),
            ("user only", .fixed { s in "https://u@connect.corevideo.io/app/signed-in?code=\(SignInRig.code)&state=\(s)" }),
            ("lookalike host", .fixed { s in "https://connect.corevideo.io.evil.example/app/signed-in?code=\(SignInRig.code)&state=\(s)" }),
            ("subdomain host", .fixed { s in "https://x.connect.corevideo.io/app/signed-in?code=\(SignInRig.code)&state=\(s)" }),
            ("extra path", .fixed { s in "https://connect.corevideo.io/app/signed-in/x?code=\(SignInRig.code)&state=\(s)" }),
            ("path prefix", .fixed { s in "https://connect.corevideo.io/app/signed-inx?code=\(SignInRig.code)&state=\(s)" }),
            ("port", .fixed { s in "https://connect.corevideo.io:443/app/signed-in?code=\(SignInRig.code)&state=\(s)" }),
            ("other port", .fixed { s in "https://connect.corevideo.io:8443/app/signed-in?code=\(SignInRig.code)&state=\(s)" }),
            ("fragment", .fixed { s in "https://connect.corevideo.io/app/signed-in?code=\(SignInRig.code)&state=\(s)#x" }),
            ("state in fragment", .fixed { s in "https://connect.corevideo.io/app/signed-in?code=\(SignInRig.code)#state=\(s)" }),
        ]
        for (name, reply) in cases {
            let rig = SignInRig()
            rig.web.reply = reply
            do {
                _ = try await rig.signIn.start(provider: .google)
                XCTFail("\(name): signed in")
            } catch {
                XCTAssertEqual(error as? AppSignInError, .failed, name)
            }
            XCTAssertTrue(rig.api.redeemed.isEmpty, "\(name): redeemed")
            XCTAssertNil(rig.store.items[AppSignIn.account], "\(name): stored a session")
        }
    }

    /// A second `start` while one is open is refused without opening another sheet or redeeming.
    func testSecondStartWhileOneRunsFails() async throws {
        let rig = SignInRig()
        rig.web.reply = .hold
        let signIn = rig.signIn
        let first = Task { @MainActor in try await signIn.start(provider: .google) }
        while rig.web.urls.isEmpty { await Task.yield() }
        do {
            _ = try await rig.signIn.start(provider: .microsoft)
            XCTFail("a second sign-in started")
        } catch {
            XCTAssertEqual(error as? AppSignInError, .failed)
        }
        XCTAssertEqual(rig.web.urls.count, 1, "a second sheet opened")
        XCTAssertTrue(rig.api.redeemed.isEmpty)
        rig.web.release()
        let session = try await first.value
        XCTAssertEqual(session.session, SignInRig.token)
        XCTAssertEqual(rig.api.redeemed.count, 1)
    }

    /// Fix round 1 (review M6): no description of the session prints the token.
    func testSessionDescriptionsNeverPrintTheToken() {
        let s = AppSession(session: SignInRig.token, personName: "Jo Park", expiresAt: 1)
        var dumped = ""
        dump(s, to: &dumped)
        let outs = ["\(s)", String(describing: s), String(reflecting: s), dumped, "\([s])", "\(Optional(s) as Any)"]
        for out in outs {
            XCTAssertFalse(out.contains(SignInRig.token), out)
        }
        XCTAssertTrue(String(describing: s).contains("Jo Park"))
    }

    func testErrorCallbackFails() async {
        let rig = SignInRig()
        rig.web.reply = .fixed { s in "https://connect.corevideo.io/app/signed-in?error=failed&state=\(s)" }
        do {
            _ = try await rig.signIn.start(provider: .google)
            XCTFail("signed in")
        } catch {
            XCTAssertEqual(error as? AppSignInError, .failed)
        }
        XCTAssertTrue(rig.api.redeemed.isEmpty)
    }

    func testCancelIsCancelled() async {
        let rig = SignInRig()
        rig.web.reply = .error(AppSignInError.cancelled)
        do {
            _ = try await rig.signIn.start(provider: .google)
            XCTFail("signed in")
        } catch {
            XCTAssertEqual(error as? AppSignInError, .cancelled)
        }
        XCTAssertTrue(rig.api.redeemed.isEmpty)
    }

    func testRefusedCodeFailsAndOutageIsUnavailable() async {
        let cases: [(AccountError, AppSignInError)] = [
            (.InvalidCode, .failed), (.SignedOut, .failed), (.Network, .unavailable), (.Unavailable, .unavailable),
        ]
        for (thrown, want) in cases {
            let rig = SignInRig()
            rig.web.reply = .echoState(code: SignInRig.code)
            rig.api.redeemError = thrown
            do {
                _ = try await rig.signIn.start(provider: .google)
                XCTFail("signed in")
            } catch {
                XCTAssertEqual(error as? AppSignInError, want, "\(thrown)")
            }
            XCTAssertNil(rig.store.items[AppSignIn.account])
        }
    }

    func testSessionStoredInKeychainAfterRedeem() async throws {
        let rig = SignInRig()
        rig.web.reply = .echoState(code: SignInRig.code)
        let session = try await rig.signIn.start(provider: .google)

        XCTAssertEqual(rig.api.redeemed.first?.code, SignInRig.code)
        XCTAssertEqual(rig.api.redeemed.first?.origin, "https://connect.corevideo.io")
        XCTAssertEqual(session.session, SignInRig.token)
        XCTAssertEqual(session.personName, "Jo Park")
        // The Keychain item (account `app-session`) holds the session; it reads back.
        XCTAssertNotNil(rig.store.items[AppSignIn.account])
        XCTAssertEqual(SessionStore(rig.store).load(), session)
        XCTAssertEqual(rig.store.items.count, 1)
        // Never in UserDefaults.
        let defaults = UserDefaults.standard.dictionaryRepresentation().values.map { "\($0)" }
        XCTAssertFalse(defaults.contains { $0.contains(SignInRig.token) })
    }

    func testStrayCallbackURLs() {
        XCTAssertTrue(AppSignIn.isStrayCallback(URL(string: "https://connect.corevideo.io/app/signed-in?code=\(SignInRig.code)&state=s")!))
        XCTAssertTrue(AppSignIn.isStrayCallback(URL(string: "https://connect.corevideo.io/app/signed-in/")!))
        XCTAssertTrue(AppSignIn.isStrayCallback(URL(string: "https://lab.example/app/signed-in?error=failed")!))
        XCTAssertFalse(AppSignIn.isStrayCallback(URL(string: "https://connect.corevideo.io/j#abcdefghijklmnopqrstuv")!))
    }

    // MARK: - The account

    func testRestoresStoredSessionToShows() async {
        let rig = SignInRig()
        rig.seed(expiresIn: 3600)
        let account = rig.account()
        XCTAssertEqual(account.stage, .shows)
        XCTAssertEqual(account.personName, "Jo Park")
        await account.refresh()
        XCTAssertEqual(rig.api.fetched, [SignInRig.token])
        XCTAssertEqual(account.me?.shows.first?.name, "Harbour Lights Live")
    }

    func testExpiredSessionShowsSignIn() async {
        // The Worker says the session is gone (12 h idle, revoked): the item goes, the sign-in card.
        let rig = SignInRig()
        rig.seed(expiresIn: 3600)
        rig.api.fetchError = .SignedOut
        let account = rig.account()
        await account.refresh()
        XCTAssertEqual(account.stage, .signIn)
        XCTAssertNil(rig.store.items[AppSignIn.account], "the Keychain item was kept")
        XCTAssertNil(account.appSession)
        XCTAssertNil(account.me)
        XCTAssertNil(account.status, "a poll that finds the session gone is not a refused join")
    }

    /// Fix round 1 (review I1): a signed-in join refused as signed out shows "Signed out" on the
    /// sign-in card once; the next sign-in clears it.
    func testSignedOutStopShowsSignedOutOnce() async {
        let rig = SignInRig()
        rig.seed(expiresIn: 3600)
        let account = rig.account()
        account.sessionEnded(signedOut: true)
        XCTAssertEqual(account.stage, .signIn)
        XCTAssertEqual(account.status, .signedOut)
        XCTAssertNil(rig.store.items[AppSignIn.account])
        rig.web.reply = .error(AppSignInError.cancelled)
        await account.signIn(.google)
        XCTAssertNil(account.status, "Signed out stayed after the next sign-in")
    }

    func testStoredSessionPastItsLifeNeverFetches() async {
        let rig = SignInRig()
        rig.seed(expiresIn: -1)
        let account = rig.account()
        XCTAssertEqual(account.stage, .signIn)
        XCTAssertNil(rig.store.items[AppSignIn.account])
        await account.refresh()
        XCTAssertTrue(rig.api.fetched.isEmpty)
    }

    func testMalformedStoredSessionIsDeleted() {
        let rig = SignInRig()
        rig.store.items[AppSignIn.account] = "not json"
        let account = rig.account()
        XCTAssertEqual(account.stage, .signIn)
        XCTAssertNil(rig.store.items[AppSignIn.account])
    }

    func testOutageKeepsTheSession() async {
        let rig = SignInRig()
        rig.seed(expiresIn: 3600)
        rig.api.fetchError = .Network
        let account = rig.account()
        await account.refresh()
        XCTAssertEqual(account.stage, .shows)
        XCTAssertEqual(account.status, .unavailable)
        XCTAssertNotNil(rig.store.items[AppSignIn.account])
        rig.api.fetchError = nil
        await account.refresh()
        XCTAssertNil(account.status)
        XCTAssertNotNil(account.me)
    }

    func testSignInMovesToShowsAndFailureStays() async {
        var rig = SignInRig()
        rig.web.reply = .echoState(code: SignInRig.code)
        var account = rig.account()
        XCTAssertEqual(account.stage, .signIn)
        await account.signIn(.google)
        XCTAssertEqual(account.stage, .shows)
        XCTAssertEqual(account.appSession, SignInRig.token)
        XCTAssertEqual(rig.api.fetched, [SignInRig.token])

        rig = SignInRig()
        rig.web.reply = .fixed { s in "https://connect.corevideo.io/app/signed-in?error=failed&state=\(s)" }
        account = rig.account()
        await account.signIn(.google)
        XCTAssertEqual(account.stage, .signIn)
        XCTAssertEqual(account.status, .signInFailed)

        rig = SignInRig()
        rig.web.reply = .error(AppSignInError.cancelled)
        account = rig.account()
        await account.signIn(.microsoft)
        XCTAssertEqual(account.stage, .signIn)
        XCTAssertNil(account.status, "a cancel is not a failure")
    }

    func testSignOutKeepsNothing() async {
        let rig = SignInRig()
        rig.seed(expiresIn: 3600)
        // A guest rejoin credential (RejoinStore's account form) is not the session: it stays.
        rig.store.items["guest-rejoin.abc"] = "rejoin-1"
        let account = rig.account()
        await account.refresh()
        await account.signOut()
        XCTAssertEqual(rig.api.signedOut, [SignInRig.token], "sign_out was not called with the session")
        XCTAssertNil(rig.store.items[AppSignIn.account])
        XCTAssertEqual(rig.store.items["guest-rejoin.abc"], "rejoin-1", "guest rejoins are kept")
        XCTAssertEqual(account.stage, .signIn)
        XCTAssertNil(account.appSession)
        XCTAssertNil(account.me)
    }

    func testSignOutForgetsWhenTheServerFails() async {
        let rig = SignInRig()
        rig.seed(expiresIn: 3600)
        rig.api.signOutError = .Network
        let account = rig.account()
        await account.signOut()
        XCTAssertEqual(rig.api.signedOut, [SignInRig.token])
        XCTAssertNil(rig.store.items[AppSignIn.account])
        XCTAssertEqual(account.stage, .signIn)
    }

    func testSessionEndedForgetsTheSession() {
        // A `Stopped { SignedOut }` from the client (a reconnect's placement got 401).
        let rig = SignInRig()
        rig.seed(expiresIn: 3600)
        rig.store.items["guest-rejoin.abc"] = "rejoin-1"
        let account = rig.account()
        account.sessionEnded()
        XCTAssertNil(rig.store.items[AppSignIn.account])
        XCTAssertEqual(rig.store.items["guest-rejoin.abc"], "rejoin-1")
        XCTAssertEqual(account.stage, .signIn)
    }

    func testRefreshEveryTenSecondsWhileVisible() async {
        let rig = SignInRig()
        rig.seed(expiresIn: 3600)
        let account = rig.account()
        var waits: [Duration] = []
        await account.refreshWhileVisible { d in
            waits.append(d)
            if waits.count == 3 { throw CancellationError() }
        }
        XCTAssertEqual(rig.api.fetched.count, 3)
        XCTAssertEqual(waits, [.seconds(10), .seconds(10), .seconds(10)])
    }

    func testAnswerAfterSignOutIsDropped() async {
        let rig = SignInRig()
        rig.seed(expiresIn: 3600)
        let account = rig.account()
        rig.api.beforeFetch = { MainActor.assumeIsolated { account.sessionEnded() } }
        await account.refresh()
        XCTAssertEqual(account.stage, .signIn)
        XCTAssertNil(account.me, "a late answer brought Your shows back")
    }
}

// MARK: - Fakes

@MainActor
final class FakeWeb: WebAuthenticating {
    var reply: SignInRig.Reply = .error(AppSignInError.cancelled)
    private(set) var urls: [URL] = []
    private(set) var callbacks: [(host: String, path: String)] = []

    func authenticate(url: URL, callbackHost: String, callbackPath: String) async throws -> URL {
        urls.append(url)
        callbacks.append((callbackHost, callbackPath))
        let state = SignInRig.query(url)["app_state"]?.first ?? ""
        switch reply {
        case .echoState(let code):
            return URL(string: "https://connect.corevideo.io/app/signed-in?code=\(code)&state=\(state)")!
        case .fixed(let make):
            return URL(string: make(state))!
        case .error(let e):
            throw e
        case .hold:
            return try await withCheckedThrowingContinuation { c in
                MainActor.assumeIsolated { self.held = (c, state) }
            }
        }
    }

    private var held: (CheckedContinuation<URL, Error>, String)?

    /// Completes a `.hold` round trip with this sign-in's state.
    func release() {
        guard let h = held else { return }
        held = nil
        h.0.resume(returning: URL(string: "https://connect.corevideo.io/app/signed-in?code=\(SignInRig.code)&state=\(h.1)")!)
    }
}

final class MemoryStore: SecretStore, @unchecked Sendable {
    var items: [String: String] = [:]

    func set(_ value: String, account: String) throws { items[account] = value }
    func get(account: String) throws -> String? { items[account] }
    func delete(account: String) throws { items[account] = nil }
}

final class FakeAccountServer: @unchecked Sendable {
    var redeemed: [(origin: String, code: String, verifier: String)] = []
    var fetched: [String] = []
    var signedOut: [String] = []
    var redeemError: AccountError?
    var fetchError: AccountError?
    var signOutError: AccountError?
    var beforeFetch: (() -> Void)?

    static let me = Me(
        personName: "Jo Park", multiOrg: true,
        shows: [
            MeShow(id: "h1", name: "Harbour Lights Live", orgName: "Harbour Lights", state: .live, startsAt: nil, joinable: true)
        ])

    var api: AccountAPI {
        AccountAPI(
            redeem: { origin, code, verifier in
                self.redeemed.append((origin, code, verifier))
                if let e = self.redeemError { throw e }
                return AppSession(session: SignInRig.token, personName: "Jo Park", expiresAt: UInt64(Date().timeIntervalSince1970) + 7 * 86400)
            },
            fetchMe: { _, session in
                self.fetched.append(session)
                if let f = self.beforeFetch { await MainActor.run { f() } }
                if let e = self.fetchError { throw e }
                return Self.me
            },
            signOut: { _, session in
                self.signedOut.append(session)
                if let e = self.signOutError { throw e }
            })
    }
}

@MainActor
struct SignInRig {
    enum Reply {
        /// The provider round trip completes: `code` and the state the app sent.
        case echoState(code: String)
        /// A callback built from the state the app sent.
        case fixed((String) -> String)
        case error(Error)
        /// Open until `FakeWeb.release()`.
        case hold
    }

    static let code = String(repeating: "c", count: 43)
    static let otherState = String(repeating: "s", count: 43)
    static let token = "app-session-token-under-test"

    let web: FakeWeb
    let store: MemoryStore
    let api: FakeAccountServer
    private let calls: RandomCalls
    var randomCalls: [Int] { calls.counts }
    let signIn: AppSignIn

    init() {
        let web = FakeWeb()
        let store = MemoryStore()
        let api = FakeAccountServer()
        let calls = RandomCalls()
        self.web = web
        self.store = store
        self.api = api
        self.calls = calls
        signIn = AppSignIn(
            web: web, api: api.api, store: store,
            random: { n in
                calls.counts.append(n)
                return (0..<n).map { _ in UInt8.random(in: 0...255) }
            })
    }

    func account() -> Account { Account(signIn: signIn) }

    func seed(expiresIn: TimeInterval) {
        let s = AppSession(
            session: Self.token, personName: "Jo Park",
            expiresAt: UInt64(max(0, Date().timeIntervalSince1970 + expiresIn)))
        try? SessionStore(store).save(s)
    }

    static func query(_ url: URL) -> [String: [String]] {
        var out: [String: [String]] = [:]
        for i in URLComponents(url: url, resolvingAgainstBaseURL: false)?.queryItems ?? [] {
            out[i.name, default: []].append(i.value ?? "")
        }
        return out
    }
}

final class RandomCalls: @unchecked Sendable {
    var counts: [Int] = []
}
