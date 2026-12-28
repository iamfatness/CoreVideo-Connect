import ConnectCore
import ConnectKit
import SwiftUI

/// The channel panel. One `PanelStore` drives both layouts: the iPhone layout (full-width strips;
/// approved mockup "Main") in a compact width, the iPad layout in a regular width (landscape: the
/// tile grid and the sidebar, mockup "Pad"; portrait: two-column tiles and the IFB + CALL strip,
/// mockup "PadPortrait"). Over both: the tally edge and the incoming-call sheet (mockup "Call").
/// Every control sends `PanelInput` only (`model.input`).
struct PanelView: View {
    @ObservedObject var model: AppModel
    @ObservedObject var store: PanelStore
    @Environment(\.horizontalSizeClass) private var sizeClass
    @Environment(\.theme) private var theme
    @State private var showSettings = false

    var body: some View {
        if let panel = store.panel {
            let send: Send = { model.input($0) }
            let actions = StripActions(
                press: { send(.press(channel: $0)) },
                release: { send(.release(channel: $0)) },
                latch: { send(.latch(channel: $0)) },
                listen: { send(.listen(channel: $0, on: $1)) },
                level: { send(.level(channel: $0, levelDb: $1)) },
                signal: { send(.callSignal(channel: $0)) },
                ack: { send(.signalAck(channel: $0)) })
            let status = PanelStatus.items(state: store.state, panel: panel, audio: model.audioStatus)
            let ringing = panel.ringingCall
            ZStack {
                if ringing == nil {
                    if sizeClass == .regular {
                        PadPanel(
                            model: model, panel: panel, status: status, actions: actions, send: send,
                            showSettings: $showSettings)
                    } else {
                        PhonePanel(
                            model: model, panel: panel, status: status, actions: actions, send: send,
                            showSettings: $showSettings)
                    }
                } else {
                    RingingGhost()
                }
                TallyEdge(tally: panel.tally)
                if let call = ringing {
                    IncomingCallSheet(call: call, show: panel.showName, send: send)
                        .transition(.move(edge: .bottom))
                }
            }
            .background(theme.ground.ignoresSafeArea())
            // The sheet replaces the panel: a held key's touch ends with its view, so momentary keys
            // are released (as when the app leaves the foreground); latches stay.
            .onChange(of: ringing?.call) { _, now in
                if now != nil { send(.releaseMomentary) }
            }
            .sheet(isPresented: $showSettings) {
                SettingsSheet(model: model, show: panel.showName) {
                    showSettings = false
                    model.leave()
                }
                .presentationDetents([.medium, .large])
            }
        }
    }
}

/// The panel's outline behind the incoming-call sheet (mockup "Call": rows without text), drawn
/// instead of the panel while the call rings.
struct RingingGhost: View {
    @Environment(\.theme) private var theme

    var body: some View {
        VStack(spacing: 8) {
            ForEach(0..<4, id: \.self) { _ in
                RoundedRectangle(cornerRadius: 12)
                    .fill(theme.surface)
                    .overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(theme.line, lineWidth: 1))
                    .frame(height: 72)
            }
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 16)
        .padding(.top, 72)
        .opacity(0.35)
        .accessibilityHidden(true)
    }
}

/// Runs a status bar's action.
@MainActor
func runStatus(_ item: StatusItem, _ model: AppModel) {
    switch item.id {
    case "audio": model.resumeAudio()
    case "link": model.retry()
    case "killed": model.input(.killDismiss)
    default: break
    }
}

/// The talent's IFB chip: solid IFB colour, "IFB" and who talks into this member's ear, while any
/// IFB to this member is keyed (web `IfbEar`).
struct IfbEarChip: View {
    let names: [String]
    @Environment(\.theme) private var theme

