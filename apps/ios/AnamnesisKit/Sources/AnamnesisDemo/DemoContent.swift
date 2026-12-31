import AnamnesisCore
import AnamnesisKit
import AnamnesisShared
import CoreText
import Foundation

/// Invented people in the real core, in a temporary folder and without a server. Only in the Demo configuration.
public enum Demo {
    /// `check-release.sh` looks for this text.
    static let marker = "anamnesis-demo-content"

    /// The key in memory: every start begins anew.
    final class Keeper: SecretKeeper, @unchecked Sendable {
        private let lock = NSLock()
        private var secret: Data?
        func load() throws -> Data? { lock.withLock { secret } }
        func save(secret new: Data) throws { try lock.withLock { guard secret == nil else { throw KeeperError.Unavailable }; secret = new } }
        func delete() throws { lock.withLock { secret = nil } }
    }

    public static func phone() -> Phone {
        Phone(folder: .temporaryDirectory.appending(path: "\(marker)-\(UUID().uuidString)", directoryHint: .isDirectory), server: URL(string: "https://demo.invalid")!, keeper: Keeper())
    }
    public static func defaults() -> UserDefaults {
        let defaults = UserDefaults(suiteName: marker) ?? .standard
        defaults.removePersistentDomain(forName: marker)
        defaults.set(false, forKey: "appLock")
        return defaults
    }

    @MainActor public static func fill(_ model: AppModel) async {
        guard !ProcessInfo.processInfo.arguments.contains("-empty") else { return }
        model.openChat = { try written($0, person: $1, document: $2) }
        do { try await model.demo { try write($0) } } catch { print("\(marker): \(error)") }
    }

