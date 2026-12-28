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
    /// Sends a call signal on the channel (its strip's "Call": context menu and VoiceOver action).
    var signal: (UInt16) -> Void = { _ in }
    /// Acknowledges a received call signal (a tap on its strip).
    var ack: (UInt16) -> Void = { _ in }
    /// A held key's view went away (the layout is rebuilt): `releaseMomentary`, never read as a tap.
    var teardown: () -> Void = {}
}

/// How a strip shows a received call signal (web R41): it flashes 3 s (2 Hz; a static highlight
/// under Reduce Motion), then holds a steady tint and a 3 pt border until acknowledged. The value is
/// the strip container's accessibility value, read by the UI tests.
enum SignalLook: Equatable {
    case none
    case flashing
    case highlighted
    case held

    init(_ s: StripSnapshot, reduceMotion: Bool) {
        if s.signalFrom == nil {
            self = .none
        } else if s.signalFlashing {
            self = reduceMotion ? .highlighted : .flashing
        } else {
            self = .held
        }
    }

    var value: String {
        switch self {
        case .none: return ""
        case .flashing: return "Flashing"
        case .highlighted: return "Highlighted"
        case .held: return "Held"
        }
    }
}

/// Reduce Motion (Debug UI tests may force it with `-reduce-motion YES`).
func motionReduced(_ env: Bool) -> Bool {
    #if DEBUG
    return env || UserDefaults.standard.bool(forKey: "reduce-motion")
    #else
    return env
    #endif
}

/// A strip's background and border: the surface, the active tint, or the call signal's look.
struct StripBackground: View {
    let strip: StripSnapshot
    let look: SignalLook
    let corner: CGFloat
    @Environment(\.theme) private var theme

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: corner)
        let ch = theme.channel(strip.color)
        let base = strip.active ? theme.tint(strip.color, 0.16) : theme.surface
        Group {
            switch look {
            case .none:
                shape.fill(base)
                    .overlay(shape.strokeBorder(strip.active ? ch : theme.line, lineWidth: strip.active ? 2 : 1))
            case .held:
                shape.fill(theme.tint(strip.color, 0.30))
                    .overlay(shape.strokeBorder(ch, lineWidth: 3))
            case .highlighted:
                shape.fill(theme.tint(strip.color, 0.42))
                    .overlay(shape.strokeBorder(ch, lineWidth: 3))
            case .flashing:
                TimelineView(.periodic(from: .now, by: 0.25)) { ctx in
                    let lit = Int(ctx.date.timeIntervalSinceReferenceDate * 4) % 2 == 0
                    shape.fill(lit ? theme.tint(strip.color, 0.42) : base)
                        .overlay(shape.strokeBorder(ch, lineWidth: 3))
                }
            }
        }
        .accessibilityHidden(true)
    }
}

extension StripSnapshot {
    /// The secondary line: who talks, else the listen state.
    var detailText: String {
        if !talkers.isEmpty { return talkers.joined(separator: ", ") }
        if let s = signalText { return s }
        if !talkAllowed && listenAllowed { return "Listen only" }
        if listenAllowed { return listening ? "Listen \(Level.percent(levelDb))" : "Listen off" }
        return ""
    }

    /// "Call · <name>" (or "Call") while a received call signal is not acknowledged.
    var signalText: String? {
        signalFrom.map { $0.isEmpty ? "Call" : "Call · \($0)" }
    }

    var keyStateText: String {
        switch talk {
        case .held: return "Talking"
        case .latched: return "Latched"
        case .off: return ""
        }
    }
}

// Layout rule (accessibility audit, Dynamic Type): no text is truncated and no frame caps a text's
// height. Keys and rows have the mockup's sizes as minimums and grow with their labels.

