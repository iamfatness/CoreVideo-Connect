import ConnectCore
import ConnectKit
import SwiftUI

// Program feeds the member may hear (web `FeedRow.tsx`; mockup "Pad": the "F1 Program" tile). The
// listen side only: publishing from the phone is out of phase 2 (plan decision 14). Listening is
// the quiet normal state; a feed without a source is loud ("No source", dashed, grey badge); a
// listened feed ducked under an IFB in this member's ear says "Duck".

private let feedStepDb = 3.0

extension FeedSnapshot {
    /// "F1", "F2", ... in show order.
    func badge(_ index: Int) -> String { "F\(index + 1)" }
}

/// The feed's state line and its tone.
private func feedStatus(_ f: FeedSnapshot, ducked: Bool, theme: Theme, quiet: String?) -> (String, Color)? {
    if !f.live { return ("No source", theme.bad) }
    if ducked && f.listening { return ("Duck", theme.ifb) }
    if let quiet { return (quiet, theme.ink3) }
    return nil
}

private func adjustFeed(_ f: FeedSnapshot, _ d: AccessibilityAdjustmentDirection, _ send: Send) {
    switch d {
    case .increment: send(.feedLevel(feed: f.feed, levelDb: min(Level.maxDb, f.levelDb + feedStepDb)))
    case .decrement: send(.feedLevel(feed: f.feed, levelDb: max(Level.minDb, f.levelDb - feedStepDb)))
    @unknown default: break
    }
}

/// The feed badge: its number in the feed colour, grey without a source.
struct FeedBadge: View {
    let feed: FeedSnapshot
    let text: String
    let size: CGFloat
    @Environment(\.theme) private var theme

    var body: some View {
        Text(text)
            .font(Typeface.badge)
            .foregroundStyle(theme.onChannel)
            .fixedSize()
            .padding(.horizontal, 4)
            .frame(minWidth: size, minHeight: size)
            .background(RoundedRectangle(cornerRadius: 8).fill(feed.live ? theme.channel(feed.color) : theme.ink3))
    }
}

/// The LISTEN key: listening on or off (headphones / crossed speaker, so not by colour alone).
struct FeedListenKey: View {
    let feed: FeedSnapshot
    let large: Bool
    let minWidth: CGFloat
    let minHeight: CGFloat
    let send: Send
    @Environment(\.theme) private var theme

    var body: some View {
        let pct = Level.percent(feed.levelDb)
        Button {
            send(.feedListen(feed: feed.feed, on: !feed.listening))
        } label: {
            HStack(spacing: 6) {
                Image(systemName: feed.listening ? "headphones" : "speaker.slash")
                    .font(Typeface.keyState)
                Text("LISTEN")
                    .font(large ? Typeface.keyLarge : Typeface.key)
                    .tracking(1.0)
            }
            .multilineTextAlignment(.center)
            .fixedSize(horizontal: false, vertical: true)
            .foregroundStyle(feed.listening ? theme.ink2 : theme.ink3)
            .padding(.horizontal, 10)
            .padding(.vertical, 8)
            .frame(minWidth: minWidth, maxWidth: large ? .infinity : nil, minHeight: minHeight)
            .overlay(
                RoundedRectangle(cornerRadius: large ? 12 : 10)
                    .strokeBorder(feed.listening ? theme.ink2 : theme.line, lineWidth: feed.listening ? 2 : 1)
            )
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel("Listen \(feed.name)")
        .accessibilityValue(feed.listening ? "\(pct)" : "Off")
        .accessibilityAddTraits(.isToggle)
        .accessibilityIdentifier("feed-listen-\(feed.feed)")
    }
}

/// The iPhone feed row (as a strip row): badge, name, state line ("Listen 50", "No source",
/// "Duck"), LISTEN on the trailing side. The name area sets the level (sideways drag; VoiceOver
/// adjustable) and toggles listening on a tap.
struct FeedRow: View {
    let feed: FeedSnapshot
    let index: Int
    let ducked: Bool
    let send: Send
    @Environment(\.theme) private var theme
    @State private var dragStartDb: Double?

