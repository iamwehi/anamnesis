package app.anamnesis.ui.screens

import androidx.compose.foundation.layout.RowScope
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.withTimeoutOrNull
import android.os.Build
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.Send
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.Forum
import androidx.compose.material.icons.rounded.Lock
import androidx.compose.material.icons.rounded.MedicalServices
import androidx.compose.material.icons.rounded.MoreVert
import androidx.compose.material.icons.rounded.PhoneAndroid
import androidx.compose.material.icons.rounded.Stop
import androidx.compose.material.icons.rounded.VerifiedUser
import androidx.compose.material.icons.rounded.Warning
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Checkbox
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilledIconButton
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.SuggestionChip
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import app.anamnesis.R
import app.anamnesis.data.HealthRepository
import app.anamnesis.data.id
import app.anamnesis.data.kind
import app.anamnesis.data.names
import app.anamnesis.security.LocalAppLock
import app.anamnesis.text.Format
import app.anamnesis.text.UiText
import app.anamnesis.text.describeError
import app.anamnesis.text.label
import app.anamnesis.text.plural
import app.anamnesis.text.rememberFormat
import app.anamnesis.text.resolve
import app.anamnesis.ui.Load
import app.anamnesis.ui.LocalBackend
import app.anamnesis.ui.LocalNav
import app.anamnesis.ui.LocalSettings
import app.anamnesis.ui.ScreenModel
import app.anamnesis.ui.kit.Blank
import app.anamnesis.ui.kit.ColumnPage
import app.anamnesis.ui.kit.Confirm
import app.anamnesis.ui.kit.Item
import app.anamnesis.ui.kit.ListPage
import app.anamnesis.ui.kit.MainAction
import app.anamnesis.ui.kit.MainButton
import app.anamnesis.ui.kit.NoScreenshots
import app.anamnesis.ui.kit.Notice
import app.anamnesis.ui.kit.Page
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import uniffi.anamnesis_core.Collection
import uniffi.anamnesis_core.Record
import uniffi.anamnesis_ffi.AppException
import uniffi.anamnesis_ffi.ApprovalItem
import uniffi.anamnesis_ffi.ApprovalRequest
import uniffi.anamnesis_ffi.ApprovalScope
import uniffi.anamnesis_ffi.ChatInfo
import uniffi.anamnesis_ffi.ChatMessage
import uniffi.anamnesis_ffi.ChatProgress

/** What went wrong with an answer. The question itself is kept and can be tried again. */
fun describeChatError(error: Exception): UiText = when (error) {
    is AppException.Offline -> UiText(R.string.chat_offline)
    is AppException.Refused -> UiText(R.string.chat_refused, error.detail)
    is AppException.Conflict -> UiText(R.string.chat_changed)
    is AppException.Other -> UiText(R.string.chat_failed, error.detail)
    else -> describeError(error)
}

/**
 * The words that start a question about a record, or null when it is sensitive or names something sensitive.
 * What is in the text field is sent as the person's own words, so a private name must never get there by itself.
 */
suspend fun HealthRepository.questionAbout(record: Record, format: Format): String? {
    val names = names(listOf(record.body))
    if ((names.values + record).any { it.envelope.collection != Collection.GENERAL }) return null
    return format.title(record, names)
}

class ChatModel(repo: HealthRepository, private var chat: String?) : ScreenModel<ChatModel.Data>(repo) {
    class Line(val message: ChatMessage, val records: List<Record>, val names: Map<String, Record>)
    class Data(val name: String?, val lines: List<Line>, val approval: ApprovalRequest?) {
        val unanswered get() = lines.lastOrNull()?.message?.fromUser == true
    }

    /** What happens now, beside the stored messages. */
    data class Live(
        /** Shown at once, until the stored messages have it. [before]: how many there were. */
        val sending: String? = null, val before: Int = 0,
        val progress: ChatProgress? = null, val emergency: String? = null, val problem: UiText? = null,
    )

    private val _live = MutableStateFlow(Live())
    val live: StateFlow<Live> = _live