/// The talk key: press and hold talks, a tap latches, a press on a latched key unlatches (the
/// core's rule). Touch down and up are sent as they happen (a cancelled touch releases).
/// VoiceOver: a button "Talk <channel>" whose activation toggles the latch, with "Latch" /
/// "Unlatch" actions; value "Talking" / "Latched".
struct TalkKey: View {
    let strip: StripSnapshot
    let large: Bool
    /// The key's smallest size (iPhone 104 x 56 pt; iPad the tile's width, 96 / 84 pt tall).
    let minWidth: CGFloat
    let minHeight: CGFloat
    let actions: StripActions
    @Environment(\.theme) private var theme
    @GestureState private var pressing = false
    /// The press was sent (touch down), its release not yet.
    @State private var down = false

    var body: some View {
        let ch = theme.channel(strip.color)
        let on = strip.talk != .off
        let enabled = strip.canTalk
        let shape = RoundedRectangle(cornerRadius: large ? 12 : 10)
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
                    .font(Typeface.keyMode)
                    .tracking(0.6)
            }
        }
        .multilineTextAlignment(.center)
        .fixedSize(horizontal: false, vertical: true)
        .foregroundStyle(on ? theme.onChannel : (enabled ? theme.channelText(strip.color) : theme.ink3))
        .padding(.horizontal, 10)
        .padding(.vertical, 8)
        .frame(minWidth: minWidth, maxWidth: large ? .infinity : nil, minHeight: minHeight)
        .background(shape.fill(on ? ch : Color.clear))
        .overlay(
            shape.strokeBorder(
                enabled ? ch : theme.line, style: StrokeStyle(lineWidth: 2, dash: enabled ? [] : [6, 4]))
        )
        .contentShape(Rectangle())
        .gesture(
            DragGesture(minimumDistance: 0)
                .updating($pressing) { _, state, _ in state = true }
                .onChanged { _ in
                    if !down {
                        down = true
                        actions.press(strip.channel)
                    }
                }
                .onEnded { _ in
                    if down {
                        down = false
                        actions.release(strip.channel)
                    }
                },
            including: enabled ? .all : .none
        )
        // A cancelled touch (no onEnded) resets the gesture state: release then.
        .onChange(of: pressing) { _, now in
            if !now, down {
                down = false
                actions.release(strip.channel)
            }
        }
        // The key's view goes away mid-hold (rotation, Split View: the layout is rebuilt): release
        // every momentary key; an ordinary release within 260 ms of the press would latch.
        .onDisappear {
            if down {
                down = false
                actions.teardown()
            }
        }
        // One element on the key itself (not a stand-in view: the audit lays a stand-in's label out
        // in the key's frame and reports it clipped).
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("Talk \(strip.name)")
        .accessibilityValue(strip.keyStateText)
        .accessibilityAddTraits(.isButton)
        .accessibilityAction { if enabled { actions.latch(strip.channel) } }
        .accessibilityAction(named: strip.talk == .latched ? "Unlatch" : "Latch") {
            if enabled { actions.latch(strip.channel) }
        }
        .disabled(!enabled)
        .accessibilityIdentifier("talk-\(strip.strip)")
    }
}

/// A listen-only assignment's key position: the mockup's dashed "LISTEN". Not a control; VoiceOver
/// reads it as "Listen only".
struct ListenOnlyKey: View {
    let large: Bool
    let minWidth: CGFloat
    let minHeight: CGFloat
    @Environment(\.theme) private var theme

    var body: some View {
        Text("LISTEN")
            .font(large ? Typeface.keyLarge : Typeface.key)
            .tracking(1.0)
            .multilineTextAlignment(.center)
            .fixedSize(horizontal: false, vertical: true)
            .foregroundStyle(theme.ink3)
            .padding(.horizontal, 10)
            .padding(.vertical, 8)
            .frame(minWidth: minWidth, maxWidth: large ? .infinity : nil, minHeight: minHeight)
            .overlay(
                RoundedRectangle(cornerRadius: large ? 12 : 10)
                    .strokeBorder(theme.line, style: StrokeStyle(lineWidth: 2, dash: [6, 4]))
            )
            .accessibilityElement(children: .ignore)
            .accessibilityLabel("Listen only")
    }
}

