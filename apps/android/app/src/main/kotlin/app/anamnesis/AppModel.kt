package app.anamnesis

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import app.anamnesis.data.AlertText
import app.anamnesis.data.AppSettings
import app.anamnesis.data.Broken
import app.anamnesis.data.CardChoice
import app.anamnesis.data.CardLines
import app.anamnesis.data.EmergencyCard
import app.anamnesis.data.FormBook
import app.anamnesis.data.People
import app.anamnesis.data.Person
import app.anamnesis.data.Phone
import app.anamnesis.data.Problem
import app.anamnesis.data.ReminderPlan
import app.anamnesis.data.Status
import app.anamnesis.data.read
import app.anamnesis.system.Outside
import java.time.ZoneId
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.async
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import uniffi.hl_mobile.Health
import uniffi.hl_mobile.Place
import uniffi.hl_mobile.Restored
import uniffi.hl_mobile.forms

/**
 * The open record and what the screens share. Every write names its person; there is no "current" one.
 * The state is changed on the main thread only, and every call into the core is made away from it.
 */
class AppModel(val phone: Phone, val settings: AppSettings, private val outside: Outside, val scope: CoroutineScope, private val worker: CoroutineDispatcher = Dispatchers.IO) {
    sealed interface Phase {
        data object Starting : Phase
        data object Welcome : Phase
        data object Ready : Phase
        data class Failed(val problem: Problem) : Phase
    }

    var phase by mutableStateOf<Phase>(Phase.Starting); private set
    var problem by mutableStateOf<Problem?>(null)
    /** `anamnesis://connect/…`: another app asks to be connected. */
    var appLink by mutableStateOf<String?>(null)
    /** Grows with every change. Screens load again. */
    var revision by mutableIntStateOf(0); private set
    var people by mutableStateOf<List<Person>>(emptyList()); private set
    var broken by mutableStateOf<List<Broken>>(emptyList()); private set
    var account by mutableStateOf(""); private set
    /** Names for accounts and devices, which only this phone knows. */
    var names by mutableStateOf<Map<String, String>>(emptyMap()); private set
    var status by mutableStateOf<Status?>(null); private set
    /** Why the last sync did not work. Null after one that did. */
    var syncProblem by mutableStateOf<Problem?>(null); private set
    var book by mutableStateOf(FormBook()); private set

    /** The alarms could not be set, so this phone may stay quiet. */
    var remindersFail by mutableStateOf(false); private set

    private var health: Health? = null
    private val opening = Mutex()
    private val refreshing = Mutex()
    private val syncing = Mutex()
    private val updatingCard = Mutex()
    private var again = false

    fun name(key: String) = names[key] ?: "Account ${key.take(8)}"
    fun person(id: String) = people.firstOrNull { it.id == id }
    val writable get() = people.filter { it.canWrite }

    /** Goes on although whoever asked is gone: a page that was closed must not leave half of it undone. */
    private suspend fun <T> finish(work: suspend () -> T): T = scope.async { work() }.await()

    /** Opens the record if there is one. The screens, the reminders and the daily sync all begin here. */
    suspend fun start() = finish { opening.withLock {
        // On the welcome pages somebody may be in the middle of a sign-in. It opens the record itself.
        if (health != null || phase == Phase.Welcome) return@withLock
        phase = Phase.Starting
        try {
            val (forms, found) = withContext(worker) { read<FormBook>(forms()) to phone.place().let { if (it.hasRecord()) it.open() else null } }
            book = forms
            if (found == null) phase = Phase.Welcome else use(found)
        } catch (e: Exception) {
            phase = Phase.Failed(Problem.of(e) ?: throw e)
        }
    } }

    private suspend fun use(new: Health) {
        health = new
        refresh()
        phase = Phase.Ready
        sync()
    }

    /** For the welcome screens: a call that ends with an open record. */
    suspend fun begin(work: (Place) -> Health?): Boolean = finish { opening.withLock {
        val found = withContext(worker) { work(phone.emptyPlace()) }
        if (found != null) use(found)
        found != null
    } }
    /** What went wrong on the way is said, and the records are here all the same. */
    suspend fun restore(open: (Place) -> Restored) {
        var words = emptyList<String>()
        begin { place ->
            val done = open(place)
            words = listOfNotNull("Part of the backup is damaged. Everything before the damage was restored. Keep the backup file.".takeIf { done.damaged }, done.problem?.let { "This phone could not connect to the server: $it. The records are here. To try again, clear this phone and restore once more." })
            done.health
        }
        if (words.isNotEmpty()) problem = Problem("Restored, but not completely", words.joinToString("\n\n"))
    }
    suspend fun <T> atPlace(work: (Place) -> T): T = withContext(worker) { work(phone.place()) }

    suspend fun <T> load(work: (Health) -> T): T {
        val health = health ?: throw CancellationException()
        return withContext(worker) { work(health) }
    }
    suspend inline fun <reified T> get(crossinline work: (Health) -> String): T = load { read<T>(work(it)) }