    var body: some View {
        if !names.isEmpty {
            let who = names.filter { !$0.isEmpty }.joined(separator: ", ")
            HStack(spacing: 6) {
                Image(systemName: "ear")
                    .font(Typeface.keyState)
                    .accessibilityHidden(true)
                Text("IFB")
                    .font(Typeface.status)
                    .tracking(1.0)
                if !who.isEmpty {
                    Text(who)
                        .font(Typeface.label)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            .foregroundStyle(theme.onChannel)
            .padding(.horizontal, 10)
            .padding(.vertical, 6)
            .frame(minHeight: 36)
            .background(RoundedRectangle(cornerRadius: 8).fill(theme.ifb))
            .accessibilityElement(children: .ignore)
            .accessibilityLabel("IFB")
            .accessibilityValue(who)
            .accessibilityAddTraits(.updatesFrequently)
            .accessibilityIdentifier("ifb-ear")
        }
    }
}

/// The member's live link: "Connected" (green), "Offline" (alert colour).
struct LinkIcon: View {
    let up: Bool
    @Environment(\.theme) private var theme

    var body: some View {
        Image(systemName: up ? "wifi" : "wifi.slash")
            .font(.system(.body, design: .default, weight: .semibold))
            .foregroundStyle(up ? theme.ok : theme.bad)
            .accessibilityLabel(up ? "Connected" : "Offline")
            .accessibilityIdentifier("link")
    }
}

/// The settings button (sliders icon, 44 pt). Its sheet holds Sidetone, Torch and Leave.
struct SettingsButton: View {
    @Binding var shown: Bool
    @Environment(\.theme) private var theme

    var body: some View {
        Button {
            shown = true
        } label: {
            Image(systemName: "slider.horizontal.3")
                .font(.system(.body, design: .default, weight: .semibold))
                .foregroundStyle(theme.ink2)
                .frame(width: 44, height: 44)
                .background(RoundedRectangle(cornerRadius: 10).fill(theme.surface))
                .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(theme.line, lineWidth: 1))
        }
        .buttonStyle(.plain)
        .accessibilityLabel("Settings")
        .accessibilityIdentifier("settings")
    }
}

/// The mic chip: "Mic" and a live level meter, or "Listen only" (no permission or no input). During
/// an audio interruption the status bar says so; the chip stays "Mic" with an empty meter.
struct MicChip: View {
    @ObservedObject var model: AppModel
    let panel: PanelSnapshot
    @Environment(\.theme) private var theme

    var body: some View {
        let interrupted = model.audioStatus == .interrupted || model.audioStatus == .resumeNeeded
        let listenOnly = panel.mic == .missing && !interrupted
        HStack(spacing: 8) {
            Image(systemName: listenOnly ? "mic.slash" : "mic")
                .font(Typeface.keyState)
                .foregroundStyle(listenOnly ? theme.bad : theme.ink2)
            Text(listenOnly ? "Listen only" : "Mic")
                .font(Typeface.chip)
                .foregroundStyle(listenOnly ? theme.bad : theme.ink)
            if !listenOnly {
                if model.liveMeter && !interrupted {
                    TimelineView(.periodic(from: .now, by: 1.0 / 15)) { _ in
                        MeterBar(level: Double(model.micLevel()))
                    }
                } else {
                    MeterBar(level: interrupted ? 0 : 0.5)
                }
            }
        }
        .padding(.horizontal, 10)
        .frame(minHeight: 36)
        .background(RoundedRectangle(cornerRadius: 8).fill(theme.raise))
        .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(theme.line, lineWidth: 1))
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(listenOnly ? "Listen only" : "Mic")
        .accessibilityIdentifier("mic")
    }
}

struct MeterBar: View {
    /// Peak amplitude, 0...1 (shown on a dB-like curve so speech moves it).
    let level: Double
    @Environment(\.theme) private var theme

    var body: some View {
        let db = 20 * log10(max(level, 1e-4))
        let fill = min(max((db + 60) / 60, 0), 1)
        GeometryReader { geo in
            ZStack(alignment: .leading) {
                Capsule().fill(theme.line)
                Capsule().fill(theme.ok).frame(width: geo.size.width * fill)
            }
        }
        .frame(height: 6)
        .accessibilityHidden(true)
    }
}


/// A card on the iPad (sidebar sections, the portrait IFB strip).
private struct Card<Content: View>: View {
    @ViewBuilder let content: Content
    @Environment(\.theme) private var theme

    var body: some View {
        VStack(alignment: .leading, spacing: 10) { content }
            .padding(14)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(RoundedRectangle(cornerRadius: 14).fill(theme.surface))
            .overlay(RoundedRectangle(cornerRadius: 14).strokeBorder(theme.line, lineWidth: 1))
    }
}

/// iPhone (mockup "Main"): the tally bar, the header (show name, IFB chip, link, settings), the
/// Comms ear and mic row, status bars, the strips, feeds and crew (scrolling), then at the foot the
/// IFB keys, the calls and the dock (REPLY, ALL).
struct PhonePanel: View {
    @ObservedObject var model: AppModel
    let panel: PanelSnapshot
    let status: [StatusItem]
    let actions: StripActions
    let send: Send
    @Binding var showSettings: Bool
    @Environment(\.theme) private var theme

