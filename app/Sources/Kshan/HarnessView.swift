import SwiftUI
import AppKit
import Combine
import UserNotifications
import CamHubCore

// MARK: - Hooks the app calls

/// Tells Kshan's recipes what happened. Every call returns at once; the work runs in the core.
enum HarnessHooks {
    /// Once at launch: notifications for recipes, and the scheduler for times of day, new SD cards
    /// or folders and finished video jobs.
    static func start() {
        Task.detached(priority: .utility) {
            harnessStart(notifierImpl: HarnessNotifications.shared)
            let on = listRecipes().contains { $0.enabled }
            await MainActor.run { AgentLinkModel.shared.recipesOn = on }
        }
    }

    /// A camera was plugged in. `connection` identifies this connection (recipes run once per id).
    static func cameraConnected(_ connection: String) {
        Task.detached(priority: .utility) { _ = harnessEvent(kind: "camera_connected", detail: connection) }
    }

    /// A backup the app ran has finished. `clips`: local files of the new copies, when known.
    static func backupFinished(clips: [String] = []) {
        let data = (try? JSONSerialization.data(withJSONObject: ["clips": clips])) ?? Data()
        let detail = String(data: data, encoding: .utf8) ?? ""
        Task.detached(priority: .utility) { _ = harnessEvent(kind: "backup_finished", detail: detail) }
    }
}

/// Posts recipe notifications in Notification Center.
final class HarnessNotifications: HarnessNotifier, @unchecked Sendable {
    static let shared = HarnessNotifications()

    func notify(title: String, body: String) {
        // A bare executable (swift run) has no bundle id and cannot use Notification Center.
        guard Bundle.main.bundleIdentifier != nil else { NSLog("Kshan recipe: %@: %@", title, body); return }
        let center = UNUserNotificationCenter.current()
        center.requestAuthorization(options: [.alert, .sound]) { granted, _ in
            guard granted else { return }
            let content = UNMutableNotificationContent()
            content.title = title
            content.body = body
            center.add(UNNotificationRequest(identifier: UUID().uuidString, content: content, trigger: nil))
        }
    }
}

// MARK: - Model

@MainActor
final class HarnessModel: ObservableObject {
    static let shared = HarnessModel()
    @Published var rules: HarnessRules?
    @Published var tools: [HarnessTool] = []
    @Published var knownAgents: [String] = []
    @Published var destinations: [Destination] = []
    @Published var recipes: [(recipe: Recipe, words: String)] = []
    @Published var timeline: [TimelineEntry] = []
    @Published var moreTimeline = false
    @Published var message: String?

    func loadRules() {
        Task {
            guard let r = try? await runCore({ () -> (HarnessRules, [HarnessTool], [String], [Destination]) in
                (harnessRules(), harnessTools(), harnessKnownAgents(), (try? listDestinations()) ?? [])
            }) else { return }
            rules = r.0; tools = r.1; knownAgents = r.2; destinations = r.3
        }
    }

    func saveRules(_ r: HarnessRules) {
        Task {
            do {
                rules = try await runCore { try setHarnessRules(rulesIn: r) }
                message = "Rules saved. They apply to the next request."
            } catch { message = report("rules", error) }
        }
    }

    func loadRecipes() {
        Task {
            guard let r = try? await runCore({ listRecipes().map { ($0, recipeWords(recipe: $0)) } }) else { return }
            if r.map(\.0) != recipes.map(\.recipe) { recipes = r }
            AgentLinkModel.shared.recipesOn = r.contains { $0.0.enabled }
        }
    }

    func setEnabled(_ id: String, _ on: Bool) {
        Task {
            do { _ = try await runCore { try setRecipeEnabled(id: id, enabled: on) } }
            catch { message = report("recipe", error) }
            loadRecipes()
        }
    }

    func runNow(_ id: String) {
        Task {
            do { message = try await runCore { try runRecipeNow(id: id) } }
            catch { message = report("recipe", error) }
            loadRecipes()
        }
    }

