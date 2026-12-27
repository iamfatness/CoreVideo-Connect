import ConnectCore
import SwiftUI

/// What a strip sends: talk key press and release (the core latches a tap under 260 ms and
/// unlatches a latched key on press), the latch toggle (VoiceOver, keyboard), listen and level.
struct StripActions {
    let press: (UInt16) -> Void
    let release: (UInt16) -> Void
    let latch: (UInt16) -> Void
    let listen: (UInt16, Bool) -> Void
    let level: (UInt16, Double) -> Void
}

extension StripSnapshot {
    /// The secondary line: who talks, else the listen state.
    var detailText: String {
        if !talkers.isEmpty { return talkers.joined(separator: ", ") }
        if !talkAllowed && listenAllowed { return "Listen only" }
        if listenAllowed { return listening ? "Listen \(Level.percent(levelDb))" : "Listen off" }
        return ""
    }

    var keyStateText: String {
        switch talk {
        case .held: return "Talking"
        case .latched: return "Latched"
        case .off: return ""
        }
    }
}

/// The talk key: press and hold talks, a tap latches, a press on a latched key unlatches (the
/// core's rule). Touch down and up are sent as they happen (a cancelled touch releases).
/// VoiceOver: a button "Talk <channel>" whose activation toggles the latch, with "Latch" /
/// "Unlatch" actions; value "Talking" / "Latched".
struct TalkKey: View {
    let strip: StripSnapshot
    let large: Bool
    let actions: StripActions
    @Environment(\.theme) private var theme
    @GestureState private var pressing = false

    var body: some View {
        let ch = theme.channel(strip.color)
        let on = strip.talk != .off
        let enabled = strip.canTalk
        ZStack {
            RoundedRectangle(cornerRadius: large ? 12 : 10)
                .fill(on ? ch : Color.clear)
            RoundedRectangle(cornerRadius: large ? 12 : 10)
                .strokeBorder(
                    enabled ? ch : theme.line,
                    style: StrokeStyle(lineWidth: 2, dash: enabled ? [] : [6, 4]))
            VStack(spacing: 1) {
                HStack(spacing: 6) {
                    if !enabled {
                        Image(systemName: "mic.slash")
                            .font(Typeface.keyState)
                    }
                    Text("TALK")
                        .font(large ? Typeface.keyLarge : Typeface.key)
                        .tracking(1.0)
                }
                if on {
                    Text(strip.keyStateText.uppercased())
                        .font(Typeface.keyState)
                        .tracking(0.6)
                }
            }
            .foregroundStyle(on ? theme.onChannel : (enabled ? theme.channelText(strip.color) : theme.ink3))
        }
        .contentShape(Rectangle())
        .gesture(
            DragGesture(minimumDistance: 0)
                .updating($pressing) { _, state, _ in state = true },
            including: enabled ? .all : .none
        )
        .onChange(of: pressing) { _, down in
            if down {
                actions.press(strip.channel)
            } else {
                actions.release(strip.channel)
            }
        }
        .accessibilityRepresentation {
            Button("Talk \(strip.name)") { actions.latch(strip.channel) }
                .disabled(!enabled)
                .accessibilityValue(strip.keyStateText)
                .accessibilityAction(named: strip.talk == .latched ? "Unlatch" : "Latch") {
                    actions.latch(strip.channel)
                }
        }
        .accessibilityIdentifier("talk-\(strip.strip)")
    }
}

/// A listen-only assignment's key position: the mockup's dashed "LISTEN" (not a control).
struct ListenOnlyKey: View {
    let large: Bool
    @Environment(\.theme) private var theme

    var body: some View {
        RoundedRectangle(cornerRadius: large ? 12 : 10)
            .strokeBorder(theme.line, style: StrokeStyle(lineWidth: 2, dash: [6, 4]))
            .overlay(
                Text("LISTEN")
                    .font(large ? Typeface.keyLarge : Typeface.key)
                    .tracking(1.0)
                    .foregroundStyle(theme.ink3)
            )
            .accessibilityHidden(true)
    }
}

/// The strip number badge in the channel colour.
struct StripBadge: View {
    let strip: StripSnapshot
    let size: CGFloat
    @Environment(\.theme) private var theme

    var body: some View {
        Text("\(strip.strip)")
            .font(Typeface.badge)
            .foregroundStyle(theme.onChannel)
            .frame(minWidth: size, minHeight: size)
            .background(RoundedRectangle(cornerRadius: 8).fill(theme.channel(strip.color)))
            .accessibilityHidden(true)
    }
}

