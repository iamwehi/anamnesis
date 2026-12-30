// The smallest use of the SDK: ask for access, wait for the yes, write one entry, read what is there.
// `run.sh swift` builds it with the bindings that UniFFI makes.
import Foundation

func firstEntry(_ words: [String]) throws {
    guard words.count == 3 else { throw Failure.Usage(text: "first-entry FOLDER SERVER ZONE") }
    // A real app keeps its key in the Keychain: `App(directory:server:zone:keys:)` with a `KeyStore`.
    let app = try App.openWithKeyFile(directory: words[0], server: words[1], zone: words[2])

    // Show this as a QR code, or open it as a link. The user decides in Anamnesis.
    print(try app.link(name: "First entry", collections: ["symptoms"], write: true))
    var found: Person?
    while found == nil {
        do { _ = try app.sync() } catch Failure.NotConnected, Failure.Offline {}
        let people = try app.people()
        // Whoever saw the link can connect a record of their own. Never guess whose it is.
        if people.count > 1 { throw Failure.Refused(text: "more than one person has connected this app") }
        found = people.first
        if found == nil { Thread.sleep(forTimeInterval: 1) }
    }
    guard let person = found else { return }

    // Numbers are text, so that nothing is rounded. FORMAT.md lists the types and their fields.
    if person.write {
        let data = try JSONEncoder().encode(["name": "Headache", "severity": "4", "scale_max": "10"])
        _ = try app.add(person: person.id, kind: "SymptomObserved", data: String(decoding: data, as: UTF8.self), at: nil)
        // Tell the user if something waits or is wrong.
        let synced = try app.sync()
        print("sent \(synced.sent), waiting \(synced.waiting), problems \(synced.problems)")
    }
    for entry in try app.entries(person: person.id, types: ["SymptomObserved"]) { print(entry) }
}

setvbuf(stdout, nil, _IOLBF, 0)
do { try firstEntry(Array(CommandLine.arguments.dropFirst())) } catch {
    FileHandle.standardError.write(Data("\(error)\n".utf8))
    exit(1)
}
