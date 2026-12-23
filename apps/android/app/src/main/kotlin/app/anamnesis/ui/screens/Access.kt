package app.anamnesis.ui.screens

import app.anamnesis.ui.kit.Item
import androidx.compose.material.icons.rounded.History
import androidx.compose.material.icons.rounded.PhonelinkErase
import androidx.compose.runtime.produceState
import uniffi.anamnesis_ffi.AppException
import app.anamnesis.ui.LocalAccount
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.PhoneAndroid
import androidx.compose.material.icons.rounded.SmartToy
import androidx.compose.material.icons.rounded.Warning
import androidx.compose.material3.Button
import app.anamnesis.ui.kit.MainAction
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import app.anamnesis.R
import app.anamnesis.data.HealthRepository
import app.anamnesis.security.LocalAppLock
import app.anamnesis.text.explained
import app.anamnesis.text.label
import app.anamnesis.text.rememberFormat
import app.anamnesis.ui.ActionModel
import app.anamnesis.ui.LocalBackend
import app.anamnesis.ui.LocalNav
import app.anamnesis.ui.ScreenModel
import app.anamnesis.ui.kit.Chips
import app.anamnesis.ui.kit.ColumnPage
import app.anamnesis.ui.kit.Confirm
import app.anamnesis.ui.kit.Grouped
import app.anamnesis.ui.kit.ListPage
import app.anamnesis.ui.kit.MainButton
import app.anamnesis.ui.kit.Notice
import app.anamnesis.ui.kit.QrScanner
import app.anamnesis.ui.kit.SectionTitle
import app.anamnesis.ui.kit.SwitchRow
import app.anamnesis.ui.kit.TextInput
import app.anamnesis.ui.kit.WithCamera
import java.time.Duration
import java.time.Instant
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import uniffi.anamnesis_core.Collection
import uniffi.anamnesis_ffi.AgentGrant
import uniffi.anamnesis_ffi.PairingPreview
import uniffi.anamnesis_ffi.Principal

class AccessModel(repo: HealthRepository) : ScreenModel<List<Principal>>(repo) {
    /** The device just revoked, while its warning is on screen. */
    private val _revokedDevice = MutableStateFlow<String?>(null)
    val revokedDevice: StateFlow<String?> = _revokedDevice

    override suspend fun load() = repo.principals().sortedWith(compareByDescending<Principal> { it.isThisDevice }.thenBy { it.isAgent }.thenBy { it.ended }.thenByDescending { it.issuedAt })

    fun revoke(principal: Principal) = act(done = { if (!principal.isAgent) _revokedDevice.value = principal.name }) { repo.revoke(principal.id) }
}

@Composable
fun AccessScreen() {
    val repo = LocalBackend.current.repository
    val nav = LocalNav.current
    val model = viewModel { AccessModel(repo) }
    val state by model.state.collectAsStateWithLifecycle()
    val revoked by model.revokedDevice.collectAsStateWithLifecycle()
    var asking by remember { mutableStateOf<Principal?>(null) }
    val door = LocalAccount.current
    val removed by produceState(false, state) { value = try { repo.removedDevices().isNotEmpty() } catch (_: AppException) { false } }
    ListPage(
        stringResource(R.string.access), nav::back, state, model,
        floating = { MainAction(stringResource(R.string.approve_new), Icons.Rounded.Add) { nav.to("approve") } },
    ) { principals ->
        revoked?.let { name ->
            item(key = "revoked") { Notice(stringResource(R.string.revoked_device_text), Icons.Rounded.Warning, title = stringResource(R.string.revoked_device_title, name), serious = true, action = stringResource(R.string.stolen), onAction = door.stolen) }
        }
        val (agents, devices) = principals.partition { it.isAgent }
        listOf(R.string.devices to devices, R.string.agents to agents).forEach { (heading, group) ->
            item(key = heading) { SectionTitle(stringResource(heading)) }
            if (group.none { !it.ended }) item(key = "none-$heading") { Grouped(0, 1) { Text(stringResource(R.string.no_agents), Modifier.padding(16.dp)) } }
            group.forEachIndexed { i, principal -> item(key = principal.id) { PrincipalRow(principal, i, group.size) { asking = principal } } }
        }
        item(key = "stolen") { Column(Modifier.padding(top = 22.dp), Arrangement.spacedBy(2.dp)) {
            Item(stringResource(R.string.stolen), 0, if (removed) 2 else 1, stringResource(R.string.stolen_help), icon = Icons.Rounded.PhonelinkErase, onClick = door.stolen)
            if (removed) Item(stringResource(R.string.review_changes), 1, 2, stringResource(R.string.review_changes_help), icon = Icons.Rounded.History) { nav.to("changes") }
        } }
    }
    asking?.let { principal ->
        Confirm(
            stringResource(R.string.revoke_title, principal.name), stringResource(if (principal.isAgent) R.string.revoke_agent_text else R.string.revoke_device_text),
            stringResource(R.string.revoke), onDismiss = { asking = null },
        ) { model.revoke(principal) }
    }
}