/// The strip number badge in the channel colour (read as part of its strip's label).
struct StripBadge: View {
    let strip: StripSnapshot
    let size: CGFloat
    @Environment(\.theme) private var theme

    var body: some View {
        Text("\(strip.strip)")
            .font(Typeface.badge)
            .foregroundStyle(theme.onChannel)
            .fixedSize()
            .padding(.horizontal, 4)
            .frame(minWidth: size, minHeight: size)
            .background(RoundedRectangle(cornerRadius: 8).fill(theme.channel(strip.color)))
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

/// The secondary line's colour: talkers in the channel colour; otherwise the third ink, the second
/// on an active (tinted) strip so it keeps its contrast there.
private func detailInk(_ strip: StripSnapshot, _ theme: Theme) -> Color {
    if strip.signalFrom != nil { return theme.ink }
    if !strip.talkers.isEmpty { return theme.channelText(strip.color) }
    return strip.active ? theme.ink2 : theme.ink3
}

private func listenValue(_ strip: StripSnapshot) -> String {
    var parts: [String] = []
    if !strip.talkers.isEmpty { parts.append(strip.talkers.joined(separator: ", ")) }
    if let s = strip.signalText { parts.append(s) }
    if strip.listenAllowed {
        parts.append(strip.listening ? "Listen \(Level.percent(strip.levelDb))" : "Listen off")
    }
    if !strip.talkAllowed { parts.append("Listen only") }
    return parts.joined(separator: ", ")
}

/// The iPhone strip (approved mockup "Main"): a full-width row, badge, channel name and its
/// secondary line (talkers, or the listen state), the talk key on the trailing side (104 x 56 pt at
/// least). The name area is the listen control: a tap toggles listening, a sideways drag sets the
/// level.
struct StripRow: View {
    let strip: StripSnapshot
    let actions: StripActions
    @Environment(\.theme) private var theme
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var dragStartDb: Double?

    /// The name area's tap: acknowledges a received call signal, else toggles listening.
    private func nameTap() {
        if strip.signalFrom != nil {
            actions.ack(strip.channel)
        } else if strip.listenAllowed {
            actions.listen(strip.channel, !strip.listening)
        }
    }

    var body: some View {
        let look = SignalLook(strip, reduceMotion: motionReduced(reduceMotion))
        HStack(spacing: 12) {
            HStack(spacing: 12) {
                StripBadge(strip: strip, size: 36)
                VStack(alignment: .leading, spacing: 3) {
                    Text(strip.name)
                        .font(Typeface.stripName)
                        .foregroundStyle(strip.listening || !strip.listenAllowed ? theme.ink : theme.ink3)
                        .fixedSize(horizontal: false, vertical: true)
                    Text(strip.detailText)
                        .font(Typeface.detail)
                        .foregroundStyle(detailInk(strip, theme))
                        .fixedSize(horizontal: false, vertical: true)
                }
                Spacer(minLength: 0)
            }
            .frame(minHeight: 56)
            .contentShape(Rectangle())
            .onTapGesture(perform: nameTap)
            .simultaneousGesture(levelDrag)
            .contextMenu {
                if strip.talkAllowed {
                    Button {
                        actions.signal(strip.channel)
                    } label: {
                        Label("Call", systemImage: "bolt.fill")
                    }
                    .disabled(!strip.canSignal)
                }
            }
            .accessibilityElement(children: .ignore)
            .accessibilityLabel("\(strip.strip) \(strip.name)")
            .accessibilityValue(listenValue(strip))
            .accessibilityAddTraits(strip.listenAllowed || strip.signalFrom != nil ? [.isButton, .isToggle] : [])
            .accessibilityAction { nameTap() }
            .accessibilityAdjustableAction { adjust(strip, $0, actions) }
            .modifier(SignalAction(strip: strip, actions: actions))
            .accessibilityIdentifier("listen-\(strip.strip)")

            Group {
                if strip.talkAllowed {
                    TalkKey(strip: strip, large: false, minWidth: 104, minHeight: 56, actions: actions)
                } else {
                    ListenOnlyKey(large: false, minWidth: 104, minHeight: 56)
                }
            }
            .fixedSize()
        }
        .padding(.leading, 12)
        .padding(.trailing, 8)
        .padding(.vertical, 8)
        .frame(minHeight: 72)
        .background(StripBackground(strip: strip, look: look, corner: 12))
        .accessibilityElement(children: .contain)
        .accessibilityValue(look.value)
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
    /// The tile's height when its text fits (the mockup fills the screen with 2 or 3 rows).
    let minHeight: CGFloat
    /// "Quiet" on a channel nobody talks on (landscape).
    let showsQuiet: Bool
    let actions: StripActions
    @Environment(\.theme) private var theme
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        let look = SignalLook(strip, reduceMotion: motionReduced(reduceMotion))
        let pending = strip.signalFrom != nil
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 10) {
                StripBadge(strip: strip, size: 34)
                Text(strip.name)
                    .font(Typeface.tileName)
                    .foregroundStyle(strip.listening || !strip.listenAllowed ? theme.ink : theme.ink3)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .contentShape(Rectangle())
            .onTapGesture { if pending { actions.ack(strip.channel) } }
            .contextMenu {
                if strip.talkAllowed {
                    Button {
                        actions.signal(strip.channel)
                    } label: {
                        Label("Call", systemImage: "bolt.fill")
                    }
                    .disabled(!strip.canSignal)
                }
            }
            .accessibilityElement(children: .ignore)
            .accessibilityLabel("\(strip.strip) \(strip.name)")
            .accessibilityValue(strip.signalText ?? "")
            .accessibilityAddTraits(pending ? [.isHeader, .isButton] : .isHeader)
            .accessibilityAction { if pending { actions.ack(strip.channel) } }
            .modifier(SignalAction(strip: strip, actions: actions))
            .accessibilityIdentifier("head-\(strip.strip)")

            if let line = talkerLine {
                Text(line)
                    .font(Typeface.label)
                    .foregroundStyle(detailInk(strip, theme))
                    .fixedSize(horizontal: false, vertical: true)
            }

            Spacer(minLength: 0)

            Group {
                if strip.talkAllowed {
                    TalkKey(strip: strip, large: true, minWidth: 0, minHeight: keyHeight, actions: actions)
                } else {
                    ListenOnlyKey(large: true, minWidth: 0, minHeight: keyHeight)
                }
            }
            .fixedSize(horizontal: false, vertical: true)

            ListenRow(strip: strip, actions: actions)
        }
        .padding(14)
        // At least the mockup's height (the ideal height is offered when the grid leaves the height
        // open, so the key sits at the foot); taller under large Dynamic Type instead of clipping.
        .frame(maxWidth: .infinity, minHeight: minHeight, idealHeight: minHeight, alignment: .topLeading)
        .background(StripBackground(strip: strip, look: look, corner: 14))
        .accessibilityElement(children: .contain)
        .accessibilityValue(look.value)
        .accessibilityIdentifier("strip-\(strip.strip)")
    }

    /// Talkers, "Call · <name>", "Listen only", or "Quiet" (landscape mockup; portrait shows no line).
    private var talkerLine: String? {
        if !strip.talkers.isEmpty { return strip.talkers.joined(separator: ", ") }
        if let s = strip.signalText { return s }
        if !strip.talkAllowed && strip.listenAllowed { return "Listen only" }
        return showsQuiet ? "Quiet" : nil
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
                        .accessibilityHidden(true)
                    Text(strip.listening ? "\(pct)" : "Off")
                        .font(Typeface.detail)
                        .monospacedDigit()
                        .fixedSize()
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

/// The strip's "Call" VoiceOver action: sends a call signal on its channel (when the member may
/// talk there and the 3 s lock allows).
struct SignalAction: ViewModifier {
    let strip: StripSnapshot
    let actions: StripActions

    func body(content: Content) -> some View {
        if strip.talkAllowed && strip.canSignal {
            content.accessibilityAction(named: "Call") { actions.signal(strip.channel) }
        } else {
            content
        }
    }
}
