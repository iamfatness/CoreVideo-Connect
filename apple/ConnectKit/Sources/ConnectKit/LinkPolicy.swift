import Foundation

/// A guest link: the Connect origin it names and its code.
public struct GuestLink: Equatable, Sendable {
    /// `https://host[:port]`, no path.
    public let origin: URL
    public let code: String
}

/// Which guest links the app accepts (plan decision 12): the universal link
/// `https://connect.corevideo.io/j#<code>` (also pasted). The code is read from the fragment only,
/// so it never reaches a server log; a code in the query string is refused. Debug builds may accept
/// any `https` origin (the LAN lab); `http` never. IPv6 literal hosts (`https://[fe80::1]/j#…`) are
/// not supported in that debug form and are refused: the LAN lab uses a `.local` name.
public enum LinkPolicy {
    public static let productionHost = "connect.corevideo.io"
    public static let productionOrigin = URL(string: "https://connect.corevideo.io")!

    /// The link in `url`, or nil when the app must not join it.
    public static func parse(_ url: URL, allowAnyHTTPSOrigin: Bool) -> GuestLink? {
        guard let c = URLComponents(url: url, resolvingAgainstBaseURL: false),
              c.scheme?.lowercased() == "https",
              c.user == nil, c.password == nil,
              let host = c.host?.lowercased(), !host.isEmpty, !host.contains(":"),
              !host.hasPrefix("["),
              c.percentEncodedPath == "/j",
              c.percentEncodedQuery == nil,
              let code = c.percentEncodedFragment, isCode(code)
        else { return nil }
        if let port = c.port, !(1...65535).contains(port) {
            return nil
        }
        if !allowAnyHTTPSOrigin {
            guard host == productionHost, c.port == nil || c.port == 443 else { return nil }
            return GuestLink(origin: productionOrigin, code: code)
        }
        var o = URLComponents()
        o.scheme = "https"
        o.host = host
        if let port = c.port, port != 443 {
            o.port = port
        }
        guard let origin = o.url else { return nil }
        return GuestLink(origin: origin, code: code)
    }

    /// 22 or more characters of `[A-Za-z0-9_-]` (a 128-bit base64url code or longer), at most 256.
    static func isCode(_ s: String) -> Bool {
        guard (22...256).contains(s.utf8.count) else { return false }
        return s.utf8.allSatisfy { b in
            (b >= 0x30 && b <= 0x39) || (b >= 0x41 && b <= 0x5A) || (b >= 0x61 && b <= 0x7A)
                || b == 0x2D || b == 0x5F
        }
    }
}
