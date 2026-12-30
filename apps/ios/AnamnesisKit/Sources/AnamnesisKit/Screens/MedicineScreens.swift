import AnamnesisCore
import SwiftUI

struct MedicinesScreen: View {
    let person: PersonInfo
    @State private var task: FormTask?
    var body: some View {
        Loaded { [id = person.id] in try Read.json(try $0.medicines(person: id), as: Medicines.self) } content: { all in
            List {
                ForPersonSection(person: person)
                let current = all.plans.filter(\.current), old = all.plans.filter { !$0.current }
                Section("Taken now") {
                    ForEach(current) { PlanLink(person: person, plan: $0) }
                    if current.isEmpty { Text("No plan is written down.").foregroundStyle(.secondary) }
                }
                if !old.isEmpty { Section("Before") { ForEach(old) { PlanLink(person: person, plan: $0) } } }
                let planned = Set(all.plans.compactMap(\.plan.medicine)), rest = all.medicines.filter { !planned.contains($0.id) }
                if !rest.isEmpty { Section("Without a plan") { ForEach(rest) { RecordLink(person: person, shown: $0, showsTitle: false) } } }
                if person.canWrite {
                    Section {
                        Button("Add a medicine", systemImage: "plus") { task = FormTask(person: person.id, type: "MedicineDefined") }.accessibilityIdentifier("add-medicine")
                        if !all.medicines.isEmpty { Button("Start a plan", systemImage: "calendar.badge.plus") { task = FormTask(person: person.id, type: "RegimenStarted") } }
                    }
                }
            }
            .insetGroups()
        }
        .navigationTitle("Medicines")
        .inlineTitle()
        .sheet(item: $task) { FormSheet(task: $0) }
    }
}

private struct PlanLink: View {
    let person: PersonInfo
    let plan: Medicines.Plan
    var body: some View {
        NavigationLink(value: Route.plan(person: person.id, plan: plan.id)) {
            VStack(alignment: .leading, spacing: 2) {
                Text(verbatim: plan.plan.medicineName ?? String(localized: "Unknown medicine")).font(.headline)
                if plan.plan.conflict != nil { Label("The plans contradict each other", systemImage: "exclamationmark.triangle").font(.subheadline) }
                else if let words = plan.today {
                    Group {
                        Text(verbatim: words.stopped ? String(localized: "Stopped on \(Clock.shortDay(words.from))") : words.dose + ", " + words.schedule)
                        if plan.now == nil { Text("From \(Clock.shortDay(words.from))") }
                        if let next = plan.next { Text("From \(Clock.shortDay(next.from)): \(next.stopped ? String(localized: "stopped") : next.dose)") }
                    }
                    .font(.subheadline).foregroundStyle(.secondary)
                }
            }
        }
    }
}

struct PlanScreen: View {
    let person: PersonInfo
    let plan: String
    @Environment(AppModel.self) private var model
    @State private var task: FormTask?
    var body: some View {
        Loaded { [id = person.id, plan] health in
            (try Read.json(try health.medicines(person: id), as: Medicines.self).plans.first { $0.id == plan }, try Read.json(try health.alert(person: id, plan: plan), as: Alert?.self))
        } content: { found, alert in
            if let found {
                List {
                    ForPersonSection(person: person)
                    if found.plan.conflict != nil { Section { NavigationLink(value: Route.conflicts(person.id)) { Label("The plans contradict each other. Choose what is right.", systemImage: "arrow.triangle.branch") } } }
                    ForEach(Array(found.words.enumerated().reversed()), id: \.offset) { _, words in
                        Section {
                            LabeledContent("From", value: Clock.shortDay(words.from))
                            if words.stopped { Text("Stopped").font(.headline) } else {
                                LabeledContent("Dose", value: words.dose)
                                LabeledContent("When", value: words.schedule)
                                if let until = words.until { LabeledContent("Last day", value: Clock.shortDay(until)) }
                            }
                            if let reason = words.reason { LabeledContent("Reason", value: reason) }
                        }
                    }
                    if person.canWrite, found.current {
                        Section {
                            Button("Change the dose or the times") { task = FormTask(person: person.id, type: "RegimenChanged", data: .object(["regimen": .text(plan), "effective": .text(Clock.date(.now))])) }
                            Button("End this plan") { task = FormTask(person: person.id, type: "RegimenStopped", data: .object(["regimen": .text(plan), "effective": .text(Clock.date(.now))])) }
                        }
                    }
                    if person.members.count > 1, model.status?.server != nil, found.current { AlertSection(person: person, plan: plan, alert: alert) }
                    Section { NavigationLink("The entry itself", value: Route.record(person: person.id, record: plan)) }
                }
                .insetGroups()
                .navigationTitle(found.plan.medicineName ?? String(localized: "Plan"))
            }
        }
        .inlineTitle()
        .sheet(item: $task) { FormSheet(task: $0) }
    }
}

/// "Tell us if this is not logged in time." Off unless someone turns it on for this plan.
private struct AlertSection: View {
    let person: PersonInfo
    let plan: String
    let alert: Alert?
    @Environment(AppModel.self) private var model
    @State private var minutes = 60
    @State private var accounts: Set<String> = []
    @State private var saving: Task<Void, Never>?
    var body: some View {
        Section {
            ForEach(person.members) { member in
                Toggle(isOn: Binding(get: { accounts.contains(member.account) }, set: { on in if on { accounts.insert(member.account) } else { accounts.remove(member.account) }; save() })) {
                    Text(member.me ? String(localized: "Me") : model.name(member.account))
                }
            }
            Stepper("After \(minutes) minutes", value: Binding(get: { minutes }, set: { minutes = $0; if !accounts.isEmpty { save() } }), in: 5...720, step: 5)
        } header: { Text("Tell them when a dose is not logged") } footer: { Text("It can also mean that the phone of \(person.name) is offline. Our server learns only that some reminder of yours was due, not whose or for what.") }
        .onAppear { show(alert) }
    }
    private func show(_ alert: Alert?) { minutes = alert?.graceMinutes ?? 60; accounts = Set(alert?.accounts ?? []) }
    /// One after the other, so that the last tap is what counts. If it fails, the switches show what is stored.
    private func save() {
        let before = saving
        let (person, plan, minutes, accounts) = (person.id, plan, UInt32(minutes), accounts.sorted())
        saving = Task {
            await before?.value
            do {
                try await model.write { try $0.setAlert(person: person, plan: plan, graceMinutes: minutes, accounts: accounts) }
                if !accounts.isEmpty { await model.askForReminders() }
            } catch {
                model.problem = Problem(error)
                if let stored: Alert? = try? await model.get({ try $0.alert(person: person, plan: plan) }) { show(stored) }
            }
        }
    }
}

enum Names {
    /// The core knows accounts only by their ID, and shows the same eight signs as author.
    static func short(_ account: String) -> String { String(localized: "Account \(String(account.prefix(8)))") }
    static func role(_ role: String) -> String {
        switch role {
        case "owner": String(localized: "Owner: may do everything, also share")
        case "editor": String(localized: "Editor: may write and correct everything")
        case "logger": String(localized: "Logger: may log doses, symptoms and notes")
        case "viewer": String(localized: "Viewer: may only read")
        default: role
        }
    }
}