    static let pageSize: UInt32 = 60

    /// Reads the newest entries again, or (older) the page before the last one shown.
    func loadTimeline(older: Bool = false) {
        let before = older ? timeline.last?.time : nil
        let size = Self.pageSize
        Task {
            guard let page = try? await runCore({ try harnessTimeline(limit: size, before: before) }) else { return }
            if older {
                let known = Set(timeline.map(\.id))
                timeline.append(contentsOf: page.filter { !known.contains($0.id) })
            } else if page != Array(timeline.prefix(page.count)) || timeline.isEmpty {
                timeline = page
            }
            moreTimeline = page.count == Int(size)
        }
    }

    func undo(_ token: String) {
        Task {
            do { message = try await runCore { try harnessUndo(token: token) } }
            catch { message = report("undo", error) }
            loadTimeline()
            loadRecipes()
        }
    }
}

// MARK: - Tabs on the Agents page

enum AgentsTab: String, CaseIterable, Identifiable {
    case connect = "Connect", rules = "Rules", recipes = "Recipes", timeline = "Timeline"
    var id: String { rawValue }
    var icon: String {
        switch self {
        case .connect: return "link"
        case .rules: return "checklist"
        case .recipes: return "wand.and.stars"
        case .timeline: return "clock.arrow.circlepath"
        }
    }
}

/// The tab picker under the Agents page header.
struct AgentsTabBar: View {
    @Binding var tab: AgentsTab
    var body: some View {
        Picker("Show", selection: $tab) {
            ForEach(AgentsTab.allCases) { t in Label(t.rawValue, systemImage: t.icon).tag(t) }
        }
        .pickerStyle(.segmented)
        .labelsHidden()
        .padding(.horizontal, DS.s5).padding(.vertical, DS.s2)
    }
}

// MARK: - Rules

struct HarnessRulesView: View {
    @ObservedObject var model = HarnessModel.shared
    /// "" edits the rules for everyone; otherwise an agent's name.
    @State private var who = ""
    @State private var draft: AgentRules?

    var body: some View {
        Form {
            if let rules = model.rules {
                whoSection(rules)
                if let d = draft {
                    toolsSection(d)
                    limitsSection(d)
                    Section {
                        HStack {
                            if !who.isEmpty {
                                Button("Remove \(who)'s rules", role: .destructive) { removeAgent(rules) }
                            }
                            Spacer()
                            if let m = model.message { Text(m).font(.callout).foregroundStyle(DS.textMuted) }
                            Button("Save rules") { save(rules) }.buttonStyle(.borderedProminent)
                                .keyboardShortcut("s", modifiers: .command)
                        }
                    } footer: {
                        Text("Recipes follow these rules too, as \u{201C}Recipe: name\u{201D}.").font(DS.meta).foregroundStyle(DS.textFaint)
                    }
                }
            } else {
                Text("Loading rules…").foregroundStyle(DS.textMuted)
            }
        }
        .dsForm()
        .onAppear {
            if let r = model.rules { draft = current(r) }
            model.loadRules()
        }
        .onChange(of: model.rules) { _, r in if let r { draft = current(r) } }
        .onChange(of: who) { _, _ in if let r = model.rules { draft = current(r) } }
    }

    private func current(_ r: HarnessRules) -> AgentRules {
        if who.isEmpty { return r.defaultRules }
        if let own = r.agents.first(where: { $0.agent.caseInsensitiveCompare(who) == .orderedSame }) {
            // A tool left out of an agent's set follows the rules for everyone: show that mode.
            var full = own
            for t in r.defaultRules.tools where !own.tools.contains(where: { $0.tool == t.tool }) { full.tools.append(t) }
            return full
        }
        return AgentRules(agent: who, tools: r.defaultRules.tools, limits: r.defaultRules.limits)
    }

