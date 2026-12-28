import ConnectCore
import ConnectKit
import SwiftUI
import UIKit

// The keys row: Reply, All talk and the IFB keys (web `ProKeys.tsx` / `IfbRow.tsx`). Every key
// sends its press on touch down and its release on touch up (a cancelled touch releases), as the
// strip talk key; the core decides what a press means (Reply binds to its target at the press, a
// tap latches Reply, IFB and All talk are hold only). VoiceOver: a button whose activation latches
// or unlatches, with a "Latch" / "Unlatch" action; the value says "Talking" / "Latched".

/// What a panel control sends: `PanelInput` only.
typealias Send = (PanelInput) -> Void

extension KeyState {
    /// "Talking", "Latched", or "" when off (the key's caption and VoiceOver value).
    var text: String {
        switch self {
        case .held: return "Talking"
        case .latched: return "Latched"
        case .off: return ""
        }
    }
}

/// Joins the non-empty parts with ", " (VoiceOver values).
func joined(_ parts: [String]) -> String {
    parts.filter { !$0.isEmpty }.joined(separator: ", ")
}

/// Press on touch down, release on touch up; a cancelled touch (no `onEnded`) releases through the
/// gesture state.
struct PressRelease: ViewModifier {
    let enabled: Bool
    let press: () -> Void
    let release: () -> Void
    @GestureState private var pressing = false
    @State private var down = false

    func body(content: Content) -> some View {
        content
            .contentShape(Rectangle())
            .gesture(
                DragGesture(minimumDistance: 0)
                    .updating($pressing) { _, state, _ in state = true }
                    .onChanged { _ in
                        if !down {
                            down = true
                            press()
                        }
                    }
                    .onEnded { _ in
                        if down {
                            down = false
                            release()
                        }
                    },
                including: enabled ? .all : .none
            )
            .onChange(of: pressing) { _, now in
                if !now, down {
                    down = false
                    release()
                }
            }
    }
}

extension View {
    func pressRelease(enabled: Bool, press: @escaping () -> Void, release: @escaping () -> Void) -> some View {
        modifier(PressRelease(enabled: enabled, press: press, release: release))
    }

    /// A key for VoiceOver: one button element; activation runs `latch`, with a named latch action.
    func keyAccessibility(label: String, value: String, latched: Bool, enabled: Bool, latch: @escaping () -> Void)
        -> some View
    {
        accessibilityElement(children: .ignore)
            .accessibilityLabel(label)
            .accessibilityValue(value)
            .accessibilityAddTraits(.isButton)
            .accessibilityAction { if enabled { latch() } }
            .accessibilityAction(named: latched ? "Unlatch" : "Latch") { if enabled { latch() } }
            .disabled(!enabled)
    }
}

/// A key's face: its label (condensed capitals, or a name), an optional second line, and
/// "TALKING" / "LATCHED" while on (latched vs momentary without colour). Outlined in `tint`, filled
/// while on; dashed and grey when it cannot be pressed. The size is a minimum: text never clips.
struct KeyFace: View {
    let title: String
    var sub: String?
    let state: KeyState
    let tint: Color
    /// The label's colour while off (`tint`, or a darker one on a light surface).
    let ink: Color
    let enabled: Bool
    var titleFont: Font = Typeface.key
    var capitals = true
    var minHeight: CGFloat = 56
    var corner: CGFloat = 12
    /// Someone else keys it now (an IFB): a tint and a heavier border.
    var lit = false
    /// The crossed mic on a key that cannot be pressed (default: whenever it is disabled).
    var micOff: Bool?
    @Environment(\.theme) private var theme

    var body: some View {
        let on = state != .off
        let shape = RoundedRectangle(cornerRadius: corner)
        VStack(spacing: 1) {
            HStack(spacing: 6) {
                if micOff ?? !enabled {
                    Image(systemName: "mic.slash")
                        .font(Typeface.keyState)
                }
                Text(title)
                    .font(titleFont)
                    .tracking(capitals ? 1.0 : 0)
            }
            if let sub, !sub.isEmpty {
                Text(sub)
                    .font(Typeface.keySub)
            }
            if on {
                Text(state.text.uppercased())
                    .font(Typeface.keyMode)
                    .tracking(0.6)
            }
        }
        .multilineTextAlignment(.center)
        .fixedSize(horizontal: false, vertical: true)
        .foregroundStyle(on ? theme.onChannel : (enabled ? (lit ? theme.ink : ink) : theme.ink3))
        .padding(.horizontal, 10)
        .padding(.vertical, 8)
        .frame(maxWidth: .infinity, minHeight: minHeight)
        .background(shape.fill(on ? tint : (lit && enabled ? tint.opacity(0.22) : Color.clear)))
        .overlay(
            shape.strokeBorder(
                enabled ? tint : theme.line,
                style: StrokeStyle(lineWidth: lit && !on ? 3 : 2, dash: enabled ? [] : [6, 4]))
        )
    }
}

