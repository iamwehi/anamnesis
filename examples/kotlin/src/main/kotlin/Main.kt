// The smallest use of the SDK: ask for access, wait for the yes, write one entry, read what is there.
// `run.sh kotlin` builds it with the bindings that UniFFI makes.
import kotlin.system.exitProcess
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put
import uniffi.hl_sdk.App
import uniffi.hl_sdk.Failure
import uniffi.hl_sdk.Person

fun main(words: Array<String>) {
    if (words.size != 3) { System.err.println("first-entry FOLDER SERVER ZONE"); exitProcess(2) }
    val (folder, server, zone) = words
    // A real app keeps its key in the Android Keystore: `App(directory, server, zone, keys)` with a `KeyStore`.
    App.openWithKeyFile(folder, server, zone).use { app ->
        // Show this as a QR code, or open it as a link. The user decides in Anamnesis.
        println(app.link("First entry", listOf("symptoms"), true))
        val person = connected(app)

        // Numbers are text, so that nothing is rounded. FORMAT.md lists the types and their fields.
        if (person.write) {
            val data = buildJsonObject { put("name", "Headache"); put("severity", "4"); put("scale_max", "10") }
            app.add(person.id, "SymptomObserved", data.toString(), null)
            // Tell the user if something waits or is wrong.
            val synced = app.sync()
            println("sent ${synced.sent}, waiting ${synced.waiting}, problems ${synced.problems}")
        }
        app.entries(person.id, listOf("SymptomObserved")).forEach(::println)
    }
}

private fun connected(app: App): Person {
    while (true) {
        try { app.sync() } catch (_: Failure.NotConnected) {} catch (_: Failure.Offline) {}
        val people = app.people()
        // Whoever saw the link can connect a record of their own. Never guess whose it is.
        if (people.size > 1) throw Failure.Refused("more than one person has connected this app")
        people.firstOrNull()?.let { return it }
        Thread.sleep(1000)
    }
}