    override suspend fun load(): Data {
        val id = chat ?: return Data(null, emptyList(), null)
        val lines = repo.chatMessages(id).map { message ->
            val records = message.cites.distinct().mapNotNull { repo.get(it) }
            Line(message, records, repo.names(records.map { it.body }))
        }
        return Data(repo.chats().firstOrNull { it.id == id }?.name, lines, repo.pendingApproval(id))
    }

    private fun stored() = (state.value as? Load.Ready)?.value?.lines?.size ?: 0

    fun send(text: String) {
        val asked = text.trim()
        if (asked.isEmpty() || busy.value) return
        // Before anything else, because it must not wait for the network.
        _live.value = Live(asked, stored(), ChatProgress.Thinking, repo.emergencyNote(asked))
        turn { repo.sendMessage(chat ?: repo.startChat().also { chat = it }, asked, ::progress) }
    }

    /** Asks the last question again. When it was not even stored, it is sent as new. */
    fun retry() {
        val now = _live.value
        if (busy.value) return
        val id = chat
        if (id == null || now.sending != null && stored() <= now.before) return send(now.sending ?: return)
        _live.value = now.copy(progress = ChatProgress.Thinking, problem = null)
        turn { repo.retryMessage(id, ::progress) }
    }

    /** `allowed`: the versions that stayed ticked. None means "Don't share". */
    fun decide(request: ApprovalRequest, allowed: Set<String>, scope: ApprovalScope) {
        if (busy.value) return
        _live.update { it.copy(progress = ChatProgress.Thinking, problem = null) }
        turn { repo.answerApproval(request.id, request.items.map { it.versionId }.filter(allowed::contains), scope) }
    }

    private fun progress(at: ChatProgress) = _live.update { if (it.progress == null) it else it.copy(progress = at) }

    /** A failure stays next to the question instead of passing by at the bottom. */
    private fun turn(ask: suspend () -> Unit) = act {
        val problem = try {
            ask()
            null
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            describeChatError(e)
        }
        // Stays busy until the page has the new messages, so nothing flickers in between.
        val old = state.value
        reload()
        withTimeoutOrNull(5_000) { state.first { it !== old && it !is Load.Loading } }
        _live.update { it.copy(progress = null, problem = problem) }
    }

    fun stop() { chat?.let(repo::stopMessage) }

    /** The person left the chat for good. Opening a record from an answer, or turning the phone, does not count. */
    public override fun onCleared() { chat?.let(repo::closeChat) }
}

/** Keeps the page out of the app switcher when the app is locked. From Android 13 on the whole app does this. */
@Composable
private fun PrivatePage() {
    val locked by LocalSettings.current.appLock.collectAsStateWithLifecycle()
    if (locked && Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) NoScreenshots()
}

/** Before the first use, and after it was turned off. */
@Composable
private fun ChatConsent() {
    val nav = LocalNav.current
    val settings = LocalSettings.current
    ColumnPage(stringResource(R.string.chat), nav::back) {
        Text(stringResource(R.string.chat_about), style = MaterialTheme.typography.bodyLarge)
        Point(Icons.Rounded.PhoneAndroid, R.string.chat_leaves_title, R.string.chat_leaves)
        Point(Icons.Rounded.VerifiedUser, R.string.chat_where_title, R.string.chat_where)
        Point(Icons.Rounded.Lock, R.string.chat_sensitive_title, R.string.chat_sensitive)
        Notice(stringResource(R.string.chat_no_advice), Icons.Rounded.MedicalServices, title = stringResource(R.string.chat_no_advice_title))
        MainButton(stringResource(R.string.chat_turn_on)) { settings.setChat(true) }
        TextButton(nav::back, Modifier.fillMaxWidth()) { Text(stringResource(R.string.not_now)) }
    }
}

class ChatsModel(repo: HealthRepository) : ScreenModel<List<ChatInfo>>(repo) {
    override suspend fun load() = repo.chats()
    fun rename(chat: String, name: String) = act { repo.renameChat(chat, name) }
    fun delete(chat: String) = act { repo.deleteChat(chat) }
    fun deleteAll() = act { repo.deleteAllChats() }
}

