import ConnectCore
import ConnectKit
import SwiftUI

/// Your shows (approved mockup "Shows"; behaviour as the web's `Shows.tsx`): the top bar ("CoreVideo
/// Connect", the person's name, Sign out), then the shows in the Worker's order: a live show as a
/// card with the large JOIN, the others with their next time and a JOIN when joinable; org names
/// only when the person is in more than one org; "No shows". Asked again every 10 s while on screen
/// in the foreground (not while a Join is in flight). iPhone and iPad: one centred column.
struct ShowsView: View {
    @ObservedObject var model: AppModel
    @ObservedObject var store: PanelStore
    @ObservedObject var account: Account
    @Environment(\.theme) private var theme
    @Environment(\.scenePhase) private var scenePhase

    var body: some View {
        VStack(spacing: 0) {
            header
            ScrollView {
                VStack(alignment: .leading, spacing: 10) {
                    Text("Your shows")
                        .font(Typeface.title)
                        .foregroundStyle(theme.ink)
                        .fixedSize(horizontal: false, vertical: true)
                        .padding(.top, 14)
                        .padding(.bottom, 8)
                        .accessibilityAddTraits(.isHeader)

                    if let item = statusItem {
                        StatusBar(item: item) { model.retry() }
                    }

                    if let me = account.me {
                        if me.shows.isEmpty {
                            Text("No shows")
                                .font(Typeface.field)
                                .foregroundStyle(theme.ink2)
                                .padding(.top, 8)
                        } else {
                            ForEach(me.shows, id: \.id) { show in
                                ShowRow(
                                    show: show, multiOrg: me.multiOrg, joining: model.joiningShow,
                                    joinState: joinState, join: { model.joinSignedIn(show) })
                            }
                        }
                    }
                }
                .padding(.horizontal, 16)
                .padding(.bottom, 24)
                .frame(maxWidth: 640, alignment: .leading)
                .frame(maxWidth: .infinity)
            }
        }
        .background(theme.ground.ignoresSafeArea())
        .task(id: RefreshKey(active: scenePhase == .active, joining: model.joiningShow != nil)) {
            guard scenePhase == .active, model.joiningShow == nil else { return }
            await account.refreshWhileVisible()
        }
    }

    private struct RefreshKey: Equatable {
        let active: Bool
        let joining: Bool
    }

    private var header: some View {
        HStack(spacing: 10) {
            Text("CoreVideo Connect")
                .font(Typeface.brand)
                .foregroundStyle(theme.ink)
                .fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 8)
            Text(account.personName)
                .font(Typeface.label)
                .foregroundStyle(theme.ink2)
                .multilineTextAlignment(.trailing)
                .fixedSize(horizontal: false, vertical: true)
                .accessibilityIdentifier("person-name")
            Button {
                model.signOut()
            } label: {
                Image(systemName: "rectangle.portrait.and.arrow.right")
                    .font(.system(.body, design: .default, weight: .semibold))
                    .foregroundStyle(theme.ink2)
                    .frame(minWidth: 44, minHeight: 44)
                    .background(RoundedRectangle(cornerRadius: 10).fill(theme.surface))
                    .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(theme.line, lineWidth: 1))
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .disabled(model.joiningShow != nil)
            .accessibilityLabel("Sign out")
            .accessibilityIdentifier("shows.sign-out")
        }
        .padding(.horizontal, 16)
        .padding(.top, 12)
        .padding(.bottom, 12)
        .frame(maxWidth: .infinity)
        .overlay(alignment: .bottom) { Rectangle().fill(theme.line).frame(height: 1) }
    }

    /// "Server unavailable" (the last ask failed), or why the last Join stopped before it was live.
    private var statusItem: StatusItem? {
        if let stop = model.signedInStop { return stop }
        if account.status == .unavailable {
            return StatusItem(id: "account", text: "Server unavailable")
        }
        return nil
    }

    /// The Join in flight reads "Joining", or "Starting" while the show's node starts.
    private var joinState: String {
        if case .starting = store.state { return "Starting" }
        return "Joining"
    }
}

/// One show (web `Row`). Live: the card with the LIVE tag and the large JOIN. Otherwise the next
/// time (scheduled) and the org (multi-org) over the name, JOIN at the side when joinable; a show
/// that cannot be joined has no JOIN and a quieter name.
private struct ShowRow: View {
    let show: MeShow
    let multiOrg: Bool
    let joining: String?
    let joinState: String
    let join: () -> Void
    @Environment(\.theme) private var theme

    private var live: Bool { show.state == .live }

