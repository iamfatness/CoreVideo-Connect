import ConnectCore
import ConnectKit
import CoreTransferable
import SwiftUI
import UniformTypeIdentifiers

/// The latency probe (plan Task 12, decision 17), full screen from the Settings sheet: the talk
/// channel (Off or a channel the member may talk on), Start/Stop, Share JSON (the report as
/// `connect-probe pair` reads it) and the last run's numbers. Probe mode in the core replaces the mic
/// with the probe and latches only the chosen channel; Stop, Done or the view going away leaves it
/// (the latch goes, the mic comes back). Labels and values only.
struct ProbeView: View {
    @ObservedObject var model: AppModel
    @ObservedObject var store: PanelStore
    let done: () -> Void
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        let theme = Theme.of(scheme)
        ScrollView {
            VStack(alignment: .leading, spacing: 20) {
                HStack {
                    Text("Probe")
                        .font(Typeface.showName)
                        .foregroundStyle(theme.ink)
                        .accessibilityAddTraits(.isHeader)
                    Spacer()
                    Button(action: done) {
                        Text("Done")
                            .font(Typeface.label)
                            .foregroundStyle(theme.ink)
                            .frame(minWidth: 44, minHeight: 44)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityIdentifier("probe-done")
                }

                channels(theme)
                startStop(theme)

                if let r = model.probeReport {
                    ShareLink(
                        item: ProbeFile(json: probeReportJson(report: r)),
                        preview: SharePreview("probe.json")
                    ) {
                        Text("Share JSON")
                            .font(Typeface.status)
                            .textCase(.uppercase)
                            .tracking(0.8)
                            .foregroundStyle(theme.ink)
                            .frame(maxWidth: .infinity, minHeight: 56)
                            .overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(theme.line, lineWidth: 2))
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityIdentifier("probe-share")
                    ProbeNumbers(report: r)
                }
            }
            .padding(24)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .background(theme.ground.ignoresSafeArea())
        .environment(\.theme, theme)
        .onAppear { model.defaultProbeChannel() }
        // Leaving the view leaves probe mode: the latch never outlives it.
        .onDisappear { model.stopProbe() }
    }

    /// The channels the member may talk on, as the strips list them.
    private var talkable: [StripSnapshot] {
        (store.panel?.strips ?? []).filter(\.talkAllowed)
    }

    @ViewBuilder private func channels(_ theme: Theme) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("Talk")
                .font(Typeface.label)
                .foregroundStyle(theme.ink2)
            FlowRow(spacing: 8) {
                choice(theme, label: "Off", id: "probe-channel-off", channel: nil)
                ForEach(talkable, id: \.channel) { s in
                    choice(theme, label: s.name, id: "probe-channel-\(s.channel)", channel: s.channel)
                }
            }
            .accessibilityElement(children: .contain)
        }
    }

    private func choice(_ theme: Theme, label: String, id: String, channel: UInt16?) -> some View {
        let on = model.probeChannel == channel
        return Button {
            model.probeChannel = channel
        } label: {
            Text(label)
                .font(Typeface.chip)
                .foregroundStyle(on ? theme.onInverse : theme.ink)
                .fixedSize(horizontal: false, vertical: true)
                .padding(.horizontal, 14)
                .frame(minHeight: 44)
                .background(RoundedRectangle(cornerRadius: 8).fill(on ? theme.inverse : theme.raise))
                .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(theme.line, lineWidth: 1))
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(model.probing)
        .accessibilityLabel(label)
        .accessibilityAddTraits(on ? .isSelected : [])
        .accessibilityIdentifier(id)
    }

    private func startStop(_ theme: Theme) -> some View {
        let running = model.probing
        let enabled = running || model.canProbe
        return Button {
            if running {
                model.stopProbe()
            } else {
                model.startProbe()
            }
        } label: {
            Text(running ? "Stop" : "Start")
                .font(Typeface.status)
                .textCase(.uppercase)
                .tracking(0.8)
                .foregroundStyle(running ? theme.onInverse : theme.ink)
                .frame(maxWidth: .infinity, minHeight: 56)
                .background(RoundedRectangle(cornerRadius: 12).fill(running ? theme.inverse : Color.clear))
                .overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(running ? theme.inverse : theme.line, lineWidth: 2))
                .contentShape(Rectangle())
                .opacity(enabled ? 1 : 0.5)
        }
        .buttonStyle(.plain)
        .disabled(!enabled)
        .accessibilityLabel(running ? "Stop" : "Start")
        .accessibilityIdentifier("probe-start")
    }
}

