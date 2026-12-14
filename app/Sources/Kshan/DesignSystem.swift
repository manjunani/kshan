import SwiftUI
import AppKit

/// Kshan's design system: the "Clean Slate" palette (near-white neutrals, one blue accent) with a dark
/// counterpart, spacing and radius tokens, and the shared building blocks every screen uses.
/// Animations are short and event-driven (hover, state change); nothing animates while the app is idle,
/// and Reduce Motion turns movement off.
enum DS {
    // MARK: Colour
    static let background = dynamic(light: 0xF4F4F5, dark: 0x101013)
    static let surface = dynamic(light: 0xFFFFFF, dark: 0x18181B)
    static let sunken = dynamic(light: 0xECECEF, dark: 0x202024)
    static let text = dynamic(light: 0x18181B, dark: 0xF4F4F5)
    static let textMuted = dynamic(light: 0x52525B, dark: 0xA1A1AA)
    static let textFaint = dynamic(light: 0x67676F, dark: 0x8B8B94)
    static let border = dynamic(light: 0xE4E4E7, dark: 0x2A2A30)
    static let outline = dynamic(light: 0x8E8E96, dark: 0x52525B)
    static let accent = dynamic(light: 0x2563EB, dark: 0x3B82F6)
    static let accentStrong = dynamic(light: 0x1D4ED8, dark: 0x60A5FA)
    static let accentSoft = dynamic(light: 0xEFF4FF, dark: 0x1B2A4A)
    static let good = dynamic(light: 0x15803D, dark: 0x22C55E)
    static let warn = dynamic(light: 0xB45309, dark: 0xF59E0B)
    static let bad = dynamic(light: 0xB91C1C, dark: 0xEF4444)
    static let info = dynamic(light: 0x0369A1, dark: 0x38BDF8)

    // MARK: Spacing (4 pt grid)
    static let s1: CGFloat = 4
    static let s2: CGFloat = 8
    static let s3: CGFloat = 12
    static let s4: CGFloat = 16
    static let s5: CGFloat = 24
    static let s6: CGFloat = 32

    // MARK: Radius
    static let radiusCard: CGFloat = 10
    static let radiusInput: CGFloat = 6
    static let radiusChip: CGFloat = 5

    // MARK: Type (system font; numbers use monospaced digits)
    static let pageTitle = Font.system(size: 24, weight: .semibold)
    static let sectionTitle = Font.system(size: 15, weight: .semibold)
    static let cardTitle = Font.system(size: 13, weight: .semibold)
    static let body = Font.system(size: 13)
    static let meta = Font.system(size: 11)
    static let overline = Font.system(size: 10, weight: .semibold)
    static let bigNumber = Font.system(size: 26, weight: .semibold).monospacedDigit()

    static func dynamic(light: UInt32, dark: UInt32) -> Color {
        Color(nsColor: NSColor(name: nil) { appearance in
            let isDark = appearance.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua
            return NSColor(hex: isDark ? dark : light)
        })
    }
}

extension NSColor {
    convenience init(hex: UInt32) {
        self.init(srgbRed: CGFloat((hex >> 16) & 0xFF) / 255, green: CGFloat((hex >> 8) & 0xFF) / 255,
                  blue: CGFloat(hex & 0xFF) / 255, alpha: 1)
    }
}

// MARK: - Status

enum StatusState {
    case ok, warn, error, info, running, neutral

    var color: Color {
        switch self {
        case .ok: return DS.good
        case .warn: return DS.warn
        case .error: return DS.bad
        case .info: return DS.info
        case .running: return DS.accent
        case .neutral: return DS.textMuted
        }
    }

    var icon: String {
        switch self {
        case .ok: return "checkmark.circle.fill"
        case .warn: return "exclamationmark.triangle.fill"
        case .error: return "xmark.octagon.fill"
        case .info: return "info.circle.fill"
        case .running: return "circle.dotted.circle"
        case .neutral: return "circle"
        }
    }
}

/// Small coloured chip: icon plus word (never colour alone).
struct StatusChip: View {
    let text: String
    let state: StatusState
    var icon: String? = nil
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    init(_ text: String, state: StatusState, icon: String? = nil) {
        self.text = text; self.state = state; self.icon = icon
    }

    var body: some View {
        HStack(spacing: 4) {
            if state == .running && !reduceMotion {
                Image(systemName: icon ?? state.icon).symbolEffect(.pulse, options: .repeating)
            } else {
                Image(systemName: icon ?? state.icon)
            }
            Text(text).lineLimit(1)
        }
        .font(.system(size: 11, weight: .medium))
        .foregroundStyle(state.color)
        .padding(.horizontal, 7).padding(.vertical, 3)
        .background(state.color.opacity(0.12), in: RoundedRectangle(cornerRadius: DS.radiusChip))
        .accessibilityElement(children: .combine)
    }
}

/// Full-width notice with a semantic colour at 10%.
struct Banner<Trailing: View>: View {
    let text: String
    let state: StatusState
    @ViewBuilder var trailing: () -> Trailing