    var body: some View {
        let ducked = !panel.ifbToMe.isEmpty
        VStack(spacing: 0) {
            if let t = panel.tally {
                TallyBar(tally: t, torch: model.torchLit)
            }
            HStack(spacing: 10) {
                Text(panel.showName)
                    .font(Typeface.showName)
                    .foregroundStyle(theme.ink)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityAddTraits(.isHeader)
                Spacer(minLength: 0)
                IfbEarChip(names: panel.ifbToMe)
                LinkIcon(up: isUp)
                SettingsButton(shown: $showSettings)
            }
            .padding(.horizontal, 16)
            .padding(.top, 12)
            .padding(.bottom, 10)
            .overlay(alignment: .bottom) { Rectangle().fill(theme.line).frame(height: 1) }

            HStack(spacing: 8) {
                EarPicker(model: model)
                MicChip(model: model, panel: panel)
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 10)

            StatusBars(items: status) { runStatus($0, model) }
                .padding(.horizontal, 16)
                .padding(.bottom, status.isEmpty ? 0 : 8)

            ScrollView {
                // Not lazy: every strip stays laid out (a recycled row cannot answer the Dynamic Type
                // audit, and a show has at most 128 channels).
                VStack(spacing: 8) {
                    ForEach(panel.strips, id: \.channel) { strip in
                        StripRow(strip: strip, actions: actions)
                    }
                    ForEach(Array(panel.feeds.enumerated()), id: \.element.feed) { i, f in
                        FeedRow(feed: f, index: i, ducked: ducked, send: send)
                    }
                    CrewPills(panel: panel, send: send)
                        .padding(.top, 8)
                }
                .padding(.horizontal, 16)
                .padding(.top, 4)
                .padding(.bottom, 16)
            }

            foot
        }
    }

    @ViewBuilder private var foot: some View {
        if !panel.ifbs.isEmpty || !panel.callBars.isEmpty {
            VStack(spacing: 10) {
                IfbRow(panel: panel, send: send)
                CallBars(panel: panel, send: send)
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 10)
        }
        if panel.showReply || panel.allTalkGrant {
            KeysDock(panel: panel, send: send)
                .padding(.horizontal, 16)
                .padding(.top, 12)
                .padding(.bottom, 12)
                .background(theme.surface.ignoresSafeArea(edges: .bottom))
                .overlay(alignment: .top) { Rectangle().fill(theme.line).frame(height: 1) }
        }
    }

    private var isUp: Bool {
        if case .live = model.store.state, panel.link == .up { return true }
        return false
    }
}

/// iPad (mockups "Pad", "PadPortrait"). Landscape: the header (tally chip, show name, Comms ear,
/// mic, link, member, settings), the 3-column tile grid and the sidebar (IFB, CREW, calls, REPLY,
/// ALL-TALK). Portrait: the tally bar, the header, the 2-column grid, then the IFB + CALL strip, the
/// calls and REPLY / ALL-TALK.
struct PadPanel: View {
    @ObservedObject var model: AppModel
    let panel: PanelSnapshot
    let status: [StatusItem]
    let actions: StripActions
    let send: Send
    @Binding var showSettings: Bool
    @Environment(\.theme) private var theme

    var body: some View {
        GeometryReader { geo in
            let landscape = geo.size.width > geo.size.height
            VStack(spacing: 0) {
                if !landscape, let t = panel.tally {
                    TallyBar(tally: t, torch: model.torchLit)
                }
                header(landscape: landscape)
                StatusBars(items: status) { runStatus($0, model) }
                    .padding(.horizontal, 20)
                    .padding(.top, status.isEmpty ? 0 : 12)
                if landscape {
                    HStack(alignment: .top, spacing: 12) {
                        grid(columns: 3, rows: 2, keyHeight: 96, quiet: true)
                        sidebar
                            .frame(width: 300)
                            .padding(.vertical, 16)
                            .padding(.trailing, 20)
                    }
                } else {
                    grid(columns: 2, rows: 3, keyHeight: 84, quiet: false)
                    portraitFoot
                }
            }
        }
    }

    // MARK: Header

    private func header(landscape: Bool) -> some View {
        HStack(spacing: 12) {
            if landscape, let t = panel.tally { TallyChip(tally: t, torch: model.torchLit) }
            showName
            Spacer(minLength: 0)
            IfbEarChip(names: panel.ifbToMe)
            EarPicker(model: model)
            mic
            trailing
        }
        .padding(.horizontal, 20)
        .padding(.vertical, 12)
        .overlay(alignment: .bottom) { Rectangle().fill(theme.line).frame(height: 1) }
    }

