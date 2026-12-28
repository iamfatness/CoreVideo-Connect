import ConnectCore
import ConnectKit
import SwiftUI

/// The channel panel. One `PanelStore` drives both layouts: the iPhone layout (full-width strips;
/// approved mockup "Main") in a compact width, the iPad layout in a regular width (landscape: the
/// channel tile grid, mockup "Pad"; portrait: two-column tiles, mockup "PadPortrait").
///
/// Seams for the next tasks: the tally edge and chip, the Comms ear, the keys row (Reply, All
/// talk, IFB), calls and the crew (Task 10) go in `PanelChrome`'s slots and the iPad sidebar;
/// sign-in and Your shows (Task 11) are screens of their own.
struct PanelView: View {
    @ObservedObject var model: AppModel
    @ObservedObject var store: PanelStore
    @Environment(\.horizontalSizeClass) private var sizeClass
    @Environment(\.theme) private var theme
    @State private var showSettings = false

    var body: some View {
        if let panel = store.panel {
            let actions = StripActions(
                press: { model.input(.press(channel: $0)) },
                release: { model.input(.release(channel: $0)) },
                latch: { model.input(.latch(channel: $0)) },
                listen: { model.input(.listen(channel: $0, on: $1)) },
                level: { model.input(.level(channel: $0, levelDb: $1)) })
            let status = PanelStatus.items(state: store.state, panel: panel, audio: model.audioStatus)
            Group {
                if sizeClass == .regular {
                    PadPanel(
                        model: model, panel: panel, status: status, actions: actions,
                        showSettings: $showSettings)
                } else {
                    PhonePanel(
                        model: model, panel: panel, status: status, actions: actions,
                        showSettings: $showSettings)
                }
            }
            .background(theme.ground.ignoresSafeArea())
            .sheet(isPresented: $showSettings) {
                SettingsSheet(show: panel.showName) {
                    showSettings = false
                    model.leave()
                }
                .presentationDetents([.medium])
            }
        }
    }
}

/// Runs a status bar's action.
@MainActor
func runStatus(_ item: StatusItem, _ model: AppModel) {
    switch item.id {
    case "audio": model.resumeAudio()
    case "link": model.retry()
    default: break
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

/// The settings button (sliders icon, 44 pt). Its sheet holds Leave; Task 10 adds the Comms ear
/// and sidetone.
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

struct SettingsSheet: View {
    let show: String
    let leave: () -> Void
    @Environment(\.colorScheme) private var scheme
    @State private var confirming = false

    var body: some View {
        let theme = Theme.of(scheme)
        VStack(alignment: .leading, spacing: 20) {
            Text(show)
                .font(Typeface.showName)
                .foregroundStyle(theme.ink)
                .fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 0)
            Button(role: .destructive) { confirming = true } label: {
                Text("Leave")
                    .font(Typeface.status)
                    .textCase(.uppercase)
                    .tracking(0.8)
                    .foregroundStyle(theme.bad)
                    .frame(maxWidth: .infinity, minHeight: 56)
                    .overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(theme.bad, lineWidth: 2))
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Leave")
            .accessibilityIdentifier("leave")
        }
        .padding(24)
        .alert(leaveTitle(show), isPresented: $confirming) {
            Button("Cancel", role: .cancel) {}
            Button("Leave", role: .destructive, action: leave)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .background(theme.ground.ignoresSafeArea())
        .environment(\.theme, theme)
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

/// iPhone (mockup "Main"): header (show name, link, settings), the mic row, status bars, the strips.
struct PhonePanel: View {
    @ObservedObject var model: AppModel
    let panel: PanelSnapshot
    let status: [StatusItem]
    let actions: StripActions
    @Binding var showSettings: Bool
    @Environment(\.theme) private var theme

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 10) {
                Text(panel.showName)
                    .font(Typeface.showName)
                    .foregroundStyle(theme.ink)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityAddTraits(.isHeader)
                Spacer(minLength: 0)
                LinkIcon(up: isUp)
                SettingsButton(shown: $showSettings)
            }
            .padding(.horizontal, 16)
            .padding(.top, 12)
            .padding(.bottom, 10)
            .overlay(alignment: .bottom) { Rectangle().fill(theme.line).frame(height: 1) }

            MicChip(model: model, panel: panel)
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
                }
                .padding(.horizontal, 16)
                .padding(.top, 4)
                .padding(.bottom, 16)
            }
        }
    }

    private var isUp: Bool {
        if case .live = model.store.state, panel.link == .up { return true }
        return false
    }
}

/// iPad (mockups "Pad", "PadPortrait"): one header row (show name, mic chip, link, member, settings),
/// status bars, then the tile grid: 3 columns in landscape, 2 in portrait. Task 10 adds the tally
/// chip, the Comms ear, the sidebar (landscape: IFB, crew, Reply, All-talk) and the IFB/call strip
/// (portrait).
struct PadPanel: View {
    @ObservedObject var model: AppModel
    let panel: PanelSnapshot
    let status: [StatusItem]
    let actions: StripActions
    @Binding var showSettings: Bool
    @Environment(\.theme) private var theme

    var body: some View {
        GeometryReader { geo in
            let landscape = geo.size.width > geo.size.height
            let columns = landscape ? 3 : 2
            VStack(spacing: 0) {
                header
                StatusBars(items: status) { runStatus($0, model) }
                    .padding(.horizontal, 20)
                    .padding(.top, status.isEmpty ? 0 : 12)
                grid(columns: columns, landscape: landscape, size: geo.size)
            }
        }
    }

    private var header: some View {
        HStack(spacing: 12) {
            Text(panel.showName)
                .font(Typeface.showName)
                .foregroundStyle(theme.ink)
                .fixedSize(horizontal: false, vertical: true)
                .accessibilityAddTraits(.isHeader)
            Spacer(minLength: 0)
            MicChip(model: model, panel: panel)
                .frame(minWidth: 150, idealWidth: 190, maxWidth: 190)
            LinkIcon(up: isUp)
            if !model.memberName.isEmpty {
                Text(model.memberName)
                    .font(Typeface.chip)
                    .foregroundStyle(theme.ink2)
                    .fixedSize(horizontal: false, vertical: true)
            }
            SettingsButton(shown: $showSettings)
        }
        .padding(.horizontal, 20)
        .padding(.vertical, 12)
        .overlay(alignment: .bottom) { Rectangle().fill(theme.line).frame(height: 1) }
    }

    private func grid(columns: Int, landscape: Bool, size: CGSize) -> some View {
        let gap: CGFloat = 12
        let visibleRows: CGFloat = landscape ? 2 : 3
        // The mockups fill the screen with 2 rows (landscape) or 3 (portrait); more channels scroll.
        let available = max(size.height - 120, 400)
        let rowHeight = max(220, (available - gap * (visibleRows - 1)) / visibleRows)
        let keyHeight: CGFloat = landscape ? 96 : 84
        return ScrollView {
            LazyVGrid(
                columns: Array(repeating: GridItem(.flexible(), spacing: gap), count: columns), spacing: gap
            ) {
                ForEach(panel.strips, id: \.channel) { strip in
                    StripTile(
                        strip: strip, keyHeight: keyHeight, minHeight: rowHeight, showsQuiet: landscape,
                        actions: actions)
                }
            }
            .padding(.horizontal, 20)
            .padding(.vertical, 16)
        }
    }

    private var isUp: Bool {
        if case .live = model.store.state, panel.link == .up { return true }
        return false
    }
}