/// The report's numbers: one labelled value per full-width row, each at least 44 pt tall. (An
/// adaptive grid failed the audit: a lazy grid's text did not follow Dynamic Type, and narrow cells
/// clipped a label at large sizes.)
struct ProbeNumbers: View {
    let report: ProbeReport
    @Environment(\.theme) private var theme

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            ForEach(Self.rows(report)) { row in
                HStack(alignment: .firstTextBaseline, spacing: 12) {
                    Text(row.label)
                        .font(Typeface.label)
                        .foregroundStyle(theme.ink2)
                        .fixedSize(horizontal: false, vertical: true)
                    Spacer(minLength: 8)
                    Text(row.value)
                        .font(Typeface.detail)
                        .monospacedDigit()
                        .foregroundStyle(theme.ink)
                        .multilineTextAlignment(.trailing)
                        .fixedSize(horizontal: false, vertical: true)
                }
                .padding(.horizontal, 12)
                .padding(.vertical, 8)
                .frame(maxWidth: .infinity, minHeight: 44)
                .background(RoundedRectangle(cornerRadius: 10).fill(theme.surface))
                .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(theme.line, lineWidth: 1))
                .accessibilityElement(children: .ignore)
                .accessibilityLabel(row.label)
                .accessibilityValue(row.value)
                .accessibilityIdentifier("probe-\(row.id)")
            }
        }
    }

    struct Row: Identifiable {
        let id: String
        let label: String
        let value: String
    }

    /// Every number of a report, labelled.
    static func rows(_ r: ProbeReport) -> [Row] {
        [
            Row(id: "seconds", label: "Seconds", value: String(format: "%.0f", r.seconds)),
            Row(id: "emitted", label: "Emitted", value: "\(r.emittedNodeMs.count)"),
            Row(id: "heard", label: "Heard", value: "\(r.heardNodeMs.count)"),
            Row(id: "rtt", label: "RTT p50", value: ms(r.rttMsP50)),
            Row(id: "input", label: "Input", value: ms(r.inputLatencyMs)),
            Row(id: "output", label: "Output", value: ms(r.outputLatencyMs)),
            Row(id: "io-buffer", label: "IO buffer", value: ms(r.ioBufferMs)),
            Row(id: "jitter", label: "Jitter p95", value: ms(r.jitterTargetMsP95)),
            Row(id: "underruns", label: "Underruns", value: "\(r.underruns)"),
            Row(id: "route", label: "Route", value: r.route),
            Row(id: "network", label: "Network", value: r.network),
            Row(id: "path", label: "Path", value: r.mediaPath.isEmpty ? "\u{2014}" : r.mediaPath),
        ]
    }

    private static func ms(_ v: Double) -> String {
        String(format: "%.1f ms", v)
    }
}

/// The report as a `.json` file for the share sheet (AirDrop to the Mac running `connect-probe`).
struct ProbeFile: Transferable {
    let json: String

    static var transferRepresentation: some TransferRepresentation {
        DataRepresentation(exportedContentType: .json) { Data($0.json.utf8) }
            .suggestedFileName("probe.json")
    }
}

/// Lays its children out in rows, wrapping to the next row when one is full (the channel choices
/// at any text size).
struct FlowRow: Layout {
    var spacing: CGFloat = 8

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let width = proposal.width ?? .infinity
        var x: CGFloat = 0
        var y: CGFloat = 0
        var line: CGFloat = 0
        var widest: CGFloat = 0
        for s in subviews {
            let size = s.sizeThatFits(ProposedViewSize(width: proposal.width, height: nil))
            if x > 0 && x + size.width > width {
                y += line + spacing
                x = 0
                line = 0
            }
            x += size.width + spacing
            widest = max(widest, x - spacing)
            line = max(line, size.height)
        }
        return CGSize(width: proposal.width ?? widest, height: y + line)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        var x = bounds.minX
        var y = bounds.minY
        var line: CGFloat = 0
        for s in subviews {
            let size = s.sizeThatFits(ProposedViewSize(width: bounds.width, height: nil))
            if x > bounds.minX && x + size.width > bounds.maxX {
                y += line + spacing
                x = bounds.minX
                line = 0
            }
            s.place(at: CGPoint(x: x, y: y), proposal: ProposedViewSize(width: min(size.width, bounds.width), height: size.height))
            x += size.width + spacing
            line = max(line, size.height)
        }
    }
}
