package app.anamnesis.ui.screens

import uniffi.anamnesis_ffi.AppException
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
import uniffi.anamnesis_ffi.Agent

class AccessModel(repo: HealthRepository) : ScreenModel<List<Agent>>(repo) {
    override suspend fun load() = repo.agents().sortedWith(compareBy<Agent> { it.ended }.thenByDescending { it.issuedAt })

    fun end(agent: Agent) = act { repo.endAccess(agent.id) }
}

@Composable
fun AccessScreen() {
    val repo = LocalBackend.current.repository
    val nav = LocalNav.current
    val model = viewModel { AccessModel(repo) }
    val state by model.state.collectAsStateWithLifecycle()
    var asking by remember { mutableStateOf<Agent?>(null) }
    ListPage(
        stringResource(R.string.agents), nav::back, state, model,
        floating = { MainAction(stringResource(R.string.approve_new), Icons.Rounded.Add) { nav.to("approve") } },
    ) { agents ->
        item(key = "about") { Text(stringResource(R.string.agents_text), Modifier.padding(4.dp, 0.dp, 4.dp, 12.dp), style = MaterialTheme.typography.bodyLarge) }
        if (agents.none { !it.ended }) item(key = "none") { Grouped(0, 1, Modifier.padding(bottom = 12.dp)) { Text(stringResource(R.string.no_agents), Modifier.padding(16.dp)) } }
        agents.forEachIndexed { i, agent -> item(key = agent.id) { AgentRow(agent, i, agents.size) { asking = agent } } }
    }
    asking?.let { agent ->
        Confirm(stringResource(R.string.revoke_title, agent.name), stringResource(R.string.revoke_agent_text), stringResource(R.string.revoke), onDismiss = { asking = null }) { model.end(agent) }
    }
}

@Composable
private fun AgentRow(agent: Agent, index: Int, count: Int, onEnd: () -> Unit) = Grouped(index, count) {
    val format = rememberFormat()
    Row(Modifier.padding(16.dp), Arrangement.spacedBy(16.dp)) {
        Icon(Icons.Rounded.SmartToy, null, tint = MaterialTheme.colorScheme.primary)
        Column(Modifier.weight(1f), Arrangement.spacedBy(2.dp)) {
            Text(agent.name, style = MaterialTheme.typography.titleMedium)
            val quiet = MaterialTheme.colorScheme.onSurfaceVariant
            Text(stringResource(R.string.added_on, format.timestamp(agent.issuedAt)), style = MaterialTheme.typography.bodyMedium, color = quiet)
            if (agent.ended) Text(stringResource(R.string.access_ended), style = MaterialTheme.typography.bodyMedium)
            else {
                agent.grants.forEach { grant ->
                    Text(stringResource(if (grant.canPropose) R.string.grant_propose else R.string.grant_read, stringResource(grant.collection.label())), style = MaterialTheme.typography.bodyMedium, color = quiet)
                }
                Text(agent.expiresAt?.let { stringResource(R.string.expires_on, format.timestamp(it)) } ?: stringResource(R.string.expires_never), style = MaterialTheme.typography.bodyMedium, color = quiet)
                TextButton(onEnd) { Text(stringResource(R.string.revoke), color = MaterialTheme.colorScheme.error) }
            }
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
        /** Nothing can be added before all other phones are signed out. */
        class Others(val preview: PairingPreview) : Step
    }

    private val _step = MutableStateFlow<Step>(Step.Find)
    val step: StateFlow<Step> = _step

    fun find(code: String) = act { _step.value = Step.Decide(repo.previewPairing(code.trim())) }
    fun startOver() { _step.value = Step.Find }

    /** Each chosen collection, with whether the agent may suggest changes there. Nothing chosen lets nobody in. */
    fun approve(preview: PairingPreview, collections: Set<Collection>, canPropose: Boolean, days: Int?) = act {
        val grants = collections.sorted().map { AgentGrant(it, canPropose) }
        require(grants.isNotEmpty())
        val expires = days?.let { now().plus(Duration.ofDays(it.toLong())).toEpochMilli() }
        _step.value = try {
            repo.approvePairing(preview.pairing, grants, expires)
            Step.Done(preview, repo.fingerprint())
        } catch (_: AppException.OthersMustSignOut) {
            Step.Others(preview)
        }
    }
    fun again(preview: PairingPreview) { _step.value = Step.Decide(preview) }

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
        is ApproveModel.Step.Decide -> ColumnPage(stringResource(R.string.approve_agent_title), model::startOver, model) {
            Decide(now.preview, busy, { collections, propose, days ->
                scope.launch { if (lock == null || lock.confirm(R.string.confirm_approve)) model.approve(now.preview, collections, propose, days) }
            }) { model.decline(now.preview, nav::back) }
        }
        is ApproveModel.Step.Others -> {
            val backend = LocalBackend.current
            val account = viewModel(key = "others") { AccountModel(backend) }
            SignOutElsewhere(account, R.string.others_before_agent, { account.restart(); model.again(now.preview) }, addPasskey = null, justUsed = false)
        }
        is ApproveModel.Step.Done -> ColumnPage(stringResource(R.string.give_words), nav::back, model) {
            Text(stringResource(R.string.compare_agent_help, now.preview.name), style = MaterialTheme.typography.bodyLarge)
            now.words?.let { Fingerprint(it) }
            Text(stringResource(R.string.give_words_note), style = MaterialTheme.typography.bodyMedium)
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Button(nav::back) { Text(stringResource(R.string.done)) }
                OutlinedButton({ nav.replace("access") }) { Text(stringResource(R.string.agents)) }
            }
        }
    }
}

/** The account's six words. An agent that was given them can tell that it reads the right account. */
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
    MainButton(stringResource(R.string.approve), busy, collections.isNotEmpty()) { onApprove(collections, propose, days) }
    OutlinedButton(onDecline, Modifier.fillMaxWidth(), enabled = !busy) { Text(stringResource(R.string.decline)) }
}
