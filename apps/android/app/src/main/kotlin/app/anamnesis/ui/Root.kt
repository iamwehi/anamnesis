package app.anamnesis.ui

import kotlinx.coroutines.flow.MutableStateFlow
import androidx.compose.material3.TextButton
import androidx.compose.material3.AlertDialog
import androidx.compose.ui.platform.LocalContext
import androidx.activity.compose.LocalActivity
import app.anamnesis.MainActivity
import app.anamnesis.AnamnesisApp
import app.anamnesis.ui.screens.ChangesScreen
import app.anamnesis.ui.screens.CheckWordsScreen
import app.anamnesis.ui.screens.endedTitle
import androidx.compose.material.icons.rounded.Warning
import androidx.compose.ui.unit.dp
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import app.anamnesis.ui.screens.PasskeysScreen
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.EventNote
import androidx.compose.material.icons.rounded.FavoriteBorder
import androidx.compose.material.icons.rounded.Lock
import androidx.compose.material.icons.rounded.Medication
import androidx.compose.material.icons.rounded.MonitorHeart
import androidx.compose.material.icons.rounded.Today
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.adaptive.navigationsuite.NavigationSuiteScaffold
import androidx.compose.material3.adaptive.navigationsuite.NavigationSuiteType
import androidx.compose.material3.adaptive.navigationsuite.NavigationSuiteScaffoldDefaults
import androidx.compose.material3.adaptive.currentWindowAdaptiveInfo
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Density
import androidx.lifecycle.compose.LifecycleStartEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.lifecycleScope
import androidx.lifecycle.viewmodel.compose.viewModel
import androidx.navigation.NavBackStackEntry
import androidx.navigation.NavGraphBuilder
import androidx.navigation.compose.NavHost
import androidx.navigation.compose.composable
import androidx.navigation.compose.currentBackStackEntryAsState
import androidx.navigation.compose.rememberNavController
import app.anamnesis.R
import app.anamnesis.data.HealthRepository
import app.anamnesis.security.LocalAppLock
import app.anamnesis.ui.kit.Blank
import app.anamnesis.ui.screens.*
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch
import uniffi.anamnesis_core.RecordKind
import uniffi.anamnesis_core.RegimenChange
import uniffi.anamnesis_ffi.SessionState

@Composable
fun Root() = Surface(Modifier.fillMaxSize(), color = MaterialTheme.colorScheme.background) {
    val lock = LocalAppLock.current
    if (lock != null) {
        val locked by lock.state.locked.collectAsStateWithLifecycle()
        LifecycleStartEffect(lock) {
            lock.state.returned()
            onStopOrDispose {}
        }
        if (locked) {
            LaunchedEffect(lock) { if (lock.ask(R.string.unlock_app)) lock.state.opened() }
            return@Surface LockedApp()
        }
    }
    val backend = LocalBackend.current
    val app = (LocalContext.current.applicationContext as? AnamnesisApp)?.takeIf { LocalActivity.current is MainActivity }
    val onboarding = viewModel { OnboardingModel(backend) }
    val state by onboarding.state.collectAsStateWithLifecycle()
    val revision by backend.repository.revision.collectAsStateWithLifecycle()
    // Also notices a sign-out or a session ended from elsewhere.
    LaunchedEffect(revision) {
        val session = try { backend.repository.state() } catch (e: CancellationException) { throw e } catch (_: Exception) { null }
        // Clears what was put outside the app at once, not only when the app is next in step.
        if (session == SessionState.NO_ACCOUNT) app?.run { scope.launch { keepUp() } }
        if (session != null || state.step == null) onboarding.sessionIs(session)
    }
    when {
        state.finished -> {
            val door = remember(state.session) { AccountDoor(state.session, onboarding::open, onboarding::stolen, onboarding::move, onboarding::reconnect) }
            val asked by (app?.asked ?: remember { MutableStateFlow(null) }).collectAsStateWithLifecycle()
            CompositionLocalProvider(LocalAccount provides door) {
                Main(backend.repository, goTo = state.goTo ?: asked, onWent = { onboarding.went(); app?.asked?.value = null })
            }
            val outside = app?.widgets?.shown?.collectAsStateWithLifecycle()?.value
            if (outside?.problem == true) AlertDialog(
                { app.widgets.problem(false) },
                confirmButton = { TextButton({ app.widgets.problem(false) }) { Text(stringResource(R.string.ok)) } },
                title = { Text(stringResource(R.string.not_logged_title)) }, text = { Text(stringResource(R.string.not_logged_text)) },
            )
        }
        state.step == null -> Box(Modifier.fillMaxSize(), Alignment.Center) { CircularProgressIndicator() }
        else -> Onboarding(onboarding)
    }
}

@Composable
private fun LockedApp() {
    val lock = LocalAppLock.current
    val scope = rememberCoroutineScope()
    Box(Modifier.fillMaxSize(), Alignment.Center) {
        Blank(Icons.Rounded.Lock, stringResource(R.string.app_locked), action = stringResource(R.string.unlock)) {
            scope.launch { if (lock?.ask(R.string.unlock_app) == true) lock.state.opened() }
        }
    }
}

