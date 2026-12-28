import ConnectCore
import ConnectKit
import SwiftUI

// Calls (web `CallRow.tsx`): blue, the private-call colour, docked with the calls (iPhone foot,
// iPad sidebar, iPad portrait foot). An incoming call rings as a card in the look of the approved
// mockup "Call" (CALL, the show, the caller, DECLINE / ANSWER) over nothing: the panel stays mounted
// and live, so a held key stays held, as on the web. The card stays until the node ends the call
// (the core's 30 s ring timeout only stops the tone, as on the web), and reads "Answering" between
// Answer and the call going active. A call that is active or that this member placed is a bar with
// its talk key (press and hold talks, a tap latches) and Hang up. The ring and its tone are the
// core's.

extension CallSnapshot {
    /// Someone calls this member and it has not been answered yet.
    var incomingRinging: Bool { dir != .out && state == .ringing }
}

/// One call: phone icon, the peer, "Calling" while an outgoing call rings, the talk key while
/// active, Hang up.
struct CallBar: View {
    let call: CallSnapshot
    let micOk: Bool
    let send: Send
    @Environment(\.theme) private var theme

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: 12)
        HStack(spacing: 10) {
            who
            Spacer(minLength: 0)
            controls
        }
        .padding(10)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(shape.fill(theme.call.opacity(theme.dark ? 0.16 : 0.10)))
        .overlay(shape.strokeBorder(theme.call, lineWidth: 2))
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("call-\(call.call)")
    }

    private var who: some View {
        HStack(spacing: 10) {
            Image(systemName: "phone.fill")
                .font(Typeface.keyState)
                .foregroundStyle(theme.call)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                Text(call.peerName.isEmpty ? "Call" : call.peerName)
                    .font(Typeface.stripName)
                    .foregroundStyle(theme.ink)
                    .fixedSize(horizontal: false, vertical: true)
                if call.state == .ringing {
                    Text("Calling")
                        .font(Typeface.detail)
                        .foregroundStyle(theme.ink2)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
        }
    }

    @ViewBuilder private var controls: some View {
        if call.state == .active {
            KeyFace(
                title: "TALK", state: call.key, tint: theme.call, ink: theme.call, enabled: micOk,
                minHeight: 48, corner: 10)
                .frame(minWidth: 104)
                .fixedSize()
                .pressRelease(
                    enabled: micOk, press: { send(.callPress(call: call.call)) },
                    release: { send(.callRelease(call: call.call)) },
                    teardown: { send(.callCancel(call: call.call)) }
                )
                .keyAccessibility(
                    label: "Talk to \(call.peerName)", value: call.key.text, latched: call.key == .latched,
                    enabled: micOk
                ) {
                    send(.callPress(call: call.call))
                    send(.callRelease(call: call.call))
                }
        }
        Button {
            send(.callEnd(call: call.call))
        } label: {
            Image(systemName: "phone.down.fill")
                .font(Typeface.keyLarge)
                .foregroundStyle(theme.bad)
                .frame(minWidth: 48, minHeight: 48)
                .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(theme.bad, lineWidth: 2))
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel("Hang up")
    }
}

/// The calls docked at the foot (or at the top of the iPad sidebar): incoming calls that ring as
/// cards, the others as bars.
struct CallBars: View {
    let panel: PanelSnapshot
    let show: String
    let send: Send

    var body: some View {
        if !panel.calls.isEmpty {
            VStack(spacing: 8) {
                ForEach(panel.calls, id: \.call) { c in
                    if c.incomingRinging {
                        IncomingCallCard(call: c, show: show, send: send)
                    } else {
                        CallBar(call: c, micOk: panel.mic == .ok && panel.link == .up, send: send)
                    }
                }
            }
        }
    }
}

/// An incoming call (mockup "Call"): CALL and the show, the caller, DECLINE and ANSWER
/// ("ANSWERING" once answered, until the node makes it active).
struct IncomingCallCard: View {
    let call: CallSnapshot
    let show: String
    let send: Send
    @Environment(\.theme) private var theme

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: 14)
        VStack(alignment: .leading, spacing: 12) {
                HStack(spacing: 10) {
                    HStack(spacing: 8) {
                        Image(systemName: "phone.fill")
                            .font(Typeface.keyState)
                            .accessibilityHidden(true)
                        Text("CALL")
                            .font(Typeface.status)
                            .tracking(1.0)
                    }
                    .foregroundStyle(theme.onChannel)
                    .padding(.horizontal, 10)
                    .frame(minHeight: 28)
                    .background(RoundedRectangle(cornerRadius: 6).fill(theme.call))
                    Text(show)
                        .font(Typeface.label)
                        .foregroundStyle(theme.ink2)
                        .fixedSize(horizontal: false, vertical: true)
                }
                Text(call.peerName.isEmpty ? "Call" : call.peerName)
                    .font(Typeface.showName)
                    .foregroundStyle(theme.ink)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityAddTraits(.isHeader)
                HStack(spacing: 10) {
                    decline
                    answer
                }
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(shape.fill(theme.surface))
        .overlay(shape.strokeBorder(theme.call, lineWidth: 2))
        .accessibilityElement(children: .contain)
        .accessibilityAddTraits(.updatesFrequently)
        .accessibilityIdentifier("incoming-call")
    }

    private var decline: some View {
        Button {
            send(.callEnd(call: call.call))
        } label: {
            Text("DECLINE")
                .font(Typeface.tally)
                .tracking(1.2)
                .foregroundStyle(theme.bad)
                .frame(maxWidth: .infinity, minHeight: 56)
                .overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(theme.bad, lineWidth: 2))
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel("Decline")
    }

    private var answer: some View {
        Button {
            send(.callAnswer(call: call.call))
        } label: {
            Text(call.answering ? "ANSWERING" : "ANSWER")
                .font(Typeface.tally)
                .tracking(1.2)
                .multilineTextAlignment(.center)
                .fixedSize(horizontal: false, vertical: true)
                .foregroundStyle(call.answering ? theme.call : theme.onChannel)
                .frame(maxWidth: .infinity, minHeight: 56)
                .background(RoundedRectangle(cornerRadius: 12).fill(call.answering ? Color.clear : theme.call))
                .overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(theme.call, lineWidth: 2))
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(call.answering)
        .accessibilityLabel(call.answering ? "Answering" : "Answer")
    }
}
