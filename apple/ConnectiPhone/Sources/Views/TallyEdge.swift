import ConnectCore
import ConnectKit
import SwiftUI

// Tally for the source this member is bound to (web `TallyEdge.tsx`; spec 7: "full-screen colour
// edge"). Red is program (on air) only, green preview; never colour alone: the bar or chip says
// "ON AIR" / "PREVIEW". "No signal" (no fresh, live tally data, or a lost link) is a neutral dashed
// bar or chip with no edge: a colour is never shown from stale data. Clear shows nothing but keeps
// the bar's slot, so nothing below moves.
//
// The bar or chip's accessibility identifier names what is on screen for the UI tests:
// `tally-<program|preview|nosignal>`, `-edge` while the edge is drawn, `-torch` while the torch is lit.

extension Tally {
    /// The visible text (capitals) and the VoiceOver label; nil for clear.
    var label: String? {
        switch self {
        case .program: return "On air"
        case .preview: return "Preview"
        case .noSignal: return "No signal"
        case .clear: return nil
        }
    }

    var hasEdge: Bool { self == .program || self == .preview }

    var key: String {
        switch self {
        case .program: return "program"
        case .preview: return "preview"
        case .noSignal: return "nosignal"
        case .clear: return "clear"
        }
    }
}

extension Theme {
    func tallyColor(_ t: Tally) -> Color? {
        switch t {
        case .program: return tallyProgram
        case .preview: return tallyPreview
        case .noSignal, .clear: return nil
        }
    }
}

private func tallyID(_ t: Tally, torch: Bool) -> String {
    "tally-\(t.key)" + (t.hasEdge ? "-edge" : "") + (torch ? "-torch" : "")
}

/// The 6 pt frame inside the screen on program or preview (never catches a touch).
struct TallyEdge: View {
    let tally: Tally?
    @Environment(\.theme) private var theme

    var body: some View {
        if let t = tally, t.hasEdge, let c = theme.tallyColor(t) {
            Rectangle()
                .strokeBorder(c, lineWidth: 6)
                .ignoresSafeArea()
                .allowsHitTesting(false)
                .accessibilityHidden(true)
        }
    }
}

/// The tally bar across the top (iPhone, iPad portrait; mockup "Main": "ON AIR" on red), its colour
/// running up under the status bar.
struct TallyBar: View {
    let tally: Tally
    let torch: Bool
    @Environment(\.theme) private var theme

    var body: some View {
        let fill = theme.tallyColor(tally)
        HStack(spacing: 10) {
            if let label = tally.label {
                Text(label.uppercased())
                    .font(Typeface.tally)
                    .tracking(1.4)
                    .foregroundStyle(fill == nil ? theme.ink : theme.onChannel)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 8)
        .frame(minHeight: 40)
        .background {
            if let fill {
                fill.ignoresSafeArea(edges: .top)
            } else if tally == .noSignal {
                RoundedRectangle(cornerRadius: 8)
                    .strokeBorder(theme.ink3, style: StrokeStyle(lineWidth: 2, dash: [6, 4]))
                    .padding(.horizontal, 12)
                    .padding(.vertical, 2)
            }
        }
        .modifier(TallyAccessibility(tally: tally, torch: torch))
    }
}

/// The tally chip (iPad landscape header; mockup "Pad": "ON AIR" on red).
struct TallyChip: View {
    let tally: Tally
    let torch: Bool
    @Environment(\.theme) private var theme

    var body: some View {
        let fill = theme.tallyColor(tally)
        let shape = RoundedRectangle(cornerRadius: 8)
        Group {
            if let label = tally.label {
                Text(label.uppercased())
                    .font(Typeface.tally)
                    .tracking(1.4)
                    .foregroundStyle(fill == nil ? theme.ink : theme.onChannel)
                    .fixedSize()
                    .padding(.horizontal, 14)
                    .frame(minHeight: 40)
                    .background(shape.fill(fill ?? Color.clear))
                    .overlay {
                        if fill == nil {
                            shape.strokeBorder(theme.ink3, style: StrokeStyle(lineWidth: 2, dash: [6, 4]))
                        }
                    }
            } else {
                // Clear keeps the chip's slot.
                Color.clear.frame(width: 1, height: 40)
            }
        }
        .modifier(TallyAccessibility(tally: tally, torch: torch))
    }
}

private struct TallyAccessibility: ViewModifier {
    let tally: Tally
    let torch: Bool

    func body(content: Content) -> some View {
        if let label = tally.label {
            content
                .accessibilityElement(children: .ignore)
                .accessibilityLabel(label)
                .accessibilityAddTraits(.updatesFrequently)
                .accessibilityIdentifier(tallyID(tally, torch: torch))
        } else {
            content.accessibilityHidden(true)
        }
    }
}
