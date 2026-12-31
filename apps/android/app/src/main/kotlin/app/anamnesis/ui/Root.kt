package app.anamnesis.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.text.TextAutoSize
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.Chat
import androidx.compose.material.icons.rounded.ErrorOutline
import androidx.compose.material.icons.rounded.Lock
import androidx.compose.material.icons.rounded.People
import androidx.compose.material.icons.rounded.Settings
import androidx.compose.material.icons.rounded.TaskAlt
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.adaptive.currentWindowAdaptiveInfo
import androidx.compose.material3.adaptive.navigationsuite.NavigationSuiteScaffold
import androidx.compose.material3.adaptive.navigationsuite.NavigationSuiteScaffoldDefaults
import androidx.compose.material3.adaptive.navigationsuite.NavigationSuiteType
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.activity.compose.BackHandler
import androidx.activity.compose.LocalActivity
import androidx.compose.foundation.focusGroup
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.focusProperties
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.LifecycleResumeEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.navigation.NavDestination.Companion.hasRoute
import androidx.navigation.compose.NavHost
import androidx.navigation.compose.currentBackStackEntryAsState
import androidx.navigation.compose.rememberNavController
import app.anamnesis.AppModel
import app.anamnesis.system.LocalAppLock

@Composable
fun Root() {
    val model = LocalModel.current
    val lock = LocalAppLock.current
    val isLocked = lock?.state?.locked?.collectAsStateWithLifecycle()?.value == true && lock.available()
    val focus = LocalFocusManager.current
    LifecycleResumeEffect(Unit) { lock?.state?.returned(); onPauseOrDispose {} }
    LaunchedEffect(isLocked) { if (isLocked) { focus.clearFocus(); if (lock.ask("Open your records")) lock.state.opened() } }
    CompositionLocalProvider(LocalLocked provides isLocked) {
        Box {
            // What is behind the lock stays as it is, so that a form that was begun is not lost.
            Box(if (isLocked) Modifier.clearAndSetSemantics {}.focusProperties { onEnter = { cancelFocusChange() } }.focusGroup() else Modifier) {
                when (val phase = model.phase) {
                    AppModel.Phase.Starting -> Surface(Modifier.fillMaxSize()) { Box(Modifier.fillMaxSize(), Alignment.Center) { CircularProgressIndicator() } }
                    is AppModel.Phase.Failed -> Surface(Modifier.fillMaxSize()) {
                        Column(Modifier.fillMaxSize().padding(24.dp), Arrangement.spacedBy(16.dp, Alignment.CenterVertically)) {
                            Blank(Icons.Rounded.ErrorOutline, "${phase.problem.title}. ${phase.problem.text}")
                            MainButton("Try again") { model.start() }
                            EraseButton()
                        }
                    }
                    AppModel.Phase.Welcome -> Welcome()
                    AppModel.Phase.Ready -> Main()
                }
                ProblemDialog(model.problem) { model.problem = null }
            }
            // Composed last, so it comes before the pages behind, which would lose what was typed.
            val activity = LocalActivity.current
            if (isLocked) BackHandler { activity?.moveTaskToBack(true) }
            if (isLocked) Surface(Modifier.fillMaxSize()) {
                Column(Modifier.fillMaxSize().padding(32.dp), Arrangement.spacedBy(24.dp, Alignment.CenterVertically), Alignment.CenterHorizontally) {
                    Icon(Icons.Rounded.Lock, null)
                    MainButton("Unlock") { if (lock.ask("Open your records")) lock.state.opened() }
                }
            }
        }
    }
}

/** On one line: with large text four names do not fit beside each other, so a long one gets smaller. */
@Composable
private fun TabName(name: String) = Text(name, maxLines = 1, autoSize = TextAutoSize.StepBased(8.sp, MaterialTheme.typography.labelMedium.fontSize, 0.5.sp))

