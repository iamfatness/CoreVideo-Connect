import ConnectCore
import ConnectKit
import SwiftUI

/// The sign-in card (approved mockup "Sign in"): "CoreVideo Connect", "Sign in" ("Sign-in failed"
/// after a failure, as the web), Google and Microsoft (the system sign-in sheet through Manage), then
/// the guest link with JOIN (the guest join: the name, then the panel). iPhone and iPad: one centred
/// column; it scrolls when large text needs more than the screen.
struct SignInView: View {
    @ObservedObject var model: AppModel
    @ObservedObject var account: Account
    @Environment(\.theme) private var theme
    @FocusState private var linkFocused: Bool

    var body: some View {
        GeometryReader { geo in
            ScrollView {
                VStack(alignment: .leading, spacing: 0) {
                    Spacer(minLength: 24)
                    Text("CoreVideo Connect")
                        .font(Typeface.brand)
                        .foregroundStyle(theme.ink2)
                        .fixedSize(horizontal: false, vertical: true)
                    Text(failed ? "Sign-in failed" : "Sign in")
                        .font(Typeface.title)
                        .foregroundStyle(failed ? theme.bad : theme.ink)
                        .fixedSize(horizontal: false, vertical: true)
                        .padding(.top, 24)
                        .padding(.bottom, 24)
                        .accessibilityAddTraits(.isHeader)
                        .accessibilityIdentifier("signin.title")

                    if let item = statusItem {
                        StatusBar(item: item) {}
                            .padding(.bottom, 16)
                    }

                    VStack(spacing: 12) {
                        ForEach(Provider.allCases, id: \.self) { p in
                            ProviderButton(provider: p, busy: account.signingIn) {
                                linkFocused = false
                                Task { await account.signIn(p) }
                            }
                        }
                    }

                    HStack(spacing: 12) {
                        Rectangle().fill(theme.line).frame(height: 1)
                        Text("or")
                            .font(Typeface.label)
                            .foregroundStyle(theme.ink2)
                            .fixedSize()
                            .accessibilityHidden(true)
                        Rectangle().fill(theme.line).frame(height: 1)
                    }
                    .padding(.vertical, 28)

                    Text("Guest link")
                        .font(Typeface.label)
                        .foregroundStyle(theme.ink2)
                        .padding(.bottom, 8)
                        .accessibilityHidden(true)
                    ViewThatFits(in: .horizontal) {
                        HStack(spacing: 8) {
                            linkField
                            joinButton
                        }
                        VStack(alignment: .leading, spacing: 8) {
                            linkField
                            joinButton
                        }
                    }

                    Spacer(minLength: 24)
                }
                .padding(.horizontal, 24)
                .frame(maxWidth: 480)
                .frame(maxWidth: .infinity, minHeight: geo.size.height)
            }
            .scrollBounceBehavior(.basedOnSize)
        }
        .background(theme.ground.ignoresSafeArea())
    }

    private var failed: Bool { account.status == .signInFailed }

    private var statusItem: StatusItem? {
        if account.status == .unavailable {
            return StatusItem(id: "account", text: "Server unavailable")
        }
        if model.linkRefused {
            return StatusItem(id: "join-link", text: "Link not valid")
        }
        return nil
    }

    private var canJoin: Bool {
        !model.linkText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && !model.sessionActive
            && !model.joinPending
    }

    private var linkField: some View {
        TextField("", text: $model.linkText, prompt: Text("connect.corevideo.io/j#…").foregroundStyle(theme.ink3))
            .textContentType(.URL)
            .keyboardType(.URL)
            .textInputAutocapitalization(.never)
            .autocorrectionDisabled()
            .submitLabel(.join)
            .focused($linkFocused)
            .onSubmit { if canJoin { model.joinFromSignIn() } }
            .font(Typeface.field)
            .foregroundStyle(theme.ink)
            .padding(.horizontal, 14)
            .frame(minWidth: 160, minHeight: 52)
            .background(RoundedRectangle(cornerRadius: 12).fill(theme.surface))
            .overlay(
                RoundedRectangle(cornerRadius: 12)
                    .strokeBorder(model.linkRefused ? theme.bad : theme.line, lineWidth: model.linkRefused ? 2 : 1)
            )
            .accessibilityLabel("Guest link")
            .accessibilityIdentifier("signin.link")
    }

    private var joinButton: some View {
        Button {
            linkFocused = false
            model.joinFromSignIn()
        } label: {
            Text("Join")
                .font(Typeface.status)
                .textCase(.uppercase)
                .tracking(1.2)
                .foregroundStyle(canJoin ? theme.ink : theme.ink3)
                .fixedSize()
                .padding(.horizontal, 18)
                .frame(minWidth: 84, minHeight: 52)
                .overlay(
                    RoundedRectangle(cornerRadius: 12).strokeBorder(canJoin ? theme.ink : theme.line, lineWidth: 2)
                )
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(!canJoin)
        .accessibilityLabel("Join")
        .accessibilityIdentifier("signin.join")
    }
}

/// Google / Microsoft: a large button (at least 60 pt), disabled while a sign-in is open.
private struct ProviderButton: View {
    let provider: Provider
    let busy: Bool
    let run: () -> Void
    @Environment(\.theme) private var theme

    var body: some View {
        Button(action: run) {
            Text(provider.label)
                .font(Typeface.provider)
                .foregroundStyle(busy ? theme.ink3 : theme.ink)
                .fixedSize(horizontal: false, vertical: true)
                .multilineTextAlignment(.center)
                .padding(.horizontal, 16)
                .padding(.vertical, 8)
                .frame(maxWidth: .infinity, minHeight: 60)
                .background(RoundedRectangle(cornerRadius: 14).fill(theme.raise))
                .overlay(RoundedRectangle(cornerRadius: 14).strokeBorder(theme.line, lineWidth: 1))
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(busy)
        .accessibilityLabel(provider.label)
        .accessibilityIdentifier("signin.\(provider.rawValue)")
    }
}