@Composable
private fun chatTitle(name: String?, at: Long) = name ?: stringResource(R.string.chat_from, rememberFormat().timestamp(at))

@Composable
fun ChatsScreen() {
    val on by LocalSettings.current.chat.collectAsStateWithLifecycle()
    if (!on) return ChatConsent()
    PrivatePage()
    val repo = LocalBackend.current.repository
    val nav = LocalNav.current
    val format = rememberFormat()
    val model = viewModel { ChatsModel(repo) }
    val state by model.state.collectAsStateWithLifecycle()
    var menu by remember { mutableStateOf<String?>(null) }
    var renaming by remember { mutableStateOf<ChatInfo?>(null) }
    var deleting by remember { mutableStateOf<ChatInfo?>(null) }
    var deletingAll by remember { mutableStateOf(false) }
    ListPage(
        stringResource(R.string.chats), nav::back, state, model,
        actions = { if ((state as? Load.Ready)?.value?.isNotEmpty() == true) TextButton({ deletingAll = true }) { Text(stringResource(R.string.chat_delete_all)) } },
        floating = { MainAction(stringResource(R.string.chat_new), Icons.Rounded.Add) { nav.to("chat") } },
    ) { chats ->
        if (chats.isEmpty()) item { Blank(Icons.Rounded.Forum, stringResource(R.string.chat_none)) }
        chats.forEachIndexed { i, chat ->
            item(key = chat.id) {
                Item(
                    chatTitle(chat.name, chat.createdAt), i, chats.size, if (chat.name == null) null else format.timestamp(chat.usedAt),
                    trailing = {
                        IconButton({ menu = chat.id }) { Icon(Icons.Rounded.MoreVert, stringResource(R.string.more)) }
                        DropdownMenu(menu == chat.id, { menu = null }) {
                            DropdownMenuItem({ Text(stringResource(R.string.chat_rename)) }, { menu = null; renaming = chat })
                            DropdownMenuItem({ Text(stringResource(R.string.chat_delete)) }, { menu = null; deleting = chat })
                        }
                    },
                ) { nav.to("chat?id=${chat.id}") }
            }
        }
        item { Text(stringResource(R.string.chat_stays), Modifier.padding(4.dp, 16.dp), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant) }
    }
    renaming?.let { chat ->
        var name by remember(chat) { mutableStateOf(chat.name.orEmpty()) }
        AlertDialog(
            { renaming = null }, title = { Text(stringResource(R.string.chat_rename)) },
            text = { OutlinedTextField(name, { name = it.take(80) }, label = { Text(stringResource(R.string.chat_name)) }, singleLine = true) },
            confirmButton = { TextButton({ renaming = null; model.rename(chat.id, name) }) { Text(stringResource(R.string.save)) } },
            dismissButton = { TextButton({ renaming = null }) { Text(stringResource(R.string.cancel)) } },
        )
    }
    deleting?.let { chat -> Confirm(stringResource(R.string.chat_delete), stringResource(R.string.chat_delete_text), stringResource(R.string.chat_delete), onDismiss = { deleting = null }) { model.delete(chat.id) } }
    if (deletingAll) Confirm(stringResource(R.string.chat_delete_all), stringResource(R.string.chat_delete_all_text), stringResource(R.string.chat_delete_all), onDismiss = { deletingAll = false }, onConfirm = model::deleteAll)
}

