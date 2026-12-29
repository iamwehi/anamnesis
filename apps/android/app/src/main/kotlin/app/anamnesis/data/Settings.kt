package app.anamnesis.data

import android.content.Context
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.core.content.edit
import java.io.File
import java.security.MessageDigest
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.serialization.Serializable

/** Choices kept on this phone. Nothing from the record goes in here: these are plain preferences. */
class AppSettings(context: Context) {
    private val stored = context.getSharedPreferences("settings", Context.MODE_PRIVATE)
    private val _appLock = MutableStateFlow(stored.getBoolean("appLock", true))
    /** On until the user turns it off. */
    val appLock: StateFlow<Boolean> = _appLock
    fun setAppLock(on: Boolean) { stored.edit { putBoolean("appLock", on) }; _appLock.value = on }

    private var _names by mutableStateOf(stored.getBoolean("namesMedicines", false))
    /** Reminders name the medicines. Off until the user turns it on: the lock screen shows them to everyone. */
    var namesMedicines: Boolean
        get() = _names
        set(on) { stored.edit { putBoolean("namesMedicines", on) }; _names = on }

    private var _chat by mutableStateOf(stored.getBoolean("chat", false))
    /** The user has read where the chat sends its questions, and wants it. */
    var chat: Boolean
        get() = _chat
        set(on) { stored.edit { putBoolean("chat", on) }; _chat = on }

    /** Reminders that were shown, so that none comes twice. Only hashes: the IDs would say when doses are due. */
    fun wasShown(id: String) = hash(id) in shown()
    fun markShown(id: String) { stored.edit { putString("shown", (shown() - hash(id) + hash(id)).takeLast(200).joinToString(" ")) } }
    private fun shown() = stored.getString("shown", "").orEmpty().split(' ')
    private fun hash(id: String) = MessageDigest.getInstance("SHA-256").digest(id.toByteArray()).take(8).joinToString("") { "%02x".format(it) }

    fun forget() { setAppLock(true); namesMedicines = false; chat = false; stored.edit { remove("shown") } }
}

/** What anyone who holds the phone may read. */
@Serializable data class EmergencyCard(val name: String? = null, val lines: List<Line>) {
    @Serializable data class Line(val section: String, val text: String)
}
/** Whose card, and which lines. The keys name entries of the record and say nothing about them. */
@Serializable data class CardChoice(val person: String, val showsName: Boolean = false, val lines: Set<String> = emptySet(), val onLockScreen: Boolean = false)

/** The card is a readable file: the widget and the lock screen show it without opening the record. */
class CardStore(private val folder: File) {
    private val card get() = File(folder, "card.json")
    private val chosen get() = File(folder, "choice.json")
    private inline fun <reified T> load(file: File): T? = runCatching { if (file.exists()) read<T>(file.readText()) else null }.getOrNull()

    var choice: CardChoice?
        get() = load(chosen)
        set(new) { if (new == null) chosen.delete() else { folder.mkdirs(); chosen.writeText(answers.encodeToString(CardChoice.serializer(), new)) } }
    /** The widget watches this: it can stay alive for a while and would keep the old lines. */
    val now: StateFlow<EmergencyCard?> get() = _now
    private val _now by lazy { MutableStateFlow(load<EmergencyCard>(card)) }
    var shown: EmergencyCard?
        get() = load(card)
        set(new) { _now.value = new; if (new == null) card.delete() else { folder.mkdirs(); card.writeText(answers.encodeToString(EmergencyCard.serializer(), new)) } }
}