    private var showName: some View {
        Text(panel.showName)
            .font(Typeface.showName)
            .foregroundStyle(theme.ink)
            .fixedSize(horizontal: false, vertical: true)
            .accessibilityAddTraits(.isHeader)
    }

    private var mic: some View {
        MicChip(model: model, panel: panel)
            .frame(minWidth: 150, idealWidth: 190, maxWidth: 190)
    }

    @ViewBuilder private var trailing: some View {
        LinkIcon(up: isUp)
        if !model.memberName.isEmpty {
            Text(model.memberName)
                .font(Typeface.chip)
                .foregroundStyle(theme.ink2)
                .fixedSize(horizontal: false, vertical: true)
        }
        SettingsButton(shown: $showSettings)
    }

    // MARK: Grid

    private func grid(columns: Int, rows: CGFloat, keyHeight: CGFloat, quiet: Bool) -> some View {
        let gap: CGFloat = 12
        let ducked = !panel.ifbToMe.isEmpty
        return GeometryReader { g in
            // The mockups fill the visible area with 2 rows (landscape) or 3 (portrait); more scroll.
            let rowHeight = max(220, (g.size.height - 32 - gap * (rows - 1)) / rows)
            ScrollView {
                // Not lazy: every tile stays laid out and in the accessibility tree (a show has at
                // most 128 channels).
                EqualRows(minItemWidth: 0, spacing: gap, columns: columns) {
                    ForEach(panel.strips, id: \.channel) { strip in
                        StripTile(
                            strip: strip, keyHeight: keyHeight, minHeight: rowHeight, showsQuiet: quiet,
                            actions: actions)
                    }
                    ForEach(Array(panel.feeds.enumerated()), id: \.element.feed) { i, f in
                        FeedTile(
                            feed: f, index: i, ducked: ducked, keyHeight: keyHeight, minHeight: rowHeight, send: send)
                    }
                }
                .padding(.horizontal, 20)
                .padding(.vertical, 16)
            }
        }
    }

    // MARK: Landscape sidebar

    private var sidebar: some View {
        VStack(spacing: 12) {
            ScrollView {
                VStack(spacing: 12) {
                    if !panel.ifbs.isEmpty {
                        Card {
                            SectionLabel("IFB")
                            IfbKeys(panel: panel, minHeight: 52, minWidth: 110, send: send)
                        }
                    }
                    if !panel.crew.isEmpty {
                        Card { CrewList(panel: panel, send: send) }
                    }
                    CallBars(panel: panel, send: send)
                }
            }
            if panel.showReply {
                ReplyKey(panel: panel, label: "REPLY", minHeight: 72, send: send)
            }
            if panel.allTalkGrant {
                AllKey(panel: panel, label: "ALL-TALK", minHeight: 64, send: send)
            }
        }
    }

    // MARK: Portrait foot

    @ViewBuilder private var portraitFoot: some View {
        let hasStrip = !panel.ifbs.isEmpty || !panel.crew.isEmpty
        let hasKeys = panel.showReply || panel.allTalkGrant
        if hasStrip || hasKeys || !panel.callBars.isEmpty {
            VStack(spacing: 12) {
                CallBars(panel: panel, send: send)
                if hasStrip {
                    HStack(alignment: .top, spacing: 12) {
                        ifbGroup
                        crewGroup
                    }
                }
                if hasKeys {
                    HStack(spacing: 12) {
                        if panel.showReply {
                            ReplyKey(panel: panel, label: "REPLY", minHeight: 72, send: send)
                        }
                        if panel.allTalkGrant {
                            AllKey(panel: panel, label: "ALL-TALK", minHeight: 72, send: send)
                        }
                    }
                }
            }
            .padding(.horizontal, 20)
            .padding(.vertical, 12)
            .overlay(alignment: .top) { Rectangle().fill(theme.line).frame(height: 1) }
        }
    }

    @ViewBuilder private var ifbGroup: some View {
        if !panel.ifbs.isEmpty {
            Card {
                HStack(spacing: 8) {
                    SectionLabel("IFB")
                    IfbKeys(panel: panel, minHeight: 52, minWidth: 96, send: send)
                }
            }
        }
    }

    @ViewBuilder private var crewGroup: some View {
        if !panel.crew.isEmpty {
            Card { CrewPills(panel: panel, send: send) }
        }
    }

    private var isUp: Bool {
        if case .live = model.store.state, panel.link == .up { return true }
        return false
    }
}