    init(_ text: String, state: StatusState, @ViewBuilder trailing: @escaping () -> Trailing = { EmptyView() }) {
        self.text = text; self.state = state; self.trailing = trailing
    }

    var body: some View {
        HStack(spacing: DS.s2) {
            Image(systemName: state.icon).foregroundStyle(state.color)
            Text(text).foregroundStyle(DS.text).fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
            Spacer(minLength: 0)
            trailing()
        }
        .font(DS.body)
        .padding(DS.s3)
        .background(state.color.opacity(0.10), in: RoundedRectangle(cornerRadius: DS.radiusInput))
        .overlay(RoundedRectangle(cornerRadius: DS.radiusInput).stroke(state.color.opacity(0.25)))
    }
}

// MARK: - Page structure

/// Title row at the top of every screen: overline, title, one-line explanation and actions on the right.
struct PageHeader<Actions: View>: View {
    let title: String
    var subtitle: String? = nil
    var overline: String? = nil
    var term: GlossaryTerm? = nil
    @ViewBuilder var actions: () -> Actions

    init(_ title: String, subtitle: String? = nil, overline: String? = nil, term: GlossaryTerm? = nil,
         @ViewBuilder actions: @escaping () -> Actions = { EmptyView() }) {
        self.title = title; self.subtitle = subtitle; self.overline = overline; self.term = term; self.actions = actions
    }

    var body: some View {
        HStack(alignment: .center, spacing: DS.s3) {
            VStack(alignment: .leading, spacing: 2) {
                if let overline {
                    Text(overline.uppercased()).font(DS.overline).tracking(0.6).foregroundStyle(DS.accent)
                }
                HStack(spacing: 6) {
                    Text(title).font(DS.pageTitle).foregroundStyle(DS.text)
                    if let term { HelpTip(term: term) }
                }
                if let subtitle {
                    Text(subtitle).font(DS.body).foregroundStyle(DS.textMuted)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            Spacer(minLength: DS.s3)
            HStack(spacing: DS.s2) { actions() }
        }
        .padding(.horizontal, DS.s5).padding(.top, DS.s4).padding(.bottom, DS.s3)
        .accessibilityElement(children: .contain)
    }
}

/// Section label inside a page.
struct SectionTitle: View {
    let text: String
    var systemImage: String? = nil
    var term: GlossaryTerm? = nil
    init(_ text: String, systemImage: String? = nil, term: GlossaryTerm? = nil) {
        self.text = text; self.systemImage = systemImage; self.term = term
    }
    var body: some View {
        HStack(spacing: 6) {
            if let systemImage { Image(systemName: systemImage).foregroundStyle(DS.textMuted) }
            Text(text).font(DS.sectionTitle).foregroundStyle(DS.text)
            if let term { HelpTip(term: term) }
        }
    }
}

/// Surface card with a subtle border; lifts slightly on hover.
struct Card<Content: View>: View {
    var title: String? = nil
    var systemImage: String? = nil
    var term: GlossaryTerm? = nil
    var padding: CGFloat = DS.s4
    var hoverLift = true
    @ViewBuilder var content: () -> Content
    @State private var hovering = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    init(_ title: String? = nil, systemImage: String? = nil, term: GlossaryTerm? = nil, padding: CGFloat = DS.s4,
         hoverLift: Bool = true, @ViewBuilder content: @escaping () -> Content) {
        self.title = title; self.systemImage = systemImage; self.term = term
        self.padding = padding; self.hoverLift = hoverLift; self.content = content
    }

    var body: some View {
        VStack(alignment: .leading, spacing: DS.s3) {
            if let title {
                HStack(spacing: 6) {
                    if let systemImage { Image(systemName: systemImage).foregroundStyle(DS.textMuted) }
                    Text(title).font(DS.cardTitle).foregroundStyle(DS.text)
                    if let term { HelpTip(term: term) }
                    Spacer(minLength: 0)
                }
            }
            content()
        }
        .padding(padding)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(DS.surface, in: RoundedRectangle(cornerRadius: DS.radiusCard))
        .overlay(RoundedRectangle(cornerRadius: DS.radiusCard)
            .stroke(hovering && hoverLift ? DS.outline.opacity(0.7) : DS.border, lineWidth: 1))
        .shadow(color: .black.opacity(hovering && hoverLift ? 0.08 : 0), radius: 8, y: 3)
        .offset(y: hovering && hoverLift && !reduceMotion ? -1 : 0)
        .animation(reduceMotion ? nil : .easeOut(duration: 0.15), value: hovering)
        .onHover { hovering = $0 }
    }
}

/// One number with a label and a hint.
struct MetricTile: View {
    let title: String
    let value: String
    var hint: String? = nil
    var systemImage: String? = nil
    var term: GlossaryTerm? = nil
    var state: StatusState = .neutral

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack(spacing: 4) {
                if let systemImage { Image(systemName: systemImage) }
                Text(title)
                if let term { HelpTip(term: term) }
            }
            .font(DS.meta).foregroundStyle(DS.textMuted)
            Text(value).font(DS.bigNumber).foregroundStyle(state == .neutral ? DS.text : state.color)
                .lineLimit(1).minimumScaleFactor(0.6)
            if let hint { Text(hint).font(DS.meta).foregroundStyle(DS.textFaint).lineLimit(2) }
        }
        .padding(DS.s3)
        .frame(maxWidth: .infinity, minHeight: 84, alignment: .topLeading)
        .background(DS.surface, in: RoundedRectangle(cornerRadius: DS.radiusCard))
        .overlay(RoundedRectangle(cornerRadius: DS.radiusCard).stroke(DS.border))
        .accessibilityElement(children: .combine)
    }
}

