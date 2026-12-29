import ConnectCore
import ConnectKit
import SwiftUI

/// Joining with a guest link: paste it (or open it: a universal link fills it and joins when the
/// name is known), the name, Join. Styled after the approved "Sign in" screen's guest-link part,
/// reached from its JOIN or a universal link; Back returns to the sign-in card or Your shows.
struct JoinView: View {
    @ObservedObject var model: AppModel
    @ObservedObject var store: PanelStore
    @Environment(\.theme) private var theme
    @FocusState private var focus: Field?

    private enum Field {
        case link
        case name
    }

    var body: some View {
        // Scrolls when large text needs more than the screen (the audit: nothing clipped).
        GeometryReader { geo in
            ScrollView {
                form
                    .frame(maxWidth: .infinity, minHeight: geo.size.height)
            }
            .scrollBounceBehavior(.basedOnSize)
        }
        .background(theme.ground.ignoresSafeArea())
    }

    private var form: some View {
        VStack(alignment: .leading, spacing: 0) {
            if !model.sessionActive && !model.joinPending {
                Button {
                    focus = nil
                    model.closeGuestForm()
                } label: {
                    Image(systemName: "chevron.backward")
                        .font(.system(.body, design: .default, weight: .semibold))
                        .foregroundStyle(theme.ink2)
                        .frame(minWidth: 44, minHeight: 44)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Back")
                .accessibilityIdentifier("join.back")
                .padding(.top, 8)
            }
            Spacer(minLength: 24)
            Text("CoreVideo Connect")
                .font(Typeface.brand)
                .foregroundStyle(theme.ink2)
            Text("Join")
                .font(Typeface.title)
                .foregroundStyle(theme.ink)
                .padding(.top, 20)
                .padding(.bottom, 24)
                .accessibilityAddTraits(.isHeader)

            if let item = statusItem {
                StatusBar(item: item) { model.retry() }
                    .padding(.bottom, 20)
            }

            label("Guest link")
            TextField("", text: $model.linkText, prompt: Text("connect.corevideo.io/j#…").foregroundStyle(theme.ink2))
                .textContentType(.URL)
                .keyboardType(.URL)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                .submitLabel(.next)
                .focused($focus, equals: .link)
                .onSubmit { focus = .name }
                .modifier(FieldStyle(refused: model.linkRefused))
                .accessibilityLabel("Guest link")
                .accessibilityIdentifier("join.link")

            label("Name")
                .padding(.top, 16)
            TextField("", text: $model.name)
                .textContentType(.name)
                .textInputAutocapitalization(.words)
                .autocorrectionDisabled()
                .submitLabel(.join)
                .focused($focus, equals: .name)
                .onSubmit { if model.canJoin { model.join() } }
                .modifier(FieldStyle(refused: nameRefused))
                .accessibilityLabel("Name")
                .accessibilityIdentifier("join.name")

            Button {
                focus = nil
                model.join()
            } label: {
                Text(buttonText)
                    .font(Typeface.status)
                    .textCase(.uppercase)
                    .tracking(1.2)
                    .foregroundStyle(model.canJoin ? theme.onInverse : theme.ink2)
                    .frame(maxWidth: .infinity, minHeight: 56)
                    .background(
                        RoundedRectangle(cornerRadius: 12).fill(model.canJoin ? theme.inverse : theme.raise)
                    )
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .disabled(!model.canJoin)
            .padding(.top, 24)
            .accessibilityLabel(buttonText)
            .accessibilityIdentifier("join.button")

            Spacer(minLength: 24)
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 24)
        .frame(maxWidth: 480)
    }

    private func label(_ s: String) -> some View {
        Text(s)
            .font(Typeface.label)
            .foregroundStyle(theme.ink2)
            .padding(.bottom, 8)
            .accessibilityHidden(true)
    }

    private var nameRefused: Bool {
        if case .stopped(reason: .nameRefused) = store.state { return true }
        return false
    }

    private var buttonText: String {
        if model.joinPending { return "Joining" }
        switch store.state {
        case .placing, .connecting, .live, .reconnecting: return "Joining"
        case .starting: return "Starting"
        case .stopped: return "Join"
        }
    }

    /// A refused link, or why the last join stopped (with Retry / Try again where it can help).
    private var statusItem: StatusItem? {
        if model.linkRefused {
            return StatusItem(id: "join-link", text: "Link not valid")
        }
        if model.lastJoinWasGuest, case .stopped(let reason) = store.state, let text = reason.label {
            return StatusItem(id: "link", text: text, action: reason.retryLabel)
        }
        return nil
    }
}

private struct FieldStyle: ViewModifier {
    let refused: Bool
    @Environment(\.theme) private var theme

    func body(content: Content) -> some View {
        content
            .font(Typeface.field)
            .foregroundStyle(theme.ink)
            .padding(.horizontal, 14)
            .frame(minHeight: 52)
            .background(RoundedRectangle(cornerRadius: 12).fill(theme.surface))
            .overlay(
                RoundedRectangle(cornerRadius: 12)
                    .strokeBorder(refused ? theme.bad : theme.line, lineWidth: refused ? 2 : 1)
            )
    }
}
