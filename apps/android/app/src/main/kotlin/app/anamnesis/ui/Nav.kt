package app.anamnesis.ui

import androidx.compose.runtime.Composable
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.navigation.NavDestination.Companion.hasRoute
import androidx.navigation.NavGraph.Companion.findStartDestination
import androidx.navigation.NavGraphBuilder
import androidx.navigation.NavHostController
import androidx.navigation.compose.composable
import androidx.navigation.toRoute
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.PersonOff
import app.anamnesis.data.Person
import app.anamnesis.system.Outside
import app.anamnesis.system.TextReader
import kotlinx.serialization.Serializable

/** Reminders and the emergency card, for what they may do. */
val LocalOutside = staticCompositionLocalOf<Outside> { error("no reminders") }
/** How the text of a scan is read. The tests have another one. */
val LocalTextReader = staticCompositionLocalOf<TextReader?> { null }
val LocalNav = staticCompositionLocalOf<Nav> { error("no navigation") }

/** Every place in the app. Android keeps these outside the app, so they hold only random IDs and types, never health data. */
sealed interface Route {
    /** A page on the way from "Add" to "Saved". */
    sealed interface Flow : Route

    @Serializable data object Today : Route
    @Serializable data object People : Route
    @Serializable data object Chats : Route
    @Serializable data object Settings : Route
    /** Whose record, before a chat or a document. */
    @Serializable data class PickPerson(val document: Boolean) : Route
    @Serializable data class Record(val person: String) : Route
    @Serializable data class Entry(val person: String, val record: String) : Route
    @Serializable data class Timeline(val person: String) : Route
    @Serializable data class Medicines(val person: String) : Route
    @Serializable data class Plan(val person: String, val plan: String) : Route
    @Serializable data class Allergies(val person: String) : Route
    @Serializable data class Appointments(val person: String) : Route
    /** Leaving it ends the chat. With the entry of a [document], it begins with the text of that. */
    @Serializable data class Chat(val person: String, val document: String? = null) : Route
    @Serializable data class OldChats(val person: String) : Route
    @Serializable data class Conflicts(val person: String) : Route
    @Serializable data class Sharing(val person: String) : Route
    /** The link itself stays in the model. */
    @Serializable data class ConnectApp(val person: String? = null) : Route
    @Serializable data class Invite(val person: String, val role: String) : Route
    @Serializable data class Export(val person: String) : Route
    /** Without [record], the file is an entry of its own. */
    @Serializable data class Attach(val person: String, val record: String? = null) : Route
    @Serializable data class File(val person: String, val record: String) : Route
    @Serializable data class SlotOf(val person: String, val slot: String, val date: String) : Route
    @Serializable data class Take(val person: String, val medicine: String, val regimen: String? = null) : Flow
    @Serializable data object LogPerson : Flow
    @Serializable data class LogKind(val person: String) : Flow
    @Serializable data class LogDose(val person: String) : Flow
    /** [link] and [linked] name the entry that this one belongs to by its form, such as the plan that ends. [refs] is a visit. */
    @Serializable data class Form(val person: String, val type: String, val link: String? = null, val linked: String? = null, val correcting: String? = null, val refs: List<String> = emptyList()) : Flow
    @Serializable data class Saved(val person: String, val record: String, val refs: List<String> = emptyList()) : Flow
    @Serializable data object Account : Route
    @Serializable data object Devices : Route
    @Serializable data object AddDevice : Route
    @Serializable data object Backup : Route
    @Serializable data object Reminders : Route
    @Serializable data object Card : Route
    @Serializable data object Lock : Route
    @Serializable data object About : Route
    @Serializable data object Create : Route
    @Serializable data object Restore : Route
    @Serializable data object Pair : Route
    @Serializable data object Start : Route
}
private val flow = listOf(Route.Take::class, Route.LogPerson::class, Route.LogKind::class, Route.LogDose::class, Route.Form::class, Route.Saved::class)

class Nav(val controller: NavHostController) {
    fun back() { controller.popBackStack() }
    fun to(route: Route) { controller.navigate(route) { launchSingleTop = true } }
    /** Shows what was saved in place of its form, so Back does not return to a finished form. */
    fun saved(route: Route.Saved) = controller.navigate(route) { popUpTo<Route.Form> { inclusive = true } }
    /** The page takes the place of the question, so Back leads to where the person came from. */
    fun picked(route: Route) = controller.navigate(route) { popUpTo<Route.PickPerson> { inclusive = true } }
    fun attached(route: Route.Entry) = controller.navigate(route) { popUpTo<Route.Attach> { inclusive = true } }
    /** Leaves the pages of an entry, to where the person came from. */
    fun finish() {
        while (controller.currentDestination?.let { here -> flow.any { here.hasRoute(it) } } == true) if (!controller.popBackStack()) return
    }
    fun tab(route: Route) {
        // Other pages wait behind their tab. A chat does not: it ends, with everything that it was allowed to see.
        controller.popBackStack<Route.Chat>(inclusive = true)
        controller.navigate(route) {
            popUpTo(controller.graph.findStartDestination().id) { saveState = true }
            launchSingleTop = true
            restoreState = true
        }
    }
}

inline fun <reified T : Route> NavGraphBuilder.page(crossinline content: @Composable (T) -> Unit) = composable<T> { content(it.toRoute<T>()) }

/** The person as they are now: a role can change while a page is open. */
@Composable
fun WithPerson(id: String, content: @Composable (Person) -> Unit) {
    val person = LocalModel.current.person(id)
    if (person != null) content(person) else Page("Record") { Blank(Icons.Rounded.PersonOff, "This record is no longer on this phone") }
}