/** One chat. Without an id it is a new one, which is stored with the first question. */
@Composable
fun ChatScreen(id: String?, about: String?) {
    val on by LocalSettings.current.chat.collectAsStateWithLifecycle()
    if (!on) return ChatConsent()
    PrivatePage()
    val backend = LocalBackend.current
    val repo = backend.repository
    val nav = LocalNav.current
    val format = rememberFormat()
    val lock = LocalAppLock.current
    val scope = rememberCoroutineScope()
    val locked by LocalSettings.current.appLock.collectAsStateWithLifecycle()
    val model = viewModel { ChatModel(repo, id) }
    val state by model.state.collectAsStateWithLifecycle()
    val live by model.live.collectAsStateWithLifecycle()
    val busy by model.busy.collectAsStateWithLifecycle()
    var text by rememberSaveable { mutableStateOf("") }
    var started by rememberSaveable { mutableStateOf(about == null) }
    var hidden by rememberSaveable { mutableStateOf(false) }
    val start = stringResource(R.string.chat_about_record)
    LaunchedEffect(Unit) {
        if (started) return@LaunchedEffect
        started = true
        try {
            val record = repo.get(about!!) ?: return@LaunchedEffect
            hidden = repo.questionAbout(record, format)?.also { if (text.isEmpty()) text = start.format(it) } == null
        } catch (e: CancellationException) {
            throw e
        } catch (_: Exception) {
            hidden = true
        }
    }
    val data = (state as? Load.Ready)?.value
    var choosing by rememberSaveable(data?.approval?.id) { mutableStateOf(true) }
    // The only way to read, name or delete them. Not from a chat that was opened there.
    val earlier: @Composable RowScope.() -> Unit = { if (id == null) TextButton({ nav.to("chats") }) { Text(stringResource(R.string.earlier_chats)) } }
    Page(data?.name ?: stringResource(R.string.chat), nav::back, model, earlier) { padding ->
        Column(Modifier.fillMaxSize().padding(top = padding.calculateTopPadding()).imePadding(), horizontalAlignment = Alignment.CenterHorizontally) {
            Box(Modifier.weight(1f).widthIn(max = 720.dp).fillMaxWidth()) {
                when (val loaded = state) {
                    is Load.Loading -> CircularProgressIndicator(Modifier.align(Alignment.Center))
                    is Load.Failed -> Blank(Icons.Rounded.Warning, loaded.why.resolve())
                    is Load.Ready -> Conversation(loaded.value, live, busy, hidden, model, onChoose = { choosing = true }) { text = it }
                }
            }
            Composer(text, { text = it }, busy, data != null && data.approval == null, model::stop) {
                model.send(text)
                text = ""
                hidden = false
            }
        }
    }
    val request = data?.approval
    if (request != null && choosing && !busy) ApprovalSheet(request, onLater = { choosing = false }) { allowed, how ->
        scope.launch {
            // Sharing needs the person, not only an open phone. Not sharing never does.
            if (allowed.isEmpty() || !locked || lock?.ask(R.string.chat_unlock) == true) model.decide(request, allowed, how)
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun Conversation(data: ChatModel.Data, live: ChatModel.Live, busy: Boolean, hidden: Boolean, model: ChatModel, onChoose: () -> Unit, onExample: (String) -> Unit) {
    val sending = live.sending?.takeIf { data.lines.size <= live.before }
    // The newest is at the bottom, and stays in sight when the keyboard opens.
    LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(16.dp, 8.dp), reverseLayout = true, verticalArrangement = Arrangement.spacedBy(16.dp, Alignment.Bottom)) {
        if (hidden) item(key = "hidden") { Notice(stringResource(R.string.chat_about_sensitive), Icons.Rounded.Lock) }
        val problem = live.problem
        when {
            busy -> item(key = "progress") { Progress(live.progress ?: ChatProgress.Thinking) }
            data.approval != null -> item(key = "choice") { Notice(stringResource(R.string.share_waiting), Icons.Rounded.Lock, action = stringResource(R.string.share_choose), onAction = onChoose) }
            sending != null && problem != null || data.unanswered -> item(key = "again") {
                Notice(problem?.resolve() ?: stringResource(R.string.chat_no_answer), Icons.Rounded.Warning, serious = problem != null, action = stringResource(R.string.try_again), onAction = model::retry)
            }
        }
        live.emergency?.let { note -> item(key = "emergency") { Notice(note, Icons.Rounded.Warning, Modifier.semantics { liveRegion = LiveRegionMode.Assertive }, serious = true) } }
        if (sending != null) item(key = "sending") { Asked(sending) }
        items(data.lines.asReversed(), key = { it.message.id }) { line -> if (line.message.fromUser) Asked(line.message.text) else Answered(line) }
        if (data.lines.isEmpty() && sending == null) item(key = "start") {
            Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                if (LocalBackend.current.isDemo) Notice(stringResource(R.string.chat_demo), Icons.Rounded.Warning)
                Text(stringResource(R.string.chat_start), Modifier.semantics { heading() }, style = MaterialTheme.typography.headlineSmall)
                FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    listOf(R.string.chat_example_1, R.string.chat_example_2, R.string.chat_example_3).map { stringResource(it) }.forEach { SuggestionChip({ onExample(it) }, { Text(it) }) }
                }
                Text(stringResource(R.string.chat_reminder), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
    }
}

@Composable
private fun Asked(text: String) = Box(Modifier.fillMaxWidth(), Alignment.CenterEnd) {
    Surface(Modifier.padding(start = 48.dp), RoundedCornerShape(20.dp, 20.dp, 4.dp, 20.dp), MaterialTheme.colorScheme.primaryContainer) {
        SelectionContainer { Text(text, Modifier.padding(16.dp, 10.dp), style = MaterialTheme.typography.bodyLarge) }
    }
}

@Composable
private fun Answered(line: ChatModel.Line) = Column(Modifier.fillMaxWidth().semantics { liveRegion = LiveRegionMode.Polite }, Arrangement.spacedBy(10.dp)) {
    val nav = LocalNav.current
    val format = rememberFormat()
    var all by rememberSaveable { mutableStateOf(false) }
    val message = line.message
    SelectionContainer { Column(verticalArrangement = Arrangement.spacedBy(8.dp)) { Markdown(message.text) } }
    if (message.withheld) Notice(stringResource(R.string.chat_withheld), Icons.Rounded.Lock)
    if (!message.complete) Notice(stringResource(R.string.answer_incomplete), Icons.Rounded.Warning)
    if (line.records.isNotEmpty()) {
        Text(stringResource(R.string.based_on), style = MaterialTheme.typography.titleSmall)
        val shown = if (all || line.records.size <= 4) line.records else line.records.take(3)
        Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
            shown.forEachIndexed { i, record ->
                Item(format.title(record, line.names), i, shown.size, over = stringResource(record.body.kind().label())) { nav.open(record) }
            }
        }
        if (shown.size < line.records.size) TextButton({ all = true }) { Text(stringResource(R.string.chat_all_records, line.records.size)) }
    }
    if (message.usedSensitive) Text(stringResource(R.string.chat_used_sensitive), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
}

@Composable
private fun Progress(progress: ChatProgress) = Row(Modifier.fillMaxWidth().semantics { liveRegion = LiveRegionMode.Polite }, Arrangement.spacedBy(12.dp), Alignment.CenterVertically) {
    CircularProgressIndicator(Modifier.padding(4.dp), strokeWidth = 3.dp)
    Text(
        when (progress) {
            is ChatProgress.Thinking -> stringResource(R.string.chat_thinking)
            is ChatProgress.Searching -> if (progress.kinds.isEmpty()) stringResource(R.string.chat_searching) else stringResource(R.string.chat_searching_in, progress.kinds.map { stringResource(it.plural()) }.distinct().joinToString(", "))
            is ChatProgress.ReadingRecord -> stringResource(R.string.chat_reading)
            is ChatProgress.ReadingHistory -> stringResource(R.string.chat_reading_history)
            is ChatProgress.ReadingDocument -> stringResource(R.string.chat_reading_document)
            is ChatProgress.ReadingMeasurements -> stringResource(R.string.chat_reading_measurements)
            is ChatProgress.CheckingAnswer -> stringResource(R.string.chat_checking)
        },
        style = MaterialTheme.typography.bodyLarge, color = MaterialTheme.colorScheme.onSurfaceVariant,
    )
}

@Composable
private fun Composer(text: String, onText: (String) -> Unit, busy: Boolean, ready: Boolean, onStop: () -> Unit, onSend: () -> Unit) = Surface(color = MaterialTheme.colorScheme.surfaceContainerLow) {
    Box(Modifier.fillMaxWidth(), Alignment.Center) {
        Row(Modifier.widthIn(max = 720.dp).fillMaxWidth().navigationBarsPadding().padding(12.dp, 8.dp), Arrangement.spacedBy(8.dp), Alignment.Bottom) {
            OutlinedTextField(text, onText, Modifier.weight(1f), label = { Text(stringResource(R.string.your_question)) }, maxLines = 5, shape = RoundedCornerShape(24.dp))
            if (busy) FilledIconButton(onStop, Modifier.padding(bottom = 4.dp)) { Icon(Icons.Rounded.Stop, stringResource(R.string.chat_stop)) }
            else FilledIconButton(onSend, Modifier.padding(bottom = 4.dp), enabled = ready && text.isNotBlank()) { Icon(Icons.AutoMirrored.Rounded.Send, stringResource(R.string.chat_send)) }
        }
    }
}

/**
 * Asks before sensitive records are sent. Everything on it comes from this phone; nothing the AI wrote is shown here.
 * The three answers look alike and stay in sight, so "Don't share" is as easy as the others.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ApprovalSheet(request: ApprovalRequest, onLater: () -> Unit, onAnswer: (Set<String>, ApprovalScope) -> Unit) =
    ModalBottomSheet(onLater, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)) { ApprovalChoices(request, onAnswer) }

@Composable
fun ApprovalChoices(request: ApprovalRequest, onAnswer: (Set<String>, ApprovalScope) -> Unit) = Column(Modifier.fillMaxWidth().navigationBarsPadding()) {
    val everything = request.items.map { it.versionId }
    var ticked by rememberSaveable(request.id) { mutableStateOf(everything) }
    LazyColumn(Modifier.weight(1f, fill = false), contentPadding = PaddingValues(horizontal = 16.dp)) {
        item(key = "title") {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(pluralStringResource(R.plurals.share_title, everything.size, everything.size), Modifier.semantics { heading() }, style = MaterialTheme.typography.titleLarge)
                Text(stringResource(R.string.share_text), style = MaterialTheme.typography.bodyMedium)
                if (everything.size > 1) TextButton({ ticked = if (ticked.isEmpty()) everything else emptyList() }) { Text(stringResource(if (ticked.isEmpty()) R.string.share_tick_all else R.string.share_untick_all)) }
            }
        }
        items(request.items, key = { it.versionId }) { item ->
            ApprovalRow(item, item.versionId in ticked) { on -> ticked = if (on) ticked + item.versionId else ticked - item.versionId }
        }
    }
    Column(Modifier.padding(16.dp, 12.dp), Arrangement.spacedBy(4.dp)) {
        FilledTonalButton({ onAnswer(ticked.toSet(), ApprovalScope.THIS_ANSWER) }, Modifier.fillMaxWidth(), enabled = ticked.isNotEmpty()) { Text(stringResource(R.string.share_answer)) }
        FilledTonalButton({ onAnswer(ticked.toSet(), ApprovalScope.THIS_CHAT) }, Modifier.fillMaxWidth(), enabled = ticked.isNotEmpty()) { Text(stringResource(R.string.share_chat)) }
        FilledTonalButton({ onAnswer(emptySet(), ApprovalScope.THIS_ANSWER) }, Modifier.fillMaxWidth()) { Text(stringResource(R.string.share_none)) }
        Text(stringResource(R.string.share_chat_help), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}

@Composable
private fun ApprovalRow(item: ApprovalItem, on: Boolean, onChange: (Boolean) -> Unit) = Row(
    Modifier.fillMaxWidth().toggleable(on, role = Role.Checkbox, onValueChange = onChange).padding(vertical = 8.dp), Arrangement.spacedBy(12.dp), Alignment.CenterVertically,
) {
    Checkbox(on, null, Modifier.padding(8.dp))
    val kind = stringResource(item.kind.label())
    Column(Modifier.weight(1f)) {
        Text(item.title.ifBlank { kind }, style = MaterialTheme.typography.bodyLarge)
        val about = listOfNotNull(kind.takeIf { item.title.isNotBlank() }, item.date?.let { rememberFormat().isoDate(it) }, stringResource(R.string.share_earlier).takeIf { item.earlier })
        if (about.isNotEmpty()) Text(about.joinToString(" · "), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}
