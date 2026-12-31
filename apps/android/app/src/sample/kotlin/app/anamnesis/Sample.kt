package app.anamnesis

import java.time.ZoneId
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import uniffi.hl_mobile.Conversation
import uniffi.hl_mobile.Health

/** A chat whose answers are written down here. Nothing leaves the phone. */
fun writtenChat(health: Health, person: String, document: Boolean = false): Conversation {
    fun quoted(text: String) = Json.encodeToString(text)
    fun says(text: String) = """{"choices":[{"finish_reason":"stop","message":{"content":${quoted(text)}}}]}"""
    if (document) {
        val test = quoted("""{"person":"$person","type":"TestResultRecorded","data":{"name":"Example test","taken":"2026-11-03","results":[{"name":"Potassium","value":"4.4","unit":"mmol/L","reference":"3.5 - 5.1"}]}}""")
        return health.rehearseChat(person, listOf(
            """{"choices":[{"finish_reason":"tool_calls","message":{"content":null,"tool_calls":[{"id":"1","function":{"name":"log_record","arguments":$test}}]}}]}""",
            says("This is an example with a written answer, not one from your document. In the real app, the entries come from its text."),
        ))
    }
    val entry = quoted("""{"person":"$person","name":"Headache","severity":"6","scale_max":"10","note":"Since this morning"}""")
    return health.rehearseChat(person, listOf(
        """{"choices":[{"finish_reason":"tool_calls","message":{"content":null,"tool_calls":[{"id":"1","function":{"name":"log_symptom","arguments":$entry}}]}}]}""",
        says("I prepared an entry for the headache. Please check the card, and save it if it is right."),
    ) + List(20) { says("This is an example with written answers. In the real app, your question is answered here.") })
}

/** Invented people in the real core. In the demo and in the tests, never in the real app. */
object Sample {
    fun write(health: Health) {
        val zone = ZoneId.systemDefault().id
        fun add(person: String, kind: String, data: String, refs: List<String> = emptyList()) =
            Json.parseToJsonElement(health.add(person, kind, data, null, refs)).jsonObject.getValue("record").jsonObject.getValue("id").jsonPrimitive.content
        fun plan(person: String, name: String, amount: String, unit: String, rule: String, vararg times: String) {
            val medicine = add(person, "MedicineDefined", """{"name":"$name"}""")
            val at = times.joinToString(",") { """{"at":"$it"}""" }
            add(person, "RegimenStarted", """{"medicine":"$medicine","dose":{"amount":"$amount","unit":"$unit"},"schedule":{"rule":$rule,"times":[$at],"zone":"$zone","follow":"zone"},"start":"2026-01-01"}""")
        }
        val ann = health.addPerson("Ann Example")
        val tom = health.addPerson("Tom Example")
        plan(ann, "Losartan", "50", "mg", """{"kind":"daily"}""", "00:05", "23:55")
        plan(ann, "Ibuprofen", "400", "mg", """{"kind":"as_needed","max_per_day":"3"}""")
        plan(tom, "Vitamin D", "1000", "[iU]", """{"kind":"daily"}""", "12:00")
        add(ann, "AllergyRecorded", """{"substance":"Penicillin","kind":"allergy","reaction":"Rash"}""")
        add(ann, "SymptomObserved", """{"name":"Headache","severity":"4","scale_max":"10"}""")
        add(ann, "DiagnosisRecorded", """{"name":"High blood pressure","status":"confirmed"}""")
        add(ann, "MeasurementRecorded", """{"kind":"Blood pressure","values":[{"name":"systolic","value":"128","unit":"mm[Hg]"},{"name":"diastolic","value":"82","unit":"mm[Hg]"}]}""")
        val visit = add(ann, "VisitResultRecorded", """{"summary":"Yearly check","clinician":{"name":"Dr. Sample"}}""")
        add(ann, "TestResultRecorded", """{"name":"Blood count","taken":"2026-11-03","results":[{"name":"Hb","value":"13.9","unit":"g/dL","reference":"12.0-16.0"}]}""", listOf(visit))
        add(ann, "AppointmentPlanned", """{"starts":"2027-05-03T10:00","purpose":"Follow-up"}""")
        add(ann, "ContactRecorded", """{"name":"Tom Example","role":"emergency","phone":"000 000"}""")
        add(ann, "PrivateRecordAdded", """{"title":"Diary","text":"Only for me"}""")
    }
}