private enum class Tab(val route: String, val label: Int, val icon: ImageVector) {
    TODAY("today", R.string.tab_today, Icons.Rounded.Today),
    MEDICINES("medicines", R.string.tab_medicines, Icons.Rounded.Medication),
    SYMPTOMS("symptoms", R.string.tab_symptoms, Icons.Rounded.MonitorHeart),
    CARE("care", R.string.tab_care, Icons.Rounded.EventNote),
    HEALTH("health", R.string.tab_health, Icons.Rounded.FavoriteBorder),
}

@Composable
fun Main(repo: HealthRepository, start: String = "today", goTo: String? = null, onWent: () -> Unit = {}) {
    val controller = rememberNavController()
    val nav = remember(controller) { Nav(controller) }
    val entry by controller.currentBackStackEntryAsState()
    val route = entry?.destination?.route
    val onTab = route == null || Tab.entries.any { it.route == route }
    // Fetches what other devices sent while the app was away. Problems show up in the sync status.
    LifecycleStartEffect(repo) {
        val job = lifecycleScope.launch { try { repo.sync() } catch (e: CancellationException) { throw e } catch (_: Exception) {} }
        onStopOrDispose { job.cancel() }
    }
    CompositionLocalProvider(LocalNav provides nav) {
        NavigationSuiteScaffold(
            navigationSuiteItems = {
                Tab.entries.forEach { tab ->
                    item(route == tab.route, { nav.tab(tab.route) }, { Icon(tab.icon, null) }, label = { TabLabel(stringResource(tab.label)) })
                }
            },
            layoutType = if (onTab) NavigationSuiteScaffoldDefaults.calculateFromAdaptiveInfo(currentWindowAdaptiveInfo()) else NavigationSuiteType.None,
        ) {
            Column {
                val door = LocalAccount.current
                val banner = onTab && door.session != SessionState.READY
                if (banner) AccountBanner(door)
                Box(if (banner) Modifier.weight(1f).consumeWindowInsets(WindowInsets.statusBars) else Modifier.weight(1f)) { NavHost(controller, start) { pages() } }
            }
            LaunchedEffect(goTo) { goTo?.let { nav.to(it); onWent() } }
        }
    }
}

/** Stays above the main pages while the server no longer lets this device in. The records stay usable. */
@Composable
private fun AccountBanner(door: AccountDoor) = Surface(onClick = door.open, color = MaterialTheme.colorScheme.errorContainer) {
    Row(Modifier.fillMaxWidth().statusBarsPadding().padding(16.dp, 12.dp), Arrangement.spacedBy(12.dp), Alignment.CenterVertically) {
        Icon(Icons.Rounded.Warning, null)
        Text(stringResource(endedTitle(door.session)), Modifier.weight(1f), style = MaterialTheme.typography.titleSmall)
        Text(stringResource(R.string.details), style = MaterialTheme.typography.labelLarge)
    }
}

/** Five labels share the width of a phone, so past a point they stop growing instead of breaking inside words. */
@Composable
private fun TabLabel(text: String) {
    val density = LocalDensity.current
    CompositionLocalProvider(LocalDensity provides Density(density.density, density.fontScale.coerceAtMost(1.1f))) {
        Text(text, maxLines = 1, softWrap = false, overflow = TextOverflow.Ellipsis)
    }
}

private fun NavBackStackEntry.text(name: String): String? = arguments?.getString(name)

private fun NavGraphBuilder.pages() {
    composable("today") { TodayScreen() }
    composable("medicines") { MedicinesScreen() }
    composable("symptoms") { SymptomsScreen() }
    composable("care") { CareScreen() }
    composable("health") { HealthScreen() }
    composable("record/{id}") { RecordDetailScreen(it.text("id")!!) }
    composable("new/{kind}?about={about}") { RecordFormScreen(RecordKind.valueOf(it.text("kind")!!), null, it.text("about")) }
    composable("edit/{id}") { RecordFormScreen(null, it.text("id"), null) }
    composable("course/{id}") { CourseScreen(it.text("id")!!) }
    composable("add-medicine") { AddMedicineScreen() }
    composable("change-medicine/{id}?change={change}") { ChangeMedicineScreen(it.text("id")!!, it.text("change")?.let(RegimenChange::valueOf)) }
    composable("symptom/{id}") { SymptomScreen(it.text("id")!!) }
    composable("section/{kind}") { SectionScreen(RecordKind.valueOf(it.text("kind")!!)) }
    composable("documents") { DocumentsScreen() }
    composable("add-document") { AddDocumentScreen() }
    composable("document/{id}") { DocumentScreen(it.text("id")!!) }
    composable("review?document={document}") { ReviewScreen(it.text("document")) }
    composable("ask") { AskScreen() }
    composable("prepare?appointment={appointment}") { PrepareScreen(it.text("appointment")) }
    composable("search") { SearchScreen() }
    composable("summary") { SummaryScreen() }
    composable("conflicts") { ConflictsScreen() }
    composable("sync") { SyncScreen() }
    composable("check-words") { CheckWordsScreen() }
    composable("calendar-changes") { CalendarChangesScreen() }
    composable("changes") { ChangesScreen() }
    composable("passkeys") { PasskeysScreen() }
    composable("access") { AccessScreen() }
    composable("approve") { ApproveScreen() }
    composable("settings") { SettingsScreen() }
    composable("delete-account") { DeleteAccountScreen() }
}
