import ConnectCore
import ConnectKit
import SwiftUI

/// The Comms ear (mockups "Main", "Pad", "PadPortrait"): Both / Left / Right, a three-way segmented
/// control named "Comms ear" for VoiceOver; the choice is selected (not shown by colour alone: it is
/// the filled segment and has the selected trait). Left or Right fold every Connect sound (mix,
/// tones, sidetone) into that ear (the core); the choice is kept in `connect.ear`.
struct EarPicker: View {
    @ObservedObject var model: AppModel
    @Environment(\.theme) private var theme

    var body: some View {
        HStack(spacing: 2) {
            Image(systemName: "headphones")
                .font(Typeface.keyState)
                .foregroundStyle(theme.ink3)
                .padding(.horizontal, 4)
                .accessibilityHidden(true)
            ForEach(Ear.all, id: \.self) { e in
                let on = model.ear == e
                Button {
                    model.ear = e
                } label: {
                    Text(e.label)
                        .font(Typeface.chip)
                        .foregroundStyle(on ? theme.onInverse : theme.ink2)
                        .fixedSize()
                        .padding(.horizontal, 10)
                        .frame(minHeight: 44)
                        .background(RoundedRectangle(cornerRadius: 6).fill(on ? theme.inverse : Color.clear))
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(e.label)
                .accessibilityAddTraits(on ? .isSelected : [])
                .accessibilityIdentifier("ear-\(e.stored)")
            }
        }
        .padding(3)
        .background(RoundedRectangle(cornerRadius: 8).fill(theme.raise))
        .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(theme.line, lineWidth: 1))
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Comms ear")
        .accessibilityIdentifier("comms-ear")
    }
}

/// The Settings sheet: the show, Sidetone (on headset routes: the member's own voice in the ear, at
/// a level), Torch (the tally torch on program; only on a device with one), Probe (the latency
/// probe, Task 12, full screen), Leave (asks "Leave <show>?"), Sign out when signed in (asks
/// "Sign out?"; leaves a signed-in show).
struct SettingsSheet: View {
    @ObservedObject var model: AppModel
    let show: String
    let leave: () -> Void
    let signOut: () -> Void
    @Environment(\.colorScheme) private var scheme
    @State private var confirming = false
    @State private var confirmingSignOut = false
    @State private var probeShown = false

    var body: some View {
        let theme = Theme.of(scheme)
        ScrollView {
            VStack(alignment: .leading, spacing: 20) {
                // Probe sits over the header's trailing edge, so the sheet keeps its height (a row of
                // its own made the iPad's medium sheet taller, and a tap on Torch then missed).
                Text(show)
                    .font(Typeface.showName)
                    .foregroundStyle(theme.ink)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.trailing, 96)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .accessibilityAddTraits(.isHeader)
                    .overlay(alignment: .topTrailing) { probeButton(theme) }

                sidetone(theme)

                if model.torch.available {
                    Toggle(isOn: $model.torchEnabled) {
                        Text("Torch")
                            .font(Typeface.label)
                            .foregroundStyle(theme.ink)
                    }
                    .tint(theme.ink2)
                    .frame(minHeight: 44)
                    .accessibilityIdentifier("torch")
                }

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

                if model.account.appSession != nil {
                    Button { confirmingSignOut = true } label: {
                        Text("Sign out")
                            .font(Typeface.status)
                            .textCase(.uppercase)
                            .tracking(0.8)
                            .foregroundStyle(theme.ink)
                            .frame(maxWidth: .infinity, minHeight: 56)
                            .overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(theme.line, lineWidth: 2))
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("Sign out")
                    .accessibilityIdentifier("sign-out")
                    .alert("Sign out?", isPresented: $confirmingSignOut) {
                        Button("Cancel", role: .cancel) {}
                        Button("Sign out", role: .destructive, action: signOut)
                    }
                }
            }
            .padding(24)
        }
        .fullScreenCover(isPresented: $probeShown) {
            ProbeView(model: model, store: model.store, done: { probeShown = false })
        }
        .alert(leaveTitle(show), isPresented: $confirming) {
            Button("Cancel", role: .cancel) {}
            Button("Leave", role: .destructive, action: leave)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .background(theme.ground.ignoresSafeArea())
        .environment(\.theme, theme)
    }

    /// Probe (Task 12): opens the latency probe full screen.
    private func probeButton(_ theme: Theme) -> some View {
        Button { probeShown = true } label: {
            HStack(spacing: 4) {
                Text("Probe")
                    .font(Typeface.label)
                    .foregroundStyle(theme.ink)
                Image(systemName: "chevron.right")
                    .font(Typeface.keyState)
                    .foregroundStyle(theme.ink3)
                    .accessibilityHidden(true)
            }
            .padding(.horizontal, 8)
            .frame(minWidth: 44, minHeight: 44)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .offset(y: -8)
        .accessibilityLabel("Probe")
        .accessibilityIdentifier("probe")
    }

    @ViewBuilder private func sidetone(_ theme: Theme) -> some View {
        let on = Binding(
            get: { model.sidetoneDb != nil },
            set: { model.sidetoneDb = $0 ? (model.sidetoneDb ?? CommsPrefs.sidetoneDefaultDb) : nil })
        VStack(alignment: .leading, spacing: 8) {
            Toggle(isOn: on) {
                Text("Sidetone")
                    .font(Typeface.label)
                    .foregroundStyle(theme.ink)
            }
            .tint(theme.ink2)
            .frame(minHeight: 44)
            .accessibilityIdentifier("sidetone")
            if let db = model.sidetoneDb {
                HStack(spacing: 12) {
                    Slider(
                        value: Binding(
                            get: { Double(db) },
                            set: { model.sidetoneDb = Float($0.rounded()) }),
                        in: Double(CommsPrefs.sidetoneRange.lowerBound)...Double(CommsPrefs.sidetoneRange.upperBound),
                        step: 1
                    )
                    .tint(theme.ink2)
                    .accessibilityLabel("Sidetone level")
                    .accessibilityValue(dbText(db))
                    .accessibilityIdentifier("sidetone-level")
                    Text(dbText(db))
                        .font(Typeface.detail)
                        .monospacedDigit()
                        .foregroundStyle(theme.ink2)
                        .fixedSize()
                        .accessibilityHidden(true)
                }
                .frame(minHeight: 44)
            }
        }
    }

    private func dbText(_ db: Float) -> String {
        let v = Int(db.rounded())
        return v == 0 ? "0 dB" : "\u{2212}\(abs(v)) dB"
    }
}
