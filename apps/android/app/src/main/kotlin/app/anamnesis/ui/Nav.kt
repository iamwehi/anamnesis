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
    fun to(route: String) { controller?.navigate(route) { launchSingleTop = true } }

    /** Leaves the current page for good, so Back does not return to a finished form. */
    fun replace(route: String) {
        controller?.navigate(route) {
            controller.currentDestination?.route?.let { popUpTo(it) { inclusive = true } }
        }
    }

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