/// Empty screen or panel: what is missing and what to do next.
struct EmptyState: View {
    let icon: String
    let title: String
    var message: String? = nil
    var actionTitle: String? = nil
    var action: (() -> Void)? = nil

    init(icon: String, title: String, message: String? = nil, actionTitle: String? = nil, action: (() -> Void)? = nil) {
        self.icon = icon; self.title = title; self.message = message; self.actionTitle = actionTitle; self.action = action
    }

    var body: some View {
        VStack(spacing: DS.s3) {
            Image(systemName: icon).font(.system(size: 30, weight: .light)).foregroundStyle(DS.textFaint)
                .frame(width: 64, height: 64)
                .background(DS.sunken, in: Circle())
            Text(title).font(DS.sectionTitle).foregroundStyle(DS.text).multilineTextAlignment(.center)
            if let message {
                Text(message).font(DS.body).foregroundStyle(DS.textMuted).multilineTextAlignment(.center)
                    .frame(maxWidth: 380).fixedSize(horizontal: false, vertical: true)
            }
            if let actionTitle, let action {
                Button(actionTitle, action: action).buttonStyle(.borderedProminent).padding(.top, DS.s1)
            }
        }
        .padding(DS.s5)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

/// Floating bar at the bottom of a list or grid for actions on the picked items.
struct ActionBar<Content: View>: View {
    @ViewBuilder var content: () -> Content
    var body: some View {
        HStack(spacing: DS.s2) { content() }
            .padding(.horizontal, DS.s4).padding(.vertical, DS.s2)
            .background(.regularMaterial, in: Capsule())
            .overlay(Capsule().stroke(DS.border))
            .shadow(color: .black.opacity(0.18), radius: 14, y: 6)
            .padding(.bottom, DS.s4)
    }
}

/// Progress with a label, speed and time left. Values update as progress arrives (no timer).
struct LiveProgress: View {
    let label: String
    let done: UInt64
    let total: UInt64
    var startedAt: Date? = nil
    /// When true, `done`/`total` are bytes and a speed is shown.
    var bytes = false
    var onCancel: (() -> Void)? = nil

    var fraction: Double { total > 0 ? min(1, Double(done) / Double(total)) : 0 }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: DS.s2) {
                StatusChip("Working", state: .running)
                Text(label).font(DS.body).foregroundStyle(DS.text).lineLimit(1).truncationMode(.middle)
                Spacer(minLength: 0)
                if total > 0 { Text("\(Int(fraction * 100))%").font(DS.body.monospacedDigit()).foregroundStyle(DS.textMuted) }
                if let onCancel { Button("Stop", action: onCancel).controlSize(.small) }
            }
            if total > 0 { ProgressView(value: fraction).tint(DS.accent) } else { ProgressView().progressViewStyle(.linear).tint(DS.accent) }
            if let detail { Text(detail).font(DS.meta.monospacedDigit()).foregroundStyle(DS.textFaint) }
        }
        .accessibilityElement(children: .combine)
    }

    private var detail: String? {
        guard let startedAt, total > 0, done > 0 else { return nil }
        let elapsed = Date().timeIntervalSince(startedAt)
        guard elapsed > 1 else { return nil }
        let rate = Double(done) / elapsed
        let left = Double(total - min(done, total)) / max(rate, 1)
        var parts: [String] = []
        if bytes { parts.append(String(format: "%.1f MB/s", rate / 1_000_000)) }
        parts.append(left < 60 ? String(format: "about %.0f s left", left) : String(format: "about %.0f min left", left / 60))
        return parts.joined(separator: " · ")
    }
}

/// A keyboard shortcut shown as a key cap.
struct KeyCap: View {
    let keys: String
    init(_ keys: String) { self.keys = keys }
    var body: some View {
        Text(keys).font(.system(size: 10, weight: .medium, design: .rounded)).foregroundStyle(DS.textMuted)
            .padding(.horizontal, 4).padding(.vertical, 1)
            .background(DS.sunken, in: RoundedRectangle(cornerRadius: 3))
            .overlay(RoundedRectangle(cornerRadius: 3).stroke(DS.border))
    }
}

extension View {
    /// Page background for a screen.
    func pageBackground() -> some View { background(DS.background) }

    /// Grouped form that blends with the page background.
    func dsForm() -> some View {
        formStyle(.grouped).scrollContentBackground(.hidden).background(DS.background).textFieldStyle(.roundedBorder)
    }
}
