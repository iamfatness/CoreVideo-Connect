import ConnectCore
import ConnectKit
import SwiftUI

// The crew (web `CallRow.tsx` crew row): every other member, roster order. A tap calls them (blue,
// the private-call colour); a person transmitting now (talk, IFB or All talk) is lit (inverse
// colours, as on the web). A controller gets a Mic off key on each, always there, calls or not; it
// is outlined in the alert colour for 3 s after the kill lands (`micKilled`, VoiceOver: selected).
// iPad landscape (mockup "Pad"): the CREW list in the sidebar; iPhone and iPad portrait (mockup
// "PadPortrait"): the CALL row of first names.

/// The first name (the portrait CALL row's label; VoiceOver always reads the whole name).
private func firstName(_ name: String) -> String {
    name.split(separator: " ").first.map(String.init) ?? name
}

/// The controller's Mic off key for one member.
struct MicOffKey: View {
    let member: CrewSnapshot
    let enabled: Bool
    let send: Send
    @Environment(\.theme) private var theme

    var body: some View {
        Button {
            send(.micKill(session: member.session))
        } label: {
            Image(systemName: "mic.slash.fill")
                .font(Typeface.keyState)
                .foregroundStyle(member.micKilled ? theme.bad : theme.ink2)
                .frame(minWidth: 44, minHeight: 44)
                .background(RoundedRectangle(cornerRadius: 10).fill(theme.raise))
                .overlay(
                    RoundedRectangle(cornerRadius: 10)
                        .strokeBorder(member.micKilled ? theme.bad : theme.line, lineWidth: member.micKilled ? 2 : 1)
                )
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(!enabled)
        .accessibilityLabel("Mic off \(member.name)")
        .accessibilityAddTraits(member.micKilled ? .isSelected : [])
        .accessibilityIdentifier("kill-\(member.session)")
    }
}

/// The CALL row's pill for one member: the first name; lit (inverse) while they transmit.
struct CallMemberButton: View {
    let member: CrewSnapshot
    let enabled: Bool
    let send: Send
    @Environment(\.theme) private var theme

    var body: some View {
        let lit = member.talking
        Button {
            send(.callStart(to: member.session))
        } label: {
            Text(firstName(member.name))
                .font(Typeface.nameKey)
                .multilineTextAlignment(.center)
                .fixedSize(horizontal: false, vertical: true)
                .padding(.horizontal, 10)
                .padding(.vertical, 6)
                .frame(maxWidth: .infinity, minHeight: 48)
                .foregroundStyle(lit ? theme.onInverse : theme.call)
                .background(RoundedRectangle(cornerRadius: 10).fill(lit ? theme.inverse : theme.raise))
                .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(theme.line, lineWidth: 1))
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(!enabled)
        .accessibilityLabel("Call \(member.name)")
        .accessibilityValue(lit ? "Talking" : "")
        .accessibilityIdentifier("call-member-\(member.session)")
    }
}

/// iPhone and iPad portrait: "CALL" and a pill per member (with its Mic off key for a controller).
struct CrewPills: View {
    let panel: PanelSnapshot
    let send: Send

    var body: some View {
        if !panel.crew.isEmpty {
            let up = panel.link == .up
            VStack(alignment: .leading, spacing: 8) {
                SectionLabel("CALL")
                EqualRows(minItemWidth: panel.controller ? 150 : 96, spacing: 8) {
                    ForEach(panel.crew, id: \.session) { m in
                        HStack(spacing: 4) {
                            CallMemberButton(member: m, enabled: up, send: send)
                            if panel.controller {
                                MicOffKey(member: m, enabled: up, send: send)
                            }
                        }
                    }
                }
            }
        }
    }
}

/// iPad landscape sidebar (mockup "Pad"): "CREW" and a row per member: the name with the phone
/// icon (one call button, a row high), then Mic off for a controller.
struct CrewList: View {
    let panel: PanelSnapshot
    let send: Send
    @Environment(\.theme) private var theme

    var body: some View {
        let up = panel.link == .up
        VStack(alignment: .leading, spacing: 6) {
            SectionLabel("CREW")
            ForEach(panel.crew, id: \.session) { m in
                HStack(spacing: 10) {
                    Button {
                        send(.callStart(to: m.session))
                    } label: {
                        HStack(spacing: 8) {
                            if m.talking {
                                Image(systemName: "waveform")
                                    .font(Typeface.keyState)
                                    .foregroundStyle(theme.onInverse)
                                    .padding(4)
                                    .background(Circle().fill(theme.inverse))
                            }
                            Text(m.name)
                                .font(Typeface.label)
                                .foregroundStyle(theme.ink)
                                .fixedSize(horizontal: false, vertical: true)
                            Spacer(minLength: 0)
                            Image(systemName: "phone")
                                .font(Typeface.keyState)
                                .foregroundStyle(theme.call)
                                .frame(minWidth: 44, minHeight: 44)
                                .background(RoundedRectangle(cornerRadius: 10).fill(theme.raise))
                                .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(theme.line, lineWidth: 1))
                        }
                        .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .disabled(!up)
                    .accessibilityLabel("Call \(m.name)")
                    .accessibilityValue(m.talking ? "Talking" : "")
                    .accessibilityIdentifier("call-member-\(m.session)")
                    if panel.controller {
                        MicOffKey(member: m, enabled: up, send: send)
                    }
                }
                .frame(minHeight: 48)
            }
        }
    }
}