    private func whoSection(_ rules: HarnessRules) -> some View {
        let named = rules.agents.map(\.agent)
        let others = model.knownAgents.filter { a in !named.contains { $0.caseInsensitiveCompare(a) == .orderedSame } }
        return Section {
            Picker("Rules for", selection: $who) {
                Text("Everyone").tag("")
                ForEach(named, id: \.self) { Text($0).tag($0) }
                if !who.isEmpty && !named.contains(who) { Text("\(who) (new)").tag(who) }
            }
            if !others.isEmpty {
                Menu("Add rules for one agent") {
                    ForEach(others, id: \.self) { a in Button(a) { who = a } }
                }
            }
            Label("Agent names are what each app says it is (self-reported). Any app can use any name, so keep risky actions on \u{201C}Ask me\u{201D}.",
                  systemImage: "person.crop.circle.badge.questionmark")
                .font(.callout).foregroundStyle(DS.textMuted)
        } header: {
            TermLabel("Whose rules", term: .agentRules)
        }
    }

    private func modeBinding(_ tool: String) -> Binding<RuleMode> {
        Binding(
            get: { draft?.tools.first { $0.tool == tool }?.mode ?? .ask },
            set: { m in
                guard var d = draft else { return }
                if let i = d.tools.firstIndex(where: { $0.tool == tool }) { d.tools[i].mode = m }
                else { d.tools.append(ToolRule(tool: tool, mode: m)) }
                draft = d
            })
    }

    private func toolsSection(_ d: AgentRules) -> some View {
        Section {
            ForEach(model.tools, id: \.tool) { t in
                VStack(alignment: .leading, spacing: 2) {
                    HStack {
                        Text(t.label)
                        if t.kind == "read" { StatusChip("Looks only", state: .neutral) }
                        if t.kind == "delete" { StatusChip("Deletes", state: .warn) }
                        Spacer()
                        Picker(t.label, selection: modeBinding(t.tool)) {
                            Text("Allow").tag(RuleMode.allow)
                            Text("Ask me").tag(RuleMode.ask)
                            Text("Never").tag(RuleMode.never)
                        }
                        .pickerStyle(.segmented).labelsHidden().frame(width: 220)
                    }
                    if let n = t.note { Text(n).font(DS.meta).foregroundStyle(DS.textFaint) }
                }
            }
        } header: {
            Text("What \(who.isEmpty ? "agents" : who) may do")
        } footer: {
            Text("Allow: runs and is logged. Ask me: waits for Approve in the bar at the top. Never: refused with a message. Agents can read these rules but never change them."
                 + (who.isEmpty ? "" : " Rules for one agent can only be stricter than the rules for everyone: the stricter choice, the lower daily limit, both quiet hours and only backup places both allow apply."))
                .font(DS.meta).foregroundStyle(DS.textFaint)
        }
    }

    private func minuteDate(_ m: UInt32) -> Date {
        Calendar.current.date(bySettingHour: Int(m / 60), minute: Int(m % 60), second: 0, of: Date()) ?? Date()
    }

    private func minutes(_ d: Date) -> UInt32 {
        let c = Calendar.current.dateComponents([.hour, .minute], from: d)
        return UInt32((c.hour ?? 0) * 60 + (c.minute ?? 0))
    }

