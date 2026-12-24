package app.anamnesis.ui

import androidx.compose.runtime.staticCompositionLocalOf
import androidx.navigation.NavController
import androidx.navigation.NavGraph.Companion.findStartDestination
import app.anamnesis.data.id
import app.anamnesis.data.kind
import uniffi.anamnesis_core.Record
import uniffi.anamnesis_core.RecordKind

val LocalNav = staticCompositionLocalOf<Nav> { error("no navigation") }

/** Every place in the app. Routes hold only random ids, never health data. */
class Nav(private val controller: NavController?) {
    fun back() { controller?.popBackStack() }
    /** After noting a symptom: to where the person came from, without the page to pick one. */
    fun afterNoting() { if (controller?.popBackStack("feel", inclusive = true) != true) back() }
    fun to(route: String) { controller?.navigate(route) { launchSingleTop = true } }

    /** Leaves the current page for good, so Back does not return to a finished form. */
    fun replace(route: String) {
        controller?.navigate(route) {
            controller.currentDestination?.route?.let { popUpTo(it) { inclusive = true } }
        }
    }

    /** Shows a new record in place of its form. [all] is what Undo takes back. */
    fun added(record: Record, all: List<Record>) = replace("${if (record.body.kind() == RecordKind.COURSE) "course" else "record"}/${record.id}?added=${all.joinToString(",") { it.id }}")

    fun tab(route: String) {
        controller?.navigate(route) {
            popUpTo(controller.graph.findStartDestination().id) { saveState = true }
            launchSingleTop = true
            restoreState = true
        }
    }

    fun open(record: Record) = open(record.body.kind(), record.id)

    fun open(kind: RecordKind, id: String) = to(
        when (kind) {
            RecordKind.COURSE -> "course/$id"
            RecordKind.SYMPTOM -> "symptom/$id"
            RecordKind.DOCUMENT -> "document/$id"
            else -> "record/$id"
        },
    )

    fun new(kind: RecordKind, about: String? = null) = to("new/${kind.name}" + about?.let { "?about=$it" }.orEmpty())
    fun edit(id: String) = to("edit/$id")
}