    /// A chat whose answers are written down here. Nothing leaves the phone.
    static func written(_ health: Health, person: String, document: Bool = false) throws -> Conversation {
        func quoted(_ text: String) throws -> String { String(decoding: try JSONEncoder().encode(text), as: UTF8.self) }
        func says(_ text: String) throws -> String { #"{"choices":[{"finish_reason":"stop","message":{"content":\#(try quoted(text))}}]}"# }
        let entry = try quoted(#"{"person":"\#(person)","name":"Headache","severity":"6","scale_max":"10","note":"Since this morning"}"#)
        if document {
            let test = try quoted(#"{"person":"\#(person)","type":"TestResultRecorded","data":{"name":"Example test","taken":"2026-11-03","results":[{"name":"Potassium","value":"4.4","unit":"mmol/L","reference":"3.5 - 5.1"}]}}"#)
            let call = #"{"choices":[{"finish_reason":"tool_calls","message":{"content":null,"tool_calls":[{"id":"1","function":{"name":"log_record","arguments":\#(test)}}]}}]}"#
            let first = try says("This is an example with a written answer, not one from your document. In the real app, the entries come from its text.")
            return try health.rehearseChat(person: person, answers: [call, first])
        }
        let call = #"{"choices":[{"finish_reason":"tool_calls","message":{"content":null,"tool_calls":[{"id":"1","function":{"name":"log_symptom","arguments":\#(entry)}}]}}]}"#
        let first = try says("I prepared an entry for the headache. Please check the card, and save it if it is right.")
        let others = try says("This is an example with written answers. In the real app, your question is answered here.")
        return try health.rehearseChat(person: person, answers: [call, first] + Array(repeating: others, count: 20))
    }

    /// A page to try the reading of a document with.
    static func report() -> Data {
        let out = NSMutableData()
        var box = CGRect(x: 0, y: 0, width: 595, height: 420)
        guard let to = CGDataConsumer(data: out), let pdf = CGContext(consumer: to, mediaBox: &box, nil) else { return Data() }
        pdf.beginPDFPage(nil)
        func put(_ text: String, _ x: CGFloat, _ y: CGFloat, _ size: CGFloat = 12) {
            let font = CTFontCreateWithName("Helvetica" as CFString, size, nil)
            let line = CTLineCreateWithAttributedString(NSAttributedString(string: text, attributes: [NSAttributedString.Key(kCTFontAttributeName as String): font]))
            pdf.textPosition = CGPoint(x: x, y: 420 - y)
            CTLineDraw(line, pdf)
        }
        put("Laboratory report (invented)", 60, 70, 18)
        put("Patient: Ann Example", 60, 105)
        put("Taken: 3 November 2026", 60, 125)
        for (i, row) in [["Test", "Result", "Unit", "Reference"], ["Haemoglobin", "13.9", "g/dL", "12.0 - 16.0"], ["Potassium", "4.4", "mmol/L", "3.5 - 5.1"]].enumerated() {
            for (x, cell) in zip([60, 230, 320, 420] as [CGFloat], row) { put(cell, x, 170 + CGFloat(i) * 24) }
        }
        pdf.endPDFPage()
        pdf.closePDF()
        return out as Data
    }

    static func write(_ health: Health) throws {
        let zone = TimeZone.current.identifier
        func add(_ person: String, _ kind: String, _ data: String, refs: [String] = []) throws -> String {
            let text = try health.add(person: person, kind: kind, data: data, instant: nil, refs: refs)
            struct Saved: Decodable { struct Record: Decodable { var id: String }; var record: Record }
            return try JSONDecoder().decode(Saved.self, from: Data(text.utf8)).record.id
        }
        func plan(_ person: String, _ name: String, _ amount: String, _ unit: String, _ rule: String, _ times: [String]) throws {
            let medicine = try add(person, "MedicineDefined", #"{"name":"\#(name)"}"#)
            let at = times.map { #"{"at":"\#($0)"}"# }.joined(separator: ",")
            _ = try add(person, "RegimenStarted", #"{"medicine":"\#(medicine)","dose":{"amount":"\#(amount)","unit":"\#(unit)"},"schedule":{"rule":\#(rule),"times":[\#(at)],"zone":"\#(zone)","follow":"zone"},"start":"2026-01-01"}"#)
        }
        let ann = try health.addPerson(name: "Ann Example"), tom = try health.addPerson(name: "Tom Example")
        _ = try health.attach(person: ann, name: "Lab report.pdf", mediaType: "application/pdf", data: report(), about: nil)
        try plan(ann, "Losartan", "50", "mg", #"{"kind":"daily"}"#, ["00:05", "23:55"])
        try plan(ann, "Ibuprofen", "400", "mg", #"{"kind":"as_needed","max_per_day":"3"}"#, [])
        try plan(tom, "Vitamin D", "1000", "[iU]", #"{"kind":"daily"}"#, ["12:00"])
        _ = try add(ann, "AllergyRecorded", #"{"substance":"Penicillin","kind":"allergy","reaction":"Rash"}"#)
        _ = try add(ann, "SymptomObserved", #"{"name":"Headache","severity":"4","scale_max":"10"}"#)
        _ = try add(ann, "DiagnosisRecorded", #"{"name":"High blood pressure","status":"confirmed"}"#)
        _ = try add(ann, "MeasurementRecorded", #"{"kind":"Blood pressure","values":[{"name":"systolic","value":"128","unit":"mm[Hg]"},{"name":"diastolic","value":"82","unit":"mm[Hg]"}]}"#)
        let visit = try add(ann, "VisitResultRecorded", #"{"summary":"Yearly check","clinician":{"name":"Dr. Sample"}}"#)
        _ = try add(ann, "TestResultRecorded", #"{"name":"Blood count","taken":"2026-11-03","results":[{"name":"Hb","value":"13.9","unit":"g/dL","reference":"12.0-16.0"}]}"#, refs: [visit])
        _ = try add(ann, "AppointmentPlanned", #"{"starts":"2027-05-03T10:00","purpose":"Follow-up"}"#)
        _ = try add(ann, "ContactRecorded", #"{"name":"Tom Example","role":"emergency","phone":"000 000"}"#)
        _ = try add(ann, "PrivateRecordAdded", #"{"title":"Diary","text":"Only for me"}"#)
    }
}