    private func limitsSection(_ d: AgentRules) -> some View {
        Section {
            Toggle("Daily limit for copying and making videos", isOn: Binding(
                get: { draft?.limits.maxGbPerDay != nil },
                set: { on in draft?.limits.maxGbPerDay = on ? 50 : nil }))
            if let gb = d.limits.maxGbPerDay {
                Stepper(value: Binding(get: { gb }, set: { draft?.limits.maxGbPerDay = max(1, $0) }), in: 1...10_000, step: 5) {
                    Text("At most \(Int(gb)) GB a day")
                }
            }
            Toggle("Quiet hours (no actions)", isOn: Binding(
                get: { draft?.limits.quietStartMinute != nil },
                set: { on in
                    draft?.limits.quietStartMinute = on ? 22 * 60 : nil
                    draft?.limits.quietEndMinute = on ? 7 * 60 : nil
                }))
            if let s = d.limits.quietStartMinute, let e = d.limits.quietEndMinute {
                DatePicker("From", selection: Binding(get: { minuteDate(s) }, set: { draft?.limits.quietStartMinute = minutes($0) }),
                           displayedComponents: .hourAndMinute)
                DatePicker("Until", selection: Binding(get: { minuteDate(e) }, set: { draft?.limits.quietEndMinute = minutes($0) }),
                           displayedComponents: .hourAndMinute)
                Text("Looking at things stays allowed during quiet hours.").font(DS.meta).foregroundStyle(DS.textFaint)
            }
            Toggle("Back up only to some places", isOn: Binding(
                get: { draft?.limits.allowedDestinationIds != nil },
                set: { on in draft?.limits.allowedDestinationIds = on ? model.destinations.filter(\.enabled).map(\.id) : nil }))
            if let allowed = d.limits.allowedDestinationIds {
                if model.destinations.isEmpty {
                    Text("No backup places set up yet.").foregroundStyle(DS.textMuted)
                }
                ForEach(model.destinations, id: \.id) { dest in
                    Toggle(dest.name, isOn: Binding(
                        get: { allowed.contains(dest.id) },
                        set: { on in
                            var ids = draft?.limits.allowedDestinationIds ?? []
                            ids.removeAll { $0 == dest.id }
                            if on { ids.append(dest.id) }
                            draft?.limits.allowedDestinationIds = ids
                        }))
                }
            }
        } header: {
            Text("Limits")
        }
    }

    private func save(_ rules: HarnessRules) {
        guard let d = draft else { return }
        var r = rules
        if who.isEmpty {
            r.defaultRules = d
        } else if let i = r.agents.firstIndex(where: { $0.agent.caseInsensitiveCompare(who) == .orderedSame }) {
            r.agents[i] = d
        } else {
            r.agents.append(d)
        }
        model.saveRules(r)
    }

    private func removeAgent(_ rules: HarnessRules) {
        var r = rules
        r.agents.removeAll { $0.agent.caseInsensitiveCompare(who) == .orderedSame }
        who = ""
        model.saveRules(r)
    }
}

// MARK: - Recipes

struct HarnessRecipesView: View {
    @ObservedObject var model = HarnessModel.shared
    private let timer = Timer.publish(every: 3, on: .main, in: .common).autoconnect()

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: DS.s3) {
                Text("A recipe does something by itself when something happens. Turn on the ones you want. Recipes run while Kshan is open, follow your rules and never delete anything.")
                    .font(.callout).foregroundStyle(DS.textMuted)
                if let m = model.message { Banner(m, state: .info) }
                ForEach(model.recipes, id: \.recipe.id) { item in
                    RecipeCard(recipe: item.recipe, words: item.words)
                }
                if model.recipes.isEmpty {
                    EmptyState(icon: "wand.and.stars", title: "No recipes yet")
                }
                HStack(spacing: 4) { Text("What is a recipe?").font(DS.meta).foregroundStyle(DS.textFaint); HelpTip(term: .recipe) }
            }
            .padding(DS.s5)
        }
        .onAppear { model.loadRecipes() }
        .onReceive(timer) { _ in model.loadRecipes() }
    }
}

struct RecipeCard: View {
    @ObservedObject var model = HarnessModel.shared
    let recipe: Recipe
    let words: String

    var body: some View {
        Card {
            VStack(alignment: .leading, spacing: DS.s2) {
                HStack(spacing: DS.s2) {
                    Image(systemName: icon).foregroundStyle(DS.accent)
                    Text(recipe.name).font(DS.cardTitle)
                    if recipe.running { StatusChip("Running", state: .running) }
                    Spacer()
                    Button("Run now") { model.runNow(recipe.id) }
                        .disabled(recipe.running)
                        .help("Run it once now, even when it is off")
                    Toggle("On", isOn: Binding(get: { recipe.enabled }, set: { model.setEnabled(recipe.id, $0) }))
                        .toggleStyle(.switch).labelsHidden()
                        .accessibilityLabel("Turn \(recipe.name) on or off")
                }
                Text(words).foregroundStyle(DS.textMuted)
                HStack(spacing: DS.s2) {
                    if let t = recipe.lastRun {
                        Text("Last run ") + Text(Date(timeIntervalSince1970: TimeInterval(t)), style: .relative) + Text(" ago")
                    } else {
                        Text("Not run yet")
                    }
                    if let r = recipe.lastResult { Text("· \(r)").lineLimit(2) }
                }
                .font(DS.meta).foregroundStyle(DS.textFaint)
            }
        }
    }