    var body: some View {
        Group {
            if live {
                VStack(alignment: .leading, spacing: 14) {
                    HStack(spacing: 8) {
                        LiveTag()
                        if let meta {
                            metaText(meta)
                        }
                    }
                    name
                    if show.joinable {
                        joinButton(large: true)
                    }
                }
                .padding(16)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(RoundedRectangle(cornerRadius: 14).fill(theme.surface))
                .overlay(RoundedRectangle(cornerRadius: 14).strokeBorder(theme.ink, lineWidth: 2))
            } else {
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 12) {
                        identity
                        Spacer(minLength: 0)
                        if show.joinable {
                            joinButton(large: false)
                        }
                    }
                    VStack(alignment: .leading, spacing: 10) {
                        identity
                        if show.joinable {
                            joinButton(large: false)
                        }
                    }
                }
                .padding(.horizontal, 16)
                .padding(.vertical, 14)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(RoundedRectangle(cornerRadius: 14).fill(theme.surface))
                .overlay(RoundedRectangle(cornerRadius: 14).strokeBorder(theme.line, lineWidth: 1))
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("show-\(show.id)")
    }

    private var identity: some View {
        VStack(alignment: .leading, spacing: 4) {
            if let meta {
                metaText(meta)
            }
            name
        }
    }

    private var name: some View {
        Text(show.name)
            .font(live ? Typeface.showLive : Typeface.showRow)
            .foregroundStyle(show.joinable ? theme.ink : theme.ink2)
            .fixedSize(horizontal: false, vertical: true)
            .accessibilityAddTraits(.isHeader)
    }

    private func metaText(_ s: String) -> some View {
        Text(s)
            .font(Typeface.label)
            .foregroundStyle(theme.ink2)
            .fixedSize(horizontal: false, vertical: true)
            .accessibilityLabel(s)
            .accessibilityIdentifier("show-meta-\(show.id)")
    }

    /// "Today 9:30 PM · Harbour Lights": the next time of a scheduled show, then the org when the
    /// person is in more than one; nil when there is neither.
    private var meta: String? {
        var parts: [String] = []
        if !live, show.state == .scheduled, let t = show.startsAt {
            parts.append(ShowTime.text(Date(timeIntervalSince1970: TimeInterval(t))))
        }
        if multiOrg {
            parts.append(show.orgName)
        }
        return parts.isEmpty ? nil : parts.joined(separator: " · ")
    }

    private func joinButton(large: Bool) -> some View {
        let busy = joining == show.id
        let enabled = joining == nil
        let text = busy ? joinState : "Join"
        return Button(action: join) {
            Text(text)
                .font(large ? Typeface.joinLarge : Typeface.status)
                .textCase(.uppercase)
                .tracking(large ? 2 : 1.2)
                .foregroundStyle(large ? theme.onInverse : theme.ink)
                .fixedSize()
                .padding(.horizontal, 18)
                .frame(maxWidth: large ? .infinity : nil)
                .frame(minWidth: 84, minHeight: large ? 60 : 44)
                .background {
                    if large {
                        RoundedRectangle(cornerRadius: 12).fill(theme.inverse)
                    }
                }
                .overlay {
                    if !large {
                        RoundedRectangle(cornerRadius: 10).strokeBorder(theme.ink, lineWidth: 2)
                    }
                }
                .opacity(enabled || busy ? 1 : 0.5)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(!enabled)
        .accessibilityLabel("Join \(show.name)")
        .accessibilityValue(busy ? joinState : "")
        .accessibilityIdentifier(large ? "join-large" : "join-normal")
    }
}

/// The LIVE tag: the inverse fill with a green dot (the state is the word, not the colour).
private struct LiveTag: View {
    @Environment(\.theme) private var theme

    var body: some View {
        HStack(spacing: 6) {
            Circle().fill(theme.ok).frame(width: 7, height: 7)
                .accessibilityHidden(true)
            Text("Live")
                .font(Typeface.status)
                .textCase(.uppercase)
                .tracking(1.0)
                .foregroundStyle(theme.onInverse)
                .fixedSize()
        }
        .padding(.horizontal, 9)
        .frame(minHeight: 24)
        .background(RoundedRectangle(cornerRadius: 6).fill(theme.inverse))
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("Live")
    }
}

/// A show's next start as the crew read it (mockup "Shows"): "Today 9:30 PM", else the weekday, the
/// date and the time ("Sun, Dec 27, 3:00 PM"), in the device's locale and time zone.
enum ShowTime {
    static func text(_ d: Date, now: Date = Date(), calendar: Calendar = .current) -> String {
        let time = d.formatted(date: .omitted, time: .shortened)
        if calendar.isDate(d, inSameDayAs: now) {
            return "Today \(time)"
        }
        return d.formatted(.dateTime.weekday(.abbreviated).month(.abbreviated).day().hour().minute())
    }
}