/// Level steps for VoiceOver's adjustable action.
private let levelStepDb = 3.0

private func adjust(_ strip: StripSnapshot, _ direction: AccessibilityAdjustmentDirection, _ actions: StripActions) {
    switch direction {
    case .increment: actions.level(strip.channel, min(Level.maxDb, strip.levelDb + levelStepDb))
    case .decrement: actions.level(strip.channel, max(Level.minDb, strip.levelDb - levelStepDb))
    @unknown default: break
    }
}

private func listenValue(_ strip: StripSnapshot) -> String {
    var parts: [String] = []
    if !strip.talkers.isEmpty { parts.append(strip.talkers.joined(separator: ", ")) }
    if strip.listenAllowed {
        parts.append(strip.listening ? "Listen \(Level.percent(strip.levelDb))" : "Listen off")
    }
    if !strip.talkAllowed { parts.append("Listen only") }
    return parts.joined(separator: ", ")
}

/// The iPhone strip (approved mockup "Main"): a full-width row, badge, channel name and its
/// secondary line (talkers, or the listen state), the talk key on the trailing side (104 x 56 pt).
/// The name area is the listen control: a tap toggles listening, a sideways drag sets the level.
struct StripRow: View {
    let strip: StripSnapshot
    let actions: StripActions
    @Environment(\.theme) private var theme
    @State private var dragStartDb: Double?

    var body: some View {
        let ch = theme.channel(strip.color)
        HStack(spacing: 12) {
            HStack(spacing: 12) {
                StripBadge(strip: strip, size: 36)
                VStack(alignment: .leading, spacing: 3) {
                    Text(strip.name)
                        .font(Typeface.stripName)
                        .foregroundStyle(strip.listening || !strip.listenAllowed ? theme.ink : theme.ink3)
                        .lineLimit(1)
                    Text(strip.detailText)
                        .font(Typeface.detail)
                        .foregroundStyle(strip.talkers.isEmpty ? theme.ink3 : theme.channelText(strip.color))
                        .lineLimit(1)
                }
                Spacer(minLength: 0)
            }
            .frame(minHeight: 56)
            .contentShape(Rectangle())
            .onTapGesture {
                if strip.listenAllowed { actions.listen(strip.channel, !strip.listening) }
            }
            .simultaneousGesture(levelDrag)
            .accessibilityElement(children: .ignore)
            .accessibilityLabel("\(strip.strip) \(strip.name)")
            .accessibilityValue(listenValue(strip))
            .accessibilityAddTraits(strip.listenAllowed ? [.isButton, .isToggle] : [])
            .accessibilityAction {
                if strip.listenAllowed { actions.listen(strip.channel, !strip.listening) }
            }
            .accessibilityAdjustableAction { adjust(strip, $0, actions) }
            .accessibilityIdentifier("listen-\(strip.strip)")

            Group {
                if strip.talkAllowed {
                    TalkKey(strip: strip, large: false, actions: actions)
                } else {
                    ListenOnlyKey(large: false)
                }
            }
            .frame(width: 104)
            .frame(minHeight: 56)
            .fixedSize(horizontal: false, vertical: true)
        }
        .padding(.leading, 12)
        .padding(.trailing, 8)
        .padding(.vertical, 8)
        .frame(minHeight: 72)
        .background(RoundedRectangle(cornerRadius: 12).fill(strip.active ? theme.tint(strip.color, 0.16) : theme.surface))
        .overlay(
            RoundedRectangle(cornerRadius: 12)
                .strokeBorder(strip.active ? ch : theme.line, lineWidth: strip.active ? 2 : 1)
        )
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("strip-\(strip.strip)")
    }

    /// A mostly sideways drag on the name area sets the level (about 2 pt per step of the 0-100
    /// scale); vertical drags are left to the scroll view.
    private var levelDrag: some Gesture {
        DragGesture(minimumDistance: 12)
            .onChanged { v in
                guard strip.listenAllowed, abs(v.translation.width) > abs(v.translation.height) * 2 || dragStartDb != nil
                else { return }
                let start = dragStartDb ?? strip.levelDb
                dragStartDb = start
                let pct = Double(Level.percent(start)) + Double(v.translation.width) / 2
                let db = Level.db(percent: pct).rounded()
                if db != strip.levelDb.rounded() {
                    actions.level(strip.channel, db)
                }
            }
            .onEnded { _ in dragStartDb = nil }
    }
}