    private var icon: String {
        switch recipe.when {
        case .cameraConnected: return "cable.connector"
        case .backupFinished: return "externaldrive.badge.checkmark"
        case .newClipsFound: return "film.stack"
        case .sourceAdded: return "sdcard"
        case .videoJobFinished: return "film"
        case .timeOfDay: return "clock"
        }
    }
}

// MARK: - Timeline

struct HarnessTimelineView: View {
    @ObservedObject var model = HarnessModel.shared
    @State private var filter = "all"
    private let timer = Timer.publish(every: 5, on: .main, in: .common).autoconnect()

    private var shown: [TimelineEntry] {
        filter == "all" ? model.timeline : model.timeline.filter { $0.whoKind == filter }
    }

    var body: some View {
        VStack(spacing: 0) {
            HStack {
                Picker("Show", selection: $filter) {
                    Text("Everything").tag("all")
                    Text("You").tag("you")
                    Text("Agents").tag("agent")
                    Text("Recipes").tag("recipe")
                }
                .pickerStyle(.segmented).labelsHidden().frame(maxWidth: 420)
                HelpTip(term: .timeline)
                Spacer()
                if let m = model.message { Text(m).font(.callout).foregroundStyle(DS.textMuted).lineLimit(1) }
                Button { model.loadTimeline() } label: { Label("Refresh", systemImage: "arrow.clockwise") }
            }
            .padding(.horizontal, DS.s5).padding(.vertical, DS.s2)
            List {
                ForEach(shown, id: \.id) { e in TimelineRow(entry: e) }
                if model.moreTimeline {
                    Button("Show older") { model.loadTimeline(older: true) }
                }
            }
            .overlay {
                if shown.isEmpty { ContentUnavailableView("Nothing here yet", systemImage: "clock.arrow.circlepath") }
            }
        }
        .onAppear { model.loadTimeline() }
        .onReceive(timer) { _ in model.loadTimeline() }
    }
}

struct TimelineRow: View {
    @ObservedObject var model = HarnessModel.shared
    let entry: TimelineEntry

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: DS.s2) {
            Text(Date(timeIntervalSince1970: TimeInterval(entry.time)).formatted(date: .abbreviated, time: .shortened))
                .font(DS.meta.monospacedDigit()).foregroundStyle(DS.textFaint).frame(width: 130, alignment: .leading)
            StatusChip(entry.who, state: state, icon: icon)
            VStack(alignment: .leading, spacing: 2) {
                Text(entry.what).lineLimit(2)
                Text(entry.result).font(.callout).foregroundStyle(DS.textMuted).lineLimit(2)
                if entry.undoToken == nil, let h = entry.undoHint {
                    Text(h).font(DS.meta).foregroundStyle(DS.textFaint)
                }
            }
            Spacer()
            if let token = entry.undoToken {
                Button { model.undo(token) } label: { Label("Undo", systemImage: "arrow.uturn.backward") }
                    .help(entry.undoHint ?? "Undo")
            }
        }
        .padding(.vertical, 2)
    }

    private var state: StatusState {
        switch entry.whoKind {
        case "you": return .info
        case "recipe": return .running
        default: return .neutral
        }
    }

    private var icon: String {
        switch entry.whoKind {
        case "you": return "person.fill"
        case "recipe": return "wand.and.stars"
        default: return "sparkles"
        }
    }
}
