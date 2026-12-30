import SwiftUI

/// Direction A tokens (docs/design/web-panel.md), the same OKLCH values as the web panel's
/// `styles.css`, light and dark. Channel colours take the hue of the show's `#rrggbb` at the
/// theme's lightness and chroma, so every channel reads at the same weight.
struct Theme {
    let ground: Color
    let surface: Color
    let raise: Color
    let line: Color
    let ink: Color
    let ink2: Color
    let ink3: Color
    let inverse: Color
    let onInverse: Color
    let ok: Color
    let warn: Color
    let bad: Color
    /// Text on a filled channel colour (also on IFB, call and tally fills).
    let onChannel: Color
    /// IFB keys and the talent's IFB chip (violet, hue 300).
    let ifb: Color
    /// Private calls: the call bar, the incoming-call sheet, Answer, the call key (blue, hue 250).
    let call: Color
    /// Tally program (red: on air only) and preview (green).
    let tallyProgram: Color
    let tallyPreview: Color
    let channelL: Double
    let channelC: Double
    let dark: Bool

    static let darkTheme = Theme(
        ground: oklch(0.15, 0.025, 262), surface: oklch(0.195, 0.03, 262), raise: oklch(0.24, 0.035, 262),
        line: oklch(0.30, 0.035, 262), ink: oklch(0.95, 0.01, 255), ink2: oklch(0.78, 0.02, 255),
        ink3: oklch(0.68, 0.025, 255), inverse: oklch(0.97, 0.005, 255), onInverse: oklch(0.16, 0.03, 262),
        ok: oklch(0.78, 0.15, 150), warn: oklch(0.82, 0.14, 80), bad: oklch(0.72, 0.17, 25),
        onChannel: oklch(0.16, 0.03, 262), ifb: oklch(0.76, 0.14, 300), call: oklch(0.76, 0.13, 250),
        tallyProgram: oklch(0.66, 0.22, 27), tallyPreview: oklch(0.76, 0.19, 148),
        channelL: 0.76, channelC: 0.15, dark: true)

    static let lightTheme = Theme(
        ground: oklch(0.975, 0.006, 255), surface: oklch(1.0, 0, 0), raise: oklch(0.95, 0.01, 255),
        line: oklch(0.86, 0.015, 255), ink: oklch(0.22, 0.03, 260), ink2: oklch(0.44, 0.03, 260),
        ink3: oklch(0.52, 0.025, 260), inverse: oklch(0.18, 0.03, 260), onInverse: oklch(0.98, 0, 0),
        ok: oklch(0.52, 0.13, 150), warn: oklch(0.55, 0.14, 70), bad: oklch(0.53, 0.19, 25),
        onChannel: oklch(0.99, 0, 0), ifb: oklch(0.50, 0.17, 300), call: oklch(0.50, 0.15, 250),
        tallyProgram: oklch(0.55, 0.22, 27), tallyPreview: oklch(0.50, 0.16, 148),
        channelL: 0.50, channelC: 0.16, dark: false)

    static func of(_ scheme: ColorScheme) -> Theme {
        scheme == .dark ? darkTheme : lightTheme
    }

    /// The show's channel colour at this theme's lightness and chroma.
    func channel(_ hex: String) -> Color {
        guard let rgb = Self.parseHex(hex) else { return ink3 }
        let lab = Self.oklab(fromSRGB: rgb)
        let h = atan2(lab.b, lab.a) * 180 / .pi
        return Self.oklch(channelL, channelC, h)
    }

    /// The channel colour for text on the surface: darker in light (small labels keep AA contrast
    /// on a white or tinted surface), the fill colour in dark.
    func channelText(_ hex: String) -> Color {
        guard !dark, let rgb = Self.parseHex(hex) else { return channel(hex) }
        let lab = Self.oklab(fromSRGB: rgb)
        return Self.oklch(0.42, channelC, atan2(lab.b, lab.a) * 180 / .pi)
    }

    /// The channel colour mixed into the surface by `t` (0...1), in sRGB: an active strip's tint.
    func tint(_ hex: String, _ t: Double) -> Color {
        let c = channelRGB(hex)
        let s = surfaceRGB
        return Color(
            .sRGB, red: s.0 + (c.0 - s.0) * t, green: s.1 + (c.1 - s.1) * t, blue: s.2 + (c.2 - s.2) * t,
            opacity: 1)
    }

    /// The surface colour as sRGB components.
    var surfaceRGB: (Double, Double, Double) {
        dark ? Self.srgb(0.195, 0.03, 262) : Self.srgb(1.0, 0, 0)
    }

    func channelRGB(_ hex: String) -> (Double, Double, Double) {
        guard let rgb = Self.parseHex(hex) else { return Self.srgb(0.6, 0.02, 255) }
        let lab = Self.oklab(fromSRGB: rgb)
        let h = atan2(lab.b, lab.a) * 180 / .pi
        return Self.srgb(channelL, channelC, h)
    }

    // MARK: - OKLCH / OKLab (Björn Ottosson's matrices)

    static func oklch(_ l: Double, _ c: Double, _ hDeg: Double) -> Color {
        let (r, g, b) = srgb(l, c, hDeg)
        return Color(.sRGB, red: r, green: g, blue: b, opacity: 1)
    }

