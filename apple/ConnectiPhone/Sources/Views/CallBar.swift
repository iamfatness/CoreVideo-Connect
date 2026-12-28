import ConnectCore
import ConnectKit
import SwiftUI

// Calls (web `CallRow.tsx`): blue, the private-call colour. An incoming call that rings is the
// sheet (approved mockup "Call": CALL, the show, the caller, DECLINE / ANSWER); a call that is
// active or that this member placed is a bar docked at the foot, with its talk key (press and hold
// talks, a tap latches) and Hang up. The ring and its tone are the core's.

extension PanelSnapshot {
    /// The incoming call that rings now (the core's `ringing_from` stops after its timeout).
    var ringingCall: CallSnapshot? {
        guard ringingFrom != nil else { return nil }
        return calls.first { $0.dir != .out && $0.state == .ringing }
    }

    /// Calls shown as bars: every call but the incoming one that rings.
    var callBars: [CallSnapshot] {
        calls.filter { !($0.dir != .out && $0.state == .ringing) }
    }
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
        ViewThatFits(in: .horizontal) {
            HStack(spacing: 10) {
                who
                Spacer(minLength: 0)
                controls
            }
            VStack(alignment: .leading, spacing: 8) {
                who
                HStack(spacing: 8) { controls }
            }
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
                    release: { send(.callRelease(call: call.call)) }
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

/// The calls docked at the foot (or in the iPad sidebar).
struct CallBars: View {
    let panel: PanelSnapshot
    let send: Send

    var body: some View {
        let bars = panel.callBars
        if !bars.isEmpty {
            VStack(spacing: 8) {
                ForEach(bars, id: \.call) { c in
                    CallBar(call: c, micOk: panel.mic == .ok && panel.link == .up, send: send)
                }
            }
        }
    }
}

/// The incoming-call sheet (mockup "Call"): over the dimmed panel, CALL and the show, the caller,
/// DECLINE and ANSWER. Modal for VoiceOver.
struct IncomingCallSheet: View {
    let call: CallSnapshot
    let show: String
    let send: Send
    @Environment(\.theme) private var theme
    @Environment(\.horizontalSizeClass) private var sizeClass

    var body: some View {
        ZStack(alignment: .bottom) {
            Color.black.opacity(0.55)
                .ignoresSafeArea()
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 22) {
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
                    .font(Typeface.caller)
                    .foregroundStyle(theme.ink)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityAddTraits(.isHeader)
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 12) { decline; answer.layoutPriority(1) }
                    VStack(spacing: 12) { answer; decline }
                }
            }
            .padding(.horizontal, 20)
            .padding(.top, 28)
            .padding(.bottom, 24)
            .frame(maxWidth: sizeClass == .regular ? 520 : .infinity, alignment: .leading)
            .background(
                UnevenRoundedRectangle(topLeadingRadius: 24, topTrailingRadius: 24)
                    .fill(theme.surface)
                    .ignoresSafeArea(edges: .bottom)
            )
            .overlay(
                UnevenRoundedRectangle(topLeadingRadius: 24, topTrailingRadius: 24)
                    .stroke(theme.line, lineWidth: 1)
                    .ignoresSafeArea(edges: .bottom)
            )
            .accessibilityElement(children: .contain)
            .accessibilityAddTraits(.isModal)
            .accessibilityIdentifier("incoming-call")
        }
    }

    private var decline: some View {
        Button {
            send(.callEnd(call: call.call))
        } label: {
            Text("DECLINE")
                .font(Typeface.tally)
                .tracking(1.2)
                .foregroundStyle(theme.bad)
                .frame(maxWidth: .infinity, minHeight: 64)
                .overlay(RoundedRectangle(cornerRadius: 14).strokeBorder(theme.bad, lineWidth: 2))
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel("Decline")
    }

    private var answer: some View {
        Button {
            send(.callAnswer(call: call.call))
        } label: {
            Text("ANSWER")
                .font(Typeface.tally)
                .tracking(1.2)
                .foregroundStyle(theme.onChannel)
                .frame(maxWidth: .infinity, minHeight: 64)
                .background(RoundedRectangle(cornerRadius: 14).fill(theme.call))
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(call.answering)
        .accessibilityLabel("Answer")
    }
}