    /** For what a page loads beside its content. A failure is shown, and nothing breaks. */
    suspend fun <T> orShow(work: suspend AppModel.() -> T): T? = try { work() } catch (e: CancellationException) { throw e } catch (e: Exception) { problem = Problem.of(e); null }

    /** Anything that changes the record. The reminders, the card and the server follow. */
    suspend fun <T> write(work: (Health) -> T): T = finish {
        val result = load(work)
        refresh()
        sync()
        result
    }

    /** Shows what is in the record now, and brings the reminders and the card in step. */
    suspend fun refresh() = refreshing.withLock {
        var known = true
        try {
            val all = get<People> { it.people() }
            people = all.people; broken = all.broken; account = all.account; names = all.names
            status = get<Status> { it.status() }
        } catch (e: Exception) {
            problem = Problem.of(e) ?: throw e
            known = false
        }
        revision++
        remindersFail = try {
            outside.remind(get<ReminderPlan> { it.reminders(LIMIT) }, settings.namesMedicines)
            false
        } catch (e: CancellationException) { throw e } catch (_: Exception) { true }
        if (known) updateCard()
    }
    private suspend fun quietly(work: suspend () -> Unit) = try { work() } catch (e: CancellationException) { throw e } catch (_: Exception) {}

    /** After the clock or its zone changed, when the app comes to the front, and some times a day. False: try again. */
    suspend fun keepUp(): Boolean = withContext(scope.coroutineContext.minusKey(Job)) {
        start()
        val open = health ?: return@withContext phase == Phase.Welcome
        quietly { withContext(worker) { open.setZone(ZoneId.systemDefault().id) } }
        refresh()
        syncNow()
        !remindersFail
    }

    fun sync() { scope.launch { syncNow() } }
    suspend fun syncNow() {
        if (health == null || status?.server == null) return
        again = true
        syncing.withLock {
            while (again) {
                again = false
                syncProblem = try { load { it.sync() }; tellPush(); null } catch (e: Exception) { Problem.of(e) ?: throw e }
                refresh()
            }
        }
    }
    suspend fun connect() {
        write { it.connect(phone.server.trimEnd('/')) }
        syncNow()
    }

    /** Where our server sends alerts for this phone. Told once for each start, and when it changes. */
    var pushToken: String? = null
        set(new) { field = new; told = false; sync() }
    private var told = false
    private suspend fun tellPush() {
        val token = pushToken ?: return
        if (told) return
        quietly { load { it.setPush("fcm", token) }; told = true }
    }
    /** What a push is about. Null: the neutral text stays. */
    suspend fun find(timer: String): AlertText? {
        start()
        return try { load { it.alertText(timer) }?.let { read<AlertText>(it) } } catch (e: CancellationException) { throw e } catch (_: Exception) { null }
    }

    var card by mutableStateOf(outside.cards.choice); private set
    suspend fun chooseCard(new: CardChoice?) {
        outside.cards.choice = new
        card = new
        updateCard()
    }
    /** Texts change with the record. A line that is gone from it leaves the card too. */
    private suspend fun updateCard() = updatingCard.withLock {
        // One after the other: an older answer must never bring back a line that was removed.
        val choice = card
        if (choice == null || choice.lines.isEmpty()) return@withLock outside.show(null, false)
        if (health == null) return@withLock
        if (person(choice.person) == null) {
            // A record that cannot be opened for a while is not one that is gone.
            if (broken.any { choice.person.startsWith(it.id) }) return@withLock
            outside.cards.choice = null
            card = null
            return@withLock outside.show(null, false)
        }
        quietly {
            val now = get<CardLines> { it.card(choice.person) }
            if (health == null || card != choice) return@quietly
            val lines = now.lines.filter { it.id in choice.lines }.map { EmergencyCard.Line(it.section, it.text) }
            outside.show(EmergencyCard(now.name.takeIf { choice.showsName }, lines), choice.onLockScreen)
        }
    }

    /** First on the server. If that fails, everything stays here too. */
    suspend fun deleteAccount() = finish { load { it.deleteAccount() }; erase() }

    /** Takes everything off this phone. */
    suspend fun erase() = finish { opening.withLock { refreshing.withLock {
        // First what everybody can see. If the rest fails, the page says so and can try again.
        health = null
        card = null
        told = false
        outside.forget()
        people = emptyList(); broken = emptyList(); account = ""; names = emptyMap(); status = null; syncProblem = null
        phase = try {
            withContext(worker) { phone.erase() }
            settings.forget()
            Phase.Welcome
        } catch (e: Exception) { Phase.Failed(Problem.of(e) ?: throw e) }
    } } }

    companion object {
        /** iOS allows 64 waiting notifications; the same number keeps both apps alike. */
        const val LIMIT = 60u
    }
}