/// Reply: hold talks to who last talked to this member, bound at the press (the release goes to
/// the same key); a tap latches, as on that strip. Second line: the target ("Maya Okafor"). In the
/// target channel's colour (the call colour for a call); dashed with no target.
struct ReplyKey: View {
    let panel: PanelSnapshot
    let label: String
    var minHeight: CGFloat = 60
    let send: Send
    @Environment(\.theme) private var theme

    var body: some View {
        let reply = panel.reply
        let enabled = reply?.enabled == true && panel.mic == .ok && panel.link == .up
        let tint = reply.map { r in r.color.map { theme.channel($0) } ?? theme.call } ?? theme.ink3
        let ink = reply.map { r in r.color.map { theme.channelText($0) } ?? theme.call } ?? theme.ink3
        let target = reply.map { r in [r.who, r.what].filter { !$0.isEmpty }.joined(separator: " · ") } ?? ""
        KeyFace(
            title: label, sub: reply?.who.isEmpty == false ? reply?.who : reply?.what, state: panel.replyOn,
            tint: tint, ink: ink, enabled: enabled, titleFont: Typeface.key, minHeight: minHeight, corner: 12,
            micOff: panel.mic != .ok || panel.link != .up)
            .pressRelease(enabled: enabled, press: { send(.replyPress) }, release: { send(.replyRelease) })
            .keyAccessibility(
                label: "Reply", value: joined([panel.replyOn.text, target]), latched: panel.replyOn == .latched,
                enabled: enabled
            ) {
                // A tap (press and release at once) latches or unlatches, as the web key.
                send(.replyPress)
                send(.replyRelease)
            }
            .accessibilityIdentifier("reply")
    }
}

/// All talk: hold talks on every channel the member may talk on; a tap never latches it. A long
/// press (`latchAfter`) latches it on purpose (a haptic, "LATCHED"); the next press unlatches.
struct AllKey: View {
    let panel: PanelSnapshot
    let label: String
    var minHeight: CGFloat = 60
    let send: Send
    @StateObject private var latchTimer = LatchTimer()
    @Environment(\.theme) private var theme

    /// How long a press must be held to latch All talk.
    static let latchAfter: TimeInterval = 1.5

    var body: some View {
        let enabled = panel.mic == .ok && panel.link == .up
        KeyFace(
            title: label, state: panel.allTalk, tint: theme.ink, ink: theme.ink, enabled: enabled,
            minHeight: minHeight, corner: 12)
            .pressRelease(enabled: enabled, press: { press() }, release: { release() })
            .keyAccessibility(
                label: "All talk", value: panel.allTalk.text, latched: panel.allTalk == .latched, enabled: enabled
            ) { send(.allLatch) }
            .accessibilityIdentifier("all-talk")
    }

    private func press() {
        let wasLatched = panel.allTalk == .latched
        send(.allPress)
        guard !wasLatched else { return }
        latchTimer.start(after: Self.latchAfter) {
            send(.allLatch)
            UIImpactFeedbackGenerator(style: .heavy).impactOccurred()
        }
    }

    private func release() {
        latchTimer.cancel()
        send(.allRelease)
    }
}

/// A one-shot timer on the main actor (All talk's long press), cancelled by the release.
@MainActor
final class LatchTimer: ObservableObject {
    private var task: Task<Void, Never>?

    func start(after seconds: TimeInterval, _ fire: @escaping @MainActor () -> Void) {
        task?.cancel()
        task = Task { @MainActor in
            try? await Task.sleep(nanoseconds: UInt64(seconds * 1_000_000_000))
            guard !Task.isCancelled else { return }
            fire()
        }
    }

    func cancel() {
        task?.cancel()
        task = nil
    }
}

/// One IFB key: the talent's name (the person the operator looks for), the IFB colour; hold only.
struct IfbKey: View {
    let ifb: IfbKeySnapshot
    let enabled: Bool
    var minHeight: CGFloat = 48
    let send: Send
    @Environment(\.theme) private var theme

    var body: some View {
        let title = ifb.talent.isEmpty ? ifb.name : ifb.talent
        KeyFace(
            title: title, state: ifb.key, tint: theme.ifb, ink: theme.ifb, enabled: enabled,
            titleFont: Typeface.nameKey, capitals: false, minHeight: minHeight, corner: 10, lit: ifb.busy)
            .pressRelease(
                enabled: enabled, press: { send(.ifbPress(ifb: ifb.ifb)) }, release: { send(.ifbRelease(ifb: ifb.ifb)) })
            .keyAccessibility(
                label: "IFB \(title)", value: joined([ifb.key.text, ifb.talent.isEmpty ? "" : ifb.name]),
                latched: ifb.key == .latched, enabled: enabled
            ) { send(.ifbLatch(ifb: ifb.ifb)) }
            .accessibilityIdentifier("ifb-\(ifb.ifb)")
    }
}