/// The iPad tile (approved mockups "Pad" and "PadPortrait"): badge and name, the talker line, the
/// talk key, and the listen row (level value as the listen toggle, the level bar).
struct StripTile: View {
    let strip: StripSnapshot
    let keyHeight: CGFloat
    let actions: StripActions
    @Environment(\.theme) private var theme

    var body: some View {
        let ch = theme.channel(strip.color)
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 10) {
                StripBadge(strip: strip, size: 34)
                Text(strip.name)
                    .font(Typeface.tileName)
                    .foregroundStyle(strip.listening || !strip.listenAllowed ? theme.ink : theme.ink3)
                    .lineLimit(1)
            }
            .accessibilityElement(children: .ignore)
            .accessibilityLabel("\(strip.strip) \(strip.name)")
            .accessibilityAddTraits(.isHeader)

            Text(talkerLine)
                .font(Typeface.label)
                .foregroundStyle(strip.talkers.isEmpty ? theme.ink3 : theme.channelText(strip.color))
                .lineLimit(1)

            Spacer(minLength: 0)

            Group {
                if strip.talkAllowed {
                    TalkKey(strip: strip, large: true, actions: actions)
                } else {
                    ListenOnlyKey(large: true)
                }
            }
            .frame(maxWidth: .infinity)
            .frame(height: keyHeight)

            ListenRow(strip: strip, actions: actions)
        }
        .padding(14)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .background(RoundedRectangle(cornerRadius: 14).fill(strip.active ? theme.tint(strip.color, 0.16) : theme.surface))
        .overlay(
            RoundedRectangle(cornerRadius: 14)
                .strokeBorder(strip.active ? ch : theme.line, lineWidth: strip.active ? 2 : 1)
        )
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("strip-\(strip.strip)")
    }

    private var talkerLine: String {
        if !strip.talkers.isEmpty { return strip.talkers.joined(separator: ", ") }
        if !strip.talkAllowed && strip.listenAllowed { return "Listen only" }
        return "Quiet"
    }
}

/// The iPad listen row: the level value (tap: listen on or off) and the level bar (tap or drag).
struct ListenRow: View {
    let strip: StripSnapshot
    let actions: StripActions
    @Environment(\.theme) private var theme

    var body: some View {
        let ch = theme.channel(strip.color)
        let pct = Level.percent(strip.levelDb)
        HStack(spacing: 10) {
            Button {
                if strip.listenAllowed { actions.listen(strip.channel, !strip.listening) }
            } label: {
                HStack(spacing: 6) {
                    Image(systemName: strip.listening ? "headphones" : "speaker.slash")
                        .font(Typeface.keyState)
                    Text(strip.listening ? "\(pct)" : "Off")
                        .font(Typeface.detail)
                        .monospacedDigit()
                }
                .foregroundStyle(strip.listening ? theme.ink2 : theme.ink3)
                .frame(minWidth: 56, minHeight: 44, alignment: .leading)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .disabled(!strip.listenAllowed)
            .accessibilityLabel("Listen \(strip.name)")
            .accessibilityValue(strip.listening ? "\(pct)" : "Off")
            .accessibilityAddTraits(.isToggle)
            .accessibilityIdentifier("listen-\(strip.strip)")

            GeometryReader { geo in
                ZStack(alignment: .leading) {
                    Capsule().fill(theme.line)
                    Capsule()
                        .fill(strip.listening ? ch : theme.ink3)
                        .frame(width: max(6, geo.size.width * CGFloat(pct) / 100))
                }
                .frame(height: 6)
                .frame(maxHeight: .infinity)
                .contentShape(Rectangle())
                .gesture(
                    DragGesture(minimumDistance: 0)
                        .onChanged { v in
                            guard strip.listenAllowed, geo.size.width > 0 else { return }
                            let db = Level.db(percent: Double(v.location.x / geo.size.width) * 100).rounded()
                            if db != strip.levelDb.rounded() { actions.level(strip.channel, db) }
                        })
            }
            .frame(minHeight: 44)
            .accessibilityElement()
            .accessibilityLabel("\(strip.name) level")
            .accessibilityValue("\(pct)")
            .accessibilityAdjustableAction { adjust(strip, $0, actions) }
            .accessibilityIdentifier("level-\(strip.strip)")
        }
    }
}