    static func srgb(_ l: Double, _ c: Double, _ hDeg: Double) -> (Double, Double, Double) {
        let h = hDeg * .pi / 180
        let a = c * cos(h)
        let b = c * sin(h)
        let l_ = l + 0.3963377774 * a + 0.2158037573 * b
        let m_ = l - 0.1055613458 * a - 0.0638541728 * b
        let s_ = l - 0.0894841775 * a - 1.2914855480 * b
        let L = l_ * l_ * l_
        let M = m_ * m_ * m_
        let S = s_ * s_ * s_
        let r = 4.0767416621 * L - 3.3077115913 * M + 0.2309699292 * S
        let g = -1.2684380046 * L + 2.6097574011 * M - 0.3413193965 * S
        let bl = -0.0041960863 * L - 0.7034186147 * M + 1.7076147010 * S
        return (encode(r), encode(g), encode(bl))
    }

    static func oklab(fromSRGB rgb: (Double, Double, Double)) -> (l: Double, a: Double, b: Double) {
        let r = decode(rgb.0)
        let g = decode(rgb.1)
        let b = decode(rgb.2)
        let l = cbrt(0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b)
        let m = cbrt(0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b)
        let s = cbrt(0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b)
        return (
            0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s,
            1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s,
            0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s
        )
    }

    private static func encode(_ x: Double) -> Double {
        let v = min(max(x, 0), 1)
        return v <= 0.0031308 ? 12.92 * v : 1.055 * pow(v, 1 / 2.4) - 0.055
    }

    private static func decode(_ x: Double) -> Double {
        x <= 0.04045 ? x / 12.92 : pow((x + 0.055) / 1.055, 2.4)
    }

    static func parseHex(_ s: String) -> (Double, Double, Double)? {
        var t = s.trimmingCharacters(in: .whitespaces)
        if t.hasPrefix("#") { t.removeFirst() }
        guard t.count == 6, let v = UInt32(t, radix: 16) else { return nil }
        return (Double((v >> 16) & 0xFF) / 255, Double((v >> 8) & 0xFF) / 255, Double(v & 0xFF) / 255)
    }
}

private struct ThemeKey: EnvironmentKey {
    static let defaultValue = Theme.darkTheme
}

extension EnvironmentValues {
    var theme: Theme {
        get { self[ThemeKey.self] }
        set { self[ThemeKey.self] = newValue }
    }
}

/// Type: the system face (SF Pro) on text styles, so every label follows Dynamic Type; condensed
/// width where the mockup uses Barlow Semi Condensed (show name, channel names on keys, states).
enum Typeface {
    static let showName = Font.system(.title3, design: .default, weight: .bold).width(.condensed)
    static let stripName = Font.system(.callout, design: .default, weight: .bold)
    static let tileName = Font.system(.headline, design: .default, weight: .bold)
    static let detail = Font.system(.footnote, design: .default, weight: .semibold)
    static let key = Font.system(.body, design: .default, weight: .bold).width(.condensed)
    static let keyLarge = Font.system(.title2, design: .default, weight: .bold).width(.condensed)
    static let keyState = Font.system(.caption2, design: .default, weight: .bold)
    /// "TALKING" / "LATCHED" under TALK.
    static let keyMode = Font.system(.caption, design: .default, weight: .bold)
    /// A key's second line (the Reply target).
    static let keySub = Font.system(.caption, design: .default, weight: .semibold)
    /// IFB keys and crew names (the person, not a function: not condensed).
    static let nameKey = Font.system(.subheadline, design: .default, weight: .bold)
    /// Section labels: "IFB", "CREW", "CALL".
    static let section = Font.system(.footnote, design: .default, weight: .bold).width(.condensed)
    /// The tally bar and chip, the call sheet's buttons.
    static let tally = Font.system(.headline, design: .default, weight: .bold).width(.condensed)
    /// The caller on the incoming-call sheet.
    static let caller = Font.system(.largeTitle, design: .default, weight: .bold).width(.condensed)
    static let badge = Font.system(.body, design: .default, weight: .bold).width(.condensed)
    static let chip = Font.system(.subheadline, design: .default, weight: .semibold)
    static let status = Font.system(.callout, design: .default, weight: .bold).width(.condensed)
    static let label = Font.system(.subheadline, design: .default, weight: .semibold)
    static let field = Font.system(.body, design: .default, weight: .medium)
    static let brand = Font.system(.title3, design: .default, weight: .bold).width(.condensed)
    static let title = Font.system(.largeTitle, design: .default, weight: .bold).width(.condensed)
    /// Task 11: the sign-in providers, the show names on Your shows (live card, row) and the large JOIN.
    static let provider = Font.system(.headline, design: .default, weight: .bold)
    static let showLive = Font.system(.title2, design: .default, weight: .bold).width(.condensed)
    static let showRow = Font.system(.title3, design: .default, weight: .bold).width(.condensed)
    static let joinLarge = Font.system(.title3, design: .default, weight: .bold).width(.condensed)
}

/// The listen level as the mockup shows it: 0 to 100 over the node's -60 to +6 dB.
enum Level {
    static let minDb = -60.0
    static let maxDb = 6.0

    static func percent(_ db: Double) -> Int {
        Int(((min(max(db, minDb), maxDb) - minDb) / (maxDb - minDb) * 100).rounded())
    }

    static func db(percent: Double) -> Double {
        minDb + min(max(percent, 0), 100) / 100 * (maxDb - minDb)
    }
}
