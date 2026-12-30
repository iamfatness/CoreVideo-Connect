import ConnectCore
import ConnectKit
import SwiftUI

/// One status bar: a state the member acts on, in the alert colour, with at most one action
/// (labels and status only; no explanatory copy).
struct StatusItem: Identifiable, Equatable {
    enum Tone: Equatable {
        case bad
        case warn
    }

    let id: String
    let text: String
    var detail: String?
    var tone: Tone = .bad
    var action: String?

    static func == (a: StatusItem, b: StatusItem) -> Bool {
        a.id == b.id && a.text == b.text && a.detail == b.detail && a.tone == b.tone && a.action == b.action
    }
}

/// What the panel shows as status bars, most urgent first. An audio interruption shows as "Audio
/// interrupted", never as a missing mic (the core reports it as one: Task 6 carry-over), always with
/// Resume (iOS may never send the interruption's end).
enum PanelStatus {
    static func items(state: ClientState, panel: PanelSnapshot?, audio: AudioStatus) -> [StatusItem] {
        var out: [StatusItem] = []
        switch audio {
        case .interrupted, .resumeNeeded:
            out.append(StatusItem(id: "audio", text: "Audio interrupted", action: "Resume"))
        case .idle, .running:
            break
        }
        switch state {
        case .reconnecting(let attempt):
            out.append(StatusItem(id: "link", text: "Reconnecting", detail: "\(attempt)", tone: .warn))
        case .stopped(let reason):
            if let text = reason.label {
                out.append(StatusItem(id: "link", text: text, action: reason.panelAction))
            }
        default:
            break
        }
        if let who = panel?.killedBy {
            // Cleared by the next key press or by OK (the web kill bar's OK).
            out.append(StatusItem(id: "killed", text: "Mic off", detail: who.isEmpty ? nil : who, action: "OK"))
        }
        if panel?.reload == true {
            out.append(StatusItem(id: "update", text: "Update required"))
        }
        return out
    }
}

struct StatusBar: View {
    let item: StatusItem
    let run: () -> Void
    @Environment(\.theme) private var theme

    var body: some View {
        let tone = item.tone == .bad ? theme.bad : theme.warn
        HStack(spacing: 10) {
            Text(item.text)
                .font(Typeface.status)
                .textCase(.uppercase)
                .tracking(0.8)
                .foregroundStyle(tone)
                .accessibilityLabel(item.text)
            if let d = item.detail {
                Text(d)
                    .font(Typeface.label)
                    .foregroundStyle(theme.ink)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Spacer(minLength: 8)
            if let a = item.action {
                Button(action: run) {
                    Text(a)
                        .font(Typeface.status)
                        .textCase(.uppercase)
                        .tracking(0.8)
                        .foregroundStyle(theme.onInverse)
                        .padding(.horizontal, 14)
                        .frame(minHeight: 44)
                        .background(RoundedRectangle(cornerRadius: 8).fill(tone))
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(a)
            }
        }
        .padding(.leading, 14)
        .padding(.trailing, item.action == nil ? 14 : 4)
        .frame(minHeight: 52)
        .background(
            RoundedRectangle(cornerRadius: 12)
                .fill(tone.opacity(theme.dark ? 0.16 : 0.10))
        )
        .overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(tone, lineWidth: 2))
        .accessibilityElement(children: .contain)
        .accessibilityAddTraits(.updatesFrequently)
        .accessibilityIdentifier("status-\(item.id)")
    }
}

struct StatusBars: View {
    let items: [StatusItem]
    let run: (StatusItem) -> Void

    var body: some View {
        if !items.isEmpty {
            VStack(spacing: 8) {
                ForEach(items) { item in
                    StatusBar(item: item) { run(item) }
                }
            }
        }
    }
}