@Composable
private fun Main() {
    val controller = rememberNavController()
    val nav = remember(controller) { Nav(controller) }
    val here by controller.currentBackStackEntryAsState()
    val inFlow = here?.destination?.let { it.hasRoute<Route.Form>() || it.hasRoute<Route.LogPerson>() || it.hasRoute<Route.LogKind>() || it.hasRoute<Route.Saved>() || it.hasRoute<Route.Take>() || it.hasRoute<Route.LogDose>() } == true
    var tab by remember { mutableStateOf<Route>(Route.Today) }
    val model = LocalModel.current
    // Not over a form or a chat: what was typed there would be lost. The question comes when the person is done.
    val waits = here == null || inFlow || here?.destination?.let { it.hasRoute<Route.Chat>() || it.hasRoute<Route.ConnectApp>() } == true
    LaunchedEffect(model.appLink, waits) { if (model.appLink != null && !waits) nav.to(Route.ConnectApp()) }
    val pages = @Composable {
        NavHost(controller, Route.Today) {
            page<Route.Today> { TodayPage() }
            page<Route.People> { PeoplePage() }
            page<Route.Chats> { ChatsPage() }
            page<Route.Settings> { SettingsPage() }
            page<Route.PickPerson> { PickPersonPage(it.document) }
            page<Route.Record> { r -> WithPerson(r.person) { PersonPage(it) } }
            page<Route.Entry> { r -> WithPerson(r.person) { EntryPage(it, r.record) } }
            page<Route.Timeline> { r -> WithPerson(r.person) { TimelinePage(it) } }
            page<Route.Medicines> { r -> WithPerson(r.person) { MedicinesPage(it) } }
            page<Route.Plan> { r -> WithPerson(r.person) { PlanPage(it, r.plan) } }
            page<Route.Allergies> { r -> WithPerson(r.person) { AllergiesPage(it) } }
            page<Route.Appointments> { r -> WithPerson(r.person) { AppointmentsPage(it) } }
            page<Route.Chat> { r -> WithPerson(r.person) { ChatPage(it, r.document) } }
            page<Route.OldChats> { r -> WithPerson(r.person) { OldChatsPage(it) } }
            page<Route.Conflicts> { r -> WithPerson(r.person) { ConflictsPage(it) } }
            page<Route.Sharing> { r -> WithPerson(r.person) { SharingPage(it) } }
            page<Route.ConnectApp> { ConnectAppPage(it.person) }
            page<Route.Invite> { r -> WithPerson(r.person) { InvitePage(it, r.role) } }
            page<Route.Export> { r -> WithPerson(r.person) { ExportPage(it) } }
            page<Route.Attach> { r -> WithPerson(r.person) { AttachPage(it, r.record) } }
            page<Route.File> { r -> WithPerson(r.person) { FilePage(it, r.record) } }
            page<Route.SlotOf> { r -> WithPerson(r.person) { SlotPage(it, r.slot, r.date) } }
            page<Route.Take> { r -> WithPerson(r.person) { TakePage(it, r.medicine, r.regimen) } }
            page<Route.LogPerson> { LogPersonPage() }
            page<Route.LogKind> { r -> WithPerson(r.person) { LogKindPage(it) } }
            page<Route.LogDose> { r -> WithPerson(r.person) { LogDosePage(it) } }
            page<Route.Form> { r -> WithPerson(r.person) { FormPage(it, r) } }
            page<Route.Saved> { r -> WithPerson(r.person) { SavedPage(it, r) } }
            page<Route.Account> { AccountPage() }
            page<Route.Devices> { DevicesPage() }
            page<Route.AddDevice> { AddDevicePage() }
            page<Route.Backup> { BackupPage() }
            page<Route.Reminders> { RemindersPage() }
            page<Route.Card> { CardPage() }
            page<Route.Lock> { LockPage() }
            page<Route.About> { AboutPage() }
        }
    }
    CompositionLocalProvider(LocalNav provides nav) {
        // While something is being entered, a tap on another tab would throw it away.
        NavigationSuiteScaffold(navigationSuiteItems = {
            for ((route, name, icon) in listOf(Triple(Route.Today, "Today", Icons.Rounded.TaskAlt), Triple(Route.People, "People", Icons.Rounded.People), Triple(Route.Chats, "Chats", Icons.AutoMirrored.Rounded.Chat), Triple(Route.Settings, "Settings", Icons.Rounded.Settings))) {
                item(tab == route, { if (tab == route) controller.popBackStack(route, false) else { tab = route; nav.tab(route) } }, { Icon(icon, null) }, label = { TabName(name) })
            }
        }, layoutType = if (inFlow) NavigationSuiteType.None else NavigationSuiteScaffoldDefaults.navigationSuiteType(currentWindowAdaptiveInfo())) { pages() }
    }
    // Back can also change the tab.
    LaunchedEffect(here) {
        val at = here?.destination ?: return@LaunchedEffect
        listOf(Route.Today, Route.People, Route.Chats, Route.Settings).firstOrNull { at.hasRoute(it::class) }?.let { tab = it }
    }
}
