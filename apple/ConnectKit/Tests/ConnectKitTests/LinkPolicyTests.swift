import XCTest

@testable import ConnectKit

final class LinkPolicyTests: XCTestCase {
    private let code = "AbCdEfGhIjKlMnOpQrSt_-"  // 22 characters

    private func parse(_ s: String, any: Bool = false) -> GuestLink? {
        LinkPolicy.parse(URL(string: s)!, allowAnyHTTPSOrigin: any)
    }

    func testProductionLinkGivesCodeFromFragment() {
        let link = parse("https://connect.corevideo.io/j#\(code)")
        XCTAssertEqual(link, GuestLink(origin: URL(string: "https://connect.corevideo.io")!, code: code))
        XCTAssertEqual(parse("https://Connect.CoreVideo.io:443/j#\(code)")?.code, code)
    }

    func testCodeInQueryStringIsRejected() {
        XCTAssertNil(parse("https://connect.corevideo.io/j?code=\(code)"))
        XCTAssertNil(parse("https://connect.corevideo.io/j?\(code)"))
        XCTAssertNil(parse("https://connect.corevideo.io/j?x=1#\(code)"))
    }

    func testMalformedCodeOrPathIsRejected() {
        XCTAssertNil(parse("https://connect.corevideo.io/j#short"))
        XCTAssertNil(parse("https://connect.corevideo.io/j#\(code)%20"))
        XCTAssertNil(parse("https://connect.corevideo.io/j#\(code)!"))
        XCTAssertNil(parse("https://connect.corevideo.io/x#\(code)"))
        XCTAssertNil(parse("https://connect.corevideo.io/j/#\(code)"))
        XCTAssertNil(parse("https://connect.corevideo.io/j"))
        XCTAssertNil(parse("https://user@connect.corevideo.io/j#\(code)"))
    }

    func testOtherOriginRejectedUnlessAllowed() {
        XCTAssertNil(parse("https://evil.example/j#\(code)"))
        XCTAssertNil(parse("https://connect.corevideo.io.evil.example/j#\(code)"))
        XCTAssertNil(parse("https://connect.corevideo.io:8443/j#\(code)"))
        XCTAssertEqual(
            parse("https://lab-mac.local:8443/j#\(code)", any: true),
            GuestLink(origin: URL(string: "https://lab-mac.local:8443")!, code: code))
        XCTAssertEqual(
            parse("https://lab-mac.local/j#\(code)", any: true)?.origin,
            URL(string: "https://lab-mac.local")!)
    }

    func testIPv6LiteralHostRefused() {
        XCTAssertNil(parse("https://[fe80::1]:8443/j#\(code)", any: true))
        XCTAssertNil(parse("https://[::1]/j#\(code)", any: true))
    }

    func testHTTPAlwaysRejected() {
        XCTAssertNil(parse("http://connect.corevideo.io/j#\(code)"))
        XCTAssertNil(parse("http://connect.corevideo.io/j#\(code)", any: true))
        XCTAssertNil(parse("http://127.0.0.1:8787/j#\(code)", any: true))
        XCTAssertNil(parse("connect://connect.corevideo.io/j#\(code)", any: true))
    }
}