@Composable
private fun PrincipalRow(principal: Principal, index: Int, count: Int, onRevoke: () -> Unit) = Grouped(index, count) {
    val format = rememberFormat()
    Row(Modifier.padding(16.dp), Arrangement.spacedBy(16.dp)) {
        Icon(if (principal.isAgent) Icons.Rounded.SmartToy else Icons.Rounded.PhoneAndroid, null, tint = MaterialTheme.colorScheme.primary)
        Column(Modifier.weight(1f), Arrangement.spacedBy(2.dp)) {
            Text(principal.name, style = MaterialTheme.typography.titleMedium)
            if (principal.isThisDevice) Text(stringResource(R.string.this_device), style = MaterialTheme.typography.bodyMedium)
            Text(stringResource(R.string.added_on, format.timestamp(principal.issuedAt)), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
            if (!principal.ended) principal.grants.forEach { grant ->
                Text(
                    stringResource(if (grant.canPropose) R.string.grant_propose else R.string.grant_read, stringResource(grant.collection.label())),
                    style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            if (principal.ended) Text(stringResource(R.string.access_ended), style = MaterialTheme.typography.bodyMedium)
            else if (principal.isAgent) Text(
                principal.expiresAt?.let { stringResource(R.string.expires_on, format.timestamp(it)) } ?: stringResource(R.string.expires_never),
                style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            if (!principal.isThisDevice && !principal.ended) TextButton(onRevoke) { Text(stringResource(R.string.revoke), color = MaterialTheme.colorScheme.error) }
        }
    }
}

/** How long an agent may keep reading. Null is until revoked. */
val EXPIRY_DAYS = listOf(1, 7, 30, 90, null)

class ApproveModel(private val repo: HealthRepository, private val now: () -> Instant = Instant::now) : ActionModel() {
    sealed interface Step {
        data object Find : Step
        class Decide(val preview: PairingPreview) : Step
        class Done(val preview: PairingPreview, val words: String?) : Step
    }

    private val _step = MutableStateFlow<Step>(Step.Find)
    val step: StateFlow<Step> = _step

    fun find(code: String) = act { _step.value = Step.Decide(repo.previewPairing(code.trim())) }
    fun startOver() { _step.value = Step.Find }

    /** Each chosen collection, with whether the agent may suggest changes there. Nothing chosen lets nobody in. */
    fun approve(preview: PairingPreview, collections: Set<Collection>, canPropose: Boolean, days: Int?) = act {
        val grants = if (preview.isAgent) collections.sorted().map { AgentGrant(it, canPropose) } else emptyList()
        require(!preview.isAgent || grants.isNotEmpty())
        val expires = days?.takeIf { preview.isAgent }?.let { now().plus(Duration.ofDays(it.toLong())).toEpochMilli() }
        repo.approvePairing(preview.pairing, grants, expires)
        _step.value = Step.Done(preview, repo.fingerprint())
    }

    fun decline(preview: PairingPreview, done: () -> Unit) = act(done) { repo.declinePairing(preview.pairing) }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun ApproveScreen() {
    val repo = LocalBackend.current.repository
    val nav = LocalNav.current
    val lock = LocalAppLock.current
    val scope = rememberCoroutineScope()
    val model = viewModel { ApproveModel(repo) }
    val step by model.step.collectAsStateWithLifecycle()
    val busy by model.busy.collectAsStateWithLifecycle()
    when (val now = step) {
        ApproveModel.Step.Find -> ColumnPage(stringResource(R.string.approve_new), nav::back, model) {
            var code by rememberSaveable { mutableStateOf("") }
            Text(stringResource(R.string.approve_help), style = MaterialTheme.typography.bodyLarge)
            Box(Modifier.fillMaxWidth().aspectRatio(1f).clip(RoundedCornerShape(24.dp))) {
                Surface(Modifier.matchParentSize(), color = MaterialTheme.colorScheme.surfaceContainer) {
                    WithCamera(R.string.camera_for_qr) { if (!busy) QrScanner(Modifier.matchParentSize(), model::find) }
                }
            }
            TextInput(stringResource(R.string.or_type_code), code, { code = it }, capital = KeyboardCapitalization.Characters)
            MainButton(stringResource(R.string.next_step), busy, code.isNotBlank()) { model.find(code) }
        }
        is ApproveModel.Step.Decide -> ColumnPage(stringResource(if (now.preview.isAgent) R.string.approve_agent_title else R.string.approve_device_title), model::startOver, model) {
            Decide(now.preview, busy, { collections, propose, days ->
                scope.launch { if (lock == null || lock.confirm(R.string.confirm_approve)) model.approve(now.preview, collections, propose, days) }
            }) { model.decline(now.preview, nav::back) }
        }
        is ApproveModel.Step.Done -> ColumnPage(stringResource(if (now.preview.isAgent) R.string.give_words else R.string.compare_words), nav::back, model) {
            Text(stringResource(if (now.preview.isAgent) R.string.compare_agent_help else R.string.compare_device_help, now.preview.name), style = MaterialTheme.typography.bodyLarge)
            now.words?.let { Fingerprint(it) }
            Text(stringResource(if (now.preview.isAgent) R.string.give_words_note else R.string.compare_differ_here), style = MaterialTheme.typography.bodyMedium)
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Button(nav::back) { Text(stringResource(R.string.done)) }
                OutlinedButton({ nav.replace("access") }) { Text(stringResource(R.string.access)) }
            }
        }
    }
}

/** The account's six words. Two devices that show the same ones hold the same account. */
@Composable
fun Fingerprint(words: String, modifier: Modifier = Modifier) = Surface(modifier.fillMaxWidth(), RoundedCornerShape(20.dp), MaterialTheme.colorScheme.primaryContainer) {
    Text(words, Modifier.padding(24.dp), style = MaterialTheme.typography.headlineSmall, fontFamily = FontFamily.Monospace)
}

@Composable
private fun Decide(preview: PairingPreview, busy: Boolean, onApprove: (Set<Collection>, Boolean, Int?) -> Unit, onDecline: () -> Unit) {
    var collections by rememberSaveable { mutableStateOf(setOf(Collection.GENERAL)) }
    var propose by rememberSaveable { mutableStateOf(false) }
    var days by rememberSaveable { mutableStateOf<Int?>(30) }
    Text(preview.name, Modifier.semantics { heading() }, style = MaterialTheme.typography.headlineSmall)
    Surface(Modifier.fillMaxWidth(), RoundedCornerShape(20.dp), MaterialTheme.colorScheme.surfaceContainer) {
        Column(Modifier.padding(20.dp), Arrangement.spacedBy(8.dp)) {
            Text(stringResource(R.string.code_matches), style = MaterialTheme.typography.bodyMedium)
            Text(preview.code, style = MaterialTheme.typography.headlineMedium, fontFamily = FontFamily.Monospace)
        }
    }
    if (preview.isAgent) {
        Notice(stringResource(R.string.agent_warning), Icons.Rounded.Warning, title = stringResource(R.string.agent_warning_title), serious = true)
        Text(stringResource(R.string.may_read), style = MaterialTheme.typography.titleMedium)
        Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Collection.entries.forEachIndexed { i, collection ->
                Grouped(i, Collection.entries.size) {
                    SwitchRow(stringResource(collection.label()), collection in collections, { on -> collections = if (on) collections + collection else collections - collection }, support = stringResource(collection.explained()))
                }
            }
        }
        Grouped(0, 1) { SwitchRow(stringResource(R.string.may_propose), propose, { propose = it }, support = stringResource(R.string.may_propose_help)) }
        Text(stringResource(R.string.access_ends), style = MaterialTheme.typography.titleMedium)
        Chips(EXPIRY_DAYS, { it == days }, { if (it == null) stringResource(R.string.expires_never) else pluralStringResource(R.plurals.after_days, it, it) }) { days = it }
        Text(stringResource(R.string.cannot_recall), style = MaterialTheme.typography.bodyMedium)
    } else Notice(stringResource(R.string.device_warning), Icons.Rounded.Warning, title = stringResource(R.string.device_warning_title), serious = true)
    MainButton(stringResource(R.string.approve), busy, !preview.isAgent || collections.isNotEmpty()) { onApprove(collections, propose, days) }
    OutlinedButton(onDecline, Modifier.fillMaxWidth(), enabled = !busy) { Text(stringResource(R.string.decline)) }
}
