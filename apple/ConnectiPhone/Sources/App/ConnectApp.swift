import ConnectCore
import ConnectKit
import SwiftUI
import UIKit

@main
struct ConnectApp: App {
    @StateObject private var model = AppModel.make()
    @Environment(\.scenePhase) private var scenePhase

    init() {
        // Talk keys sit in scroll views: deliver touches at once (a held key must not start late).
        UIScrollView.appearance().delaysContentTouches = false
    }

    var body: some Scene {
        WindowGroup {
            RootView(model: model, store: model.store, account: model.account)
                .onOpenURL { model.open($0) }
                .onContinueUserActivity(NSUserActivityTypeBrowsingWeb) { activity in
                    if let url = activity.webpageURL {
                        model.open(url)
                    }
                }
        }
        .onChange(of: scenePhase) { _, phase in
            model.scenePhaseChanged(phase)
        }
    }
}

/// The panel, the guest join, Your shows or the sign-in card, with the theme for the colour scheme
/// and the "Leave <show>?" prompt.
struct RootView: View {
    @ObservedObject var model: AppModel
    @ObservedObject var store: PanelStore
    @ObservedObject var account: Account
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        Group {
            if model.showsPanel {
                PanelView(model: model, store: store)
            } else if model.guestForm {
                JoinView(model: model, store: store)
            } else if account.stage == .shows {
                ShowsView(model: model, store: store, account: account)
            } else {
                SignInView(model: model, account: account)
            }
        }
        .environment(\.theme, Theme.of(scheme))
        .alert(
            leaveTitle(model.leavePrompt?.show ?? ""),
            isPresented: Binding(
                get: { model.leavePrompt != nil },
                set: { if !$0 { model.leavePrompt = nil } }),
            presenting: model.leavePrompt
        ) { prompt in
            Button("Cancel", role: .cancel) { model.leavePrompt = nil }
            Button("Leave", role: .destructive) { model.confirmLeave(prompt) }
        }
        .modifier(FixtureTheme())
    }
}

/// "Leave <show>?", or "Leave show?" before the show's name is known (still joining).
func leaveTitle(_ show: String) -> String {
    show.isEmpty ? "Leave show?" : "Leave \(show)?"
}

/// `-theme light|dark` (Debug UI tests): forces the colour scheme.
private struct FixtureTheme: ViewModifier {
    func body(content: Content) -> some View {
        #if DEBUG
        switch UserDefaults.standard.string(forKey: "theme") {
        case "light": content.preferredColorScheme(.light)
        case "dark": content.preferredColorScheme(.dark)
        default: content
        }
        #else
        content
        #endif
    }
}