    var body: some View {
        let pct = Level.percent(feed.levelDb)
        let listenText = feed.listening ? "Listen \(pct)" : "Listen off"
        let status = feedStatus(feed, ducked: ducked, theme: theme, quiet: listenText)
        let shape = RoundedRectangle(cornerRadius: 12)
        HStack(spacing: 12) {
            HStack(spacing: 12) {
                FeedBadge(feed: feed, text: feed.badge(index), size: 36)
                VStack(alignment: .leading, spacing: 3) {
                    Text(feed.name)
                        .font(Typeface.stripName)
                        .foregroundStyle(feed.listening ? theme.ink : theme.ink3)
                        .fixedSize(horizontal: false, vertical: true)
                    if let st = status {
                        Text(st.0)
                            .font(Typeface.detail)
                            .foregroundStyle(st.1)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                Spacer(minLength: 0)
            }
            .frame(minHeight: 56)
            .contentShape(Rectangle())
            .onTapGesture { send(.feedListen(feed: feed.feed, on: !feed.listening)) }
            .simultaneousGesture(levelDrag)
            .accessibilityElement(children: .ignore)
            .accessibilityLabel("\(feed.badge(index)) \(feed.name)")
            .accessibilityValue(joined([status.map { $0.0 == listenText ? "" : $0.0 } ?? "", listenText]))
            .accessibilityAdjustableAction { adjustFeed(feed, $0, send) }
            .accessibilityIdentifier("feed-level-\(feed.feed)")

            FeedListenKey(feed: feed, large: false, minWidth: 104, minHeight: 56, send: send)
                .fixedSize()
        }
        .padding(.leading, 12)
        .padding(.trailing, 8)
        .padding(.vertical, 8)
        .frame(minHeight: 72)
        .background(shape.fill(theme.surface))
        .overlay(
            shape.strokeBorder(
                feed.live ? theme.line : theme.bad,
                style: StrokeStyle(lineWidth: feed.live ? 1 : 2, dash: feed.live ? [] : [6, 4]))
        )
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("feed-\(feed.feed)")
    }

    private var levelDrag: some Gesture {
        DragGesture(minimumDistance: 12)
            .onChanged { v in
                guard abs(v.translation.width) > abs(v.translation.height) * 2 || dragStartDb != nil else { return }
                let start = dragStartDb ?? feed.levelDb
                dragStartDb = start
                let pct = Double(Level.percent(start)) + Double(v.translation.width) / 2
                let db = Level.db(percent: pct).rounded()
                if db != feed.levelDb.rounded() {
                    send(.feedLevel(feed: feed.feed, levelDb: db))
                }
            }
            .onEnded { _ in dragStartDb = nil }
    }
}

/// The iPad feed tile (mockup "Pad": "F1 Program", "Feed", LISTEN, the level).
struct FeedTile: View {
    let feed: FeedSnapshot
    let index: Int
    let ducked: Bool
    let keyHeight: CGFloat
    let minHeight: CGFloat
    let send: Send
    @Environment(\.theme) private var theme

    var body: some View {
        let status = feedStatus(feed, ducked: ducked, theme: theme, quiet: "Feed")
        let shape = RoundedRectangle(cornerRadius: 14)
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 10) {
                FeedBadge(feed: feed, text: feed.badge(index), size: 34)
                Text(feed.name)
                    .font(Typeface.tileName)
                    .foregroundStyle(feed.listening ? theme.ink : theme.ink3)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .accessibilityElement(children: .ignore)
            .accessibilityLabel("\(feed.badge(index)) \(feed.name)")
            .accessibilityAddTraits(.isHeader)
            if let st = status {
                Text(st.0)
                    .font(Typeface.label)
                    .foregroundStyle(st.1)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Spacer(minLength: 0)
            FeedListenKey(feed: feed, large: true, minWidth: 0, minHeight: keyHeight, send: send)
                .fixedSize(horizontal: false, vertical: true)
            FeedLevelBar(feed: feed, send: send)
        }
        .padding(14)
        .frame(maxWidth: .infinity, minHeight: minHeight, idealHeight: minHeight, alignment: .topLeading)
        .background(shape.fill(theme.surface))
        .overlay(
            shape.strokeBorder(
                feed.live ? theme.line : theme.bad,
                style: StrokeStyle(lineWidth: feed.live ? 1 : 2, dash: feed.live ? [] : [6, 4]))
        )
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("feed-\(feed.feed)")
    }
}

/// The iPad feed level: its value and the bar (tap or drag; VoiceOver adjustable).
struct FeedLevelBar: View {
    let feed: FeedSnapshot
    let send: Send
    @Environment(\.theme) private var theme

    var body: some View {
        let pct = Level.percent(feed.levelDb)
        HStack(spacing: 10) {
            Text("\(pct)")
                .font(Typeface.detail)
                .monospacedDigit()
                .foregroundStyle(feed.listening ? theme.ink2 : theme.ink3)
                .fixedSize()
                .frame(minWidth: 28, alignment: .leading)
                .accessibilityHidden(true)
            GeometryReader { geo in
                ZStack(alignment: .leading) {
                    Capsule().fill(theme.line)
                    Capsule()
                        .fill(feed.listening && feed.live ? theme.channel(feed.color) : theme.ink3)
                        .frame(width: max(6, geo.size.width * CGFloat(pct) / 100))
                }
                .frame(height: 6)
                .frame(maxHeight: .infinity)
                .contentShape(Rectangle())
                .gesture(
                    DragGesture(minimumDistance: 0)
                        .onChanged { v in
                            guard geo.size.width > 0 else { return }
                            let db = Level.db(percent: Double(v.location.x / geo.size.width) * 100).rounded()
                            if db != feed.levelDb.rounded() { send(.feedLevel(feed: feed.feed, levelDb: db)) }
                        })
            }
            .frame(minHeight: 44)
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("\(feed.name) level")
        .accessibilityValue("\(pct)")
        .accessibilityAdjustableAction { adjustFeed(feed, $0, send) }
        .accessibilityIdentifier("feed-level-\(feed.feed)")
    }
}