/// A section label ("IFB", "CREW", "CALL"): read as a header.
struct SectionLabel: View {
    let text: String
    @Environment(\.theme) private var theme

    init(_ text: String) {
        self.text = text
    }

    var body: some View {
        Text(text)
            .font(Typeface.section)
            .tracking(1.0)
            .foregroundStyle(theme.ink3)
            .fixedSize(horizontal: false, vertical: true)
            .accessibilityAddTraits(.isHeader)
    }
}

/// The IFB keys, equal widths, as many per row as fit.
struct IfbKeys: View {
    let panel: PanelSnapshot
    var minHeight: CGFloat = 48
    var minWidth: CGFloat = 110
    let send: Send

    var body: some View {
        let enabled = panel.mic == .ok && panel.link == .up
        EqualRows(minItemWidth: minWidth, spacing: 8) {
            ForEach(panel.ifbs, id: \.ifb) { i in
                IfbKey(ifb: i, enabled: enabled, minHeight: minHeight, send: send)
            }
        }
    }
}

/// iPhone (mockup "Main"): "IFB" and the IFB keys in one row above the dock.
struct IfbRow: View {
    let panel: PanelSnapshot
    let send: Send

    var body: some View {
        if !panel.ifbs.isEmpty {
            HStack(alignment: .center, spacing: 8) {
                SectionLabel("IFB")
                    .frame(minWidth: 34, alignment: .leading)
                IfbKeys(panel: panel, minHeight: 48, minWidth: 96, send: send)
            }
        }
    }
}

/// iPhone (mockup "Main"): the dock at the foot, REPLY (twice the width) and ALL.
struct KeysDock: View {
    let panel: PanelSnapshot
    let send: Send

    var body: some View {
        if panel.showReply || panel.allTalkGrant {
            HStack(spacing: 8) {
                if panel.showReply {
                    ReplyKey(panel: panel, label: "REPLY", minHeight: 60, send: send)
                        .frame(maxWidth: .infinity)
                }
                if panel.allTalkGrant {
                    // A third of the dock beside Reply (the mockup's 2 : 1), never squeezed out.
                    AllKey(panel: panel, label: "ALL", minHeight: 60, send: send)
                        .frame(minWidth: 96, maxWidth: panel.showReply ? 120 : .infinity)
                }
            }
        }
    }
}

/// Items laid out in rows of equal widths: `columns` per row, or as many as `minItemWidth` allows
/// (at least one), each row as tall as its tallest item (text wraps, never clips). Not lazy: every
/// item stays in the accessibility tree.
struct EqualRows: Layout {
    var minItemWidth: CGFloat
    var spacing: CGFloat
    var columns: Int?

    private func columns(_ width: CGFloat, _ count: Int) -> Int {
        if let columns { return max(1, columns) }
        guard count > 0, width.isFinite else { return max(1, count) }
        let fit = Int(((width + spacing) / (minItemWidth + spacing)).rounded(.down))
        return max(1, min(count, fit))
    }

    /// The width to lay out in: the proposal when it is finite, else every item at its smallest.
    private func layoutWidth(_ proposal: ProposedViewSize, _ count: Int) -> CGFloat {
        if let w = proposal.width, w.isFinite { return w }
        let n = CGFloat(columns ?? max(1, count))
        return minItemWidth * n + spacing * max(0, n - 1)
    }

    private func itemWidth(_ width: CGFloat, _ cols: Int) -> CGFloat {
        max(0, (width - spacing * CGFloat(cols - 1)) / CGFloat(cols))
    }

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let width = layoutWidth(proposal, subviews.count)
        let cols = columns(width, subviews.count)
        let w = itemWidth(width, cols)
        var height: CGFloat = 0
        var i = 0
        while i < subviews.count {
            let row = subviews[i..<min(i + cols, subviews.count)]
            let h = row.map { $0.sizeThatFits(ProposedViewSize(width: w, height: nil)).height }.max() ?? 0
            height += h + (i > 0 ? spacing : 0)
            i += cols
        }
        return CGSize(width: width, height: height)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        let cols = columns(bounds.width, subviews.count)
        let w = itemWidth(bounds.width, cols)
        var y = bounds.minY
        var i = 0
        while i < subviews.count {
            let row = Array(subviews[i..<min(i + cols, subviews.count)])
            let h = row.map { $0.sizeThatFits(ProposedViewSize(width: w, height: nil)).height }.max() ?? 0
            for (k, s) in row.enumerated() {
                s.place(
                    at: CGPoint(x: bounds.minX + CGFloat(k) * (w + spacing), y: y), anchor: .topLeading,
                    proposal: ProposedViewSize(width: w, height: h))
            }
            y += h + spacing
            i += cols
        }
    }
}
