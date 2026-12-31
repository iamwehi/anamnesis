package app.anamnesis.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.Send
import androidx.compose.material.icons.rounded.DocumentScanner
import androidx.compose.material.icons.rounded.Edit
import androidx.compose.material.icons.rounded.Emergency
import androidx.compose.material.icons.rounded.History
import androidx.compose.material.icons.rounded.Lock
import androidx.compose.material.icons.rounded.PersonAdd
import androidx.compose.material.icons.rounded.Stop
import androidx.compose.material.icons.rounded.Warning
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.layout.onPlaced
import androidx.compose.ui.layout.positionInParent
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewmodel.compose.viewModel
import app.anamnesis.AppModel
import app.anamnesis.data.ChatCard
import app.anamnesis.data.ChatCards
import app.anamnesis.data.Clock
import app.anamnesis.data.Person
import app.anamnesis.data.Problem
import app.anamnesis.data.RecordList
import app.anamnesis.data.Said
import app.anamnesis.data.SavedChats
import app.anamnesis.data.Shown
import app.anamnesis.data.pruned
import app.anamnesis.data.read
import app.anamnesis.data.get
import app.anamnesis.data.with
import app.anamnesis.system.DocumentText
import app.anamnesis.system.PhoneTextReader
import app.anamnesis.system.TextReader
import java.time.LocalDateTime
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import uniffi.hl_mobile.Conversation

/** One chat about one person. It lives as long as its page, and its text is nowhere else unless the history is on. */
class Talk(private val model: AppModel, val person: String) : ViewModel() {
    class Line(val fromUser: Boolean, val text: String, val cards: List<String> = emptyList())
    val lines = mutableStateListOf<Line>()
    var cards by mutableStateOf<Map<String, ChatCard>>(emptyMap()); private set
    /** What is being answered. */
    var sending by mutableStateOf<String?>(null); private set
    var problem by mutableStateOf<Problem?>(null); private set
    var draft by mutableStateOf("")
    var shared by mutableStateOf<List<Shown>>(emptyList()); private set
    /** A document whose text waits here until the user sends it. */
    class Paper(val name: String, val content: DocumentText)
    var paper by mutableStateOf<Paper?>(null); private set
    var reading by mutableStateOf(false); private set
    /** The entry of the document that this chat began with. */
    private var document: String? = null
    private var open: Conversation? = null
    /** The number of the newest message. A stopped one gets no answer, and Rust knows which one is meant. */
    private var turn = 0
    private var gone = false
    /** Gives back what was not answered, to be sent again. */
    private var giveBack: () -> Unit = {}

    private suspend fun conversation(): Conversation {
        open?.let { return it }
        val new = model.load { model.phone.openChat(it, person, document != null) }
        // The page was closed while this one was made.
        if (gone) { new.destroy(); throw CancellationException() }
        return open ?: new.also { open = it }
    }
    private suspend fun look() { val here = open ?: return; cards = model.load { read<ChatCards>(here.cards()) }.cards.associateBy { it.id } }

    fun say() {
        val text = draft.trim()
        if (text.isEmpty() || sending != null) return
        draft = ""
        send(text, { if (draft.isEmpty()) draft = text }) { here, number -> here.say(number, text) }
    }
    /** Reads a document of the record on this phone. Its text goes nowhere before [suggest]. */
    fun read(record: String, reader: TextReader) {
        if (document != null) return
        document = record; reading = true
        model.scope.launch {
            try {
                val (name, data) = model.load { health ->
                    val entry = read<Shown>(health.record(person, record)).record.data as? JsonObject
                    (entry?.get("name") as? JsonPrimitive)?.content.orEmpty() to health.file(person, record)
                }
                val content = reader.read(data)
                if (!gone) paper = Paper(name, content)
            } catch (e: Exception) { problem = Problem.of(e) ?: throw e } finally { reading = false }
        }
    }
    /** The user has seen the text and wants entries from it. */
    fun suggest() {
        val paper = paper ?: return
        if (paper.content.text.isEmpty() || sending != null) return
        this.paper = null
        send("Suggest entries from “${paper.name}”.", { this.paper = paper }) { here, number -> here.suggest(number, paper.name, paper.content.text) }
    }
    private fun send(text: String, giveBack: () -> Unit, call: (Conversation, ULong) -> String) {
        val mine = ++turn
        sending = text; problem = null; this.giveBack = giveBack
        // Not in the scope of the page: a picture that turns must not lose the answer.
        model.scope.launch {
            try {
                val here = conversation()
                if (mine != turn) return@launch
                val said = model.load { read<Said>(call(here, mine.toULong())) }
                if (mine != turn) return@launch
                look()
                lines += Line(true, text)
                lines += Line(false, said.text, said.cards)
                if (said.notKept != null) problem = Problem("This chat was not kept", said.notKept)
                sending = null
                model.refresh()
            } catch (e: Exception) {
                if (mine != turn) return@launch
                problem = Problem.of(e) ?: throw e
                sending = null
                giveBack()
            }
        }
    }
    fun stop() {
        if (sending == null) return
        val stopped = turn++
        sending = null
        giveBack()
        val here = open
        model.scope.launch { model.orShow { load { here?.stop(stopped.toULong()) } } }
    }

    suspend fun save(card: String) {
        val here = open ?: return
        try { model.write { here.save(card) } } catch (e: Exception) {
            // Something may have been logged since. The card says what, before the next try.
            model.orShow { load { here.lookAgain(card) } }
            look()
            throw e
        }
        look()
    }
    suspend fun putAway(card: String) { val here = open ?: return; model.load { here.putAway(card) }; look() }
    suspend fun edit(card: String, data: JsonElement, time: LocalDateTime?) {
        val here = open ?: return
        model.load { here.edit(card, Json.encodeToString(JsonElement.serializer(), data.pruned()), time?.let(Clock::utc)) }
        look()
    }
    suspend fun share(entry: Shown) {
        val here = conversation()
        model.load { here.share(entry.id) }
        shared = shared + entry
    }
    override fun onCleared() { gone = true; open?.stop(turn.toULong()); turn++; open?.destroy(); open = null }
}

@Composable
fun ChatPage(person: Person, document: String? = null) {
    val model = LocalModel.current
    val nav = LocalNav.current
    if (!model.settings.chat) return Consent()
    val talk = viewModel { Talk(model, person.id) }
    val context = LocalContext.current
    val reader = LocalTextReader.current ?: remember { PhoneTextReader(context) }
    LaunchedEffect(document) { if (document != null) talk.read(document, reader) }
    val scroll = rememberScrollState()
    var editing by remember { mutableStateOf<String?>(null) }
    var picks by remember { mutableStateOf(false) }
    val edited = editing?.let { talk.cards[it] }
    if (edited != null) return CardForm(person, edited, talk) { editing = null }
    if (picks) return PickPrivate(person, talk) { picks = false }
    // An answer is read from its beginning, and its cards are below it.
    var answerTop by remember { mutableIntStateOf(0) }
    LaunchedEffect(talk.sending, answerTop, if (talk.sending == null) 0 else scroll.maxValue) { if (talk.sending != null) scroll.animateScrollTo(scroll.maxValue) else if (talk.lines.isNotEmpty()) scroll.animateScrollTo(answerTop) }
    Page("Chat", person = person, scroll = scroll, actions = {
        IconButton({ picks = true }, Modifier.testTag("private")) { Icon(Icons.Rounded.Lock, "Add a private entry") }
        IconButton({ nav.to(Route.OldChats(person.id)) }, Modifier.testTag("old-chats")) { Icon(Icons.Rounded.History, "Kept chats") }
    }, bottom = { Writing(talk) }) {
        // Always here, not only when a program thinks that it is needed.
        Group { Item("In an emergency, call your local emergency number. This chat gives no medical advice.", icon = Icons.Rounded.Emergency, serious = true) }
        if (talk.lines.isEmpty() && talk.sending == null && document == null) Note("Ask what is written down for ${person.name}, or say what to log. Everything new is shown to you first, and only you save it.")
        for (entry in talk.shared) Note("This chat may read the private entry “${entry.line}”.")
        for (line in talk.lines) {
            Bubble(line.fromUser, line.text, if (line === talk.lines.last()) Modifier.onPlaced { answerTop = it.positionInParent().y.toInt() } else Modifier)
            for (card in line.cards.mapNotNull(talk.cards::get)) CardOf(card, talk) { editing = card.id }
        }
        talk.sending?.let {
            Bubble(true, it)
            LinearProgressIndicator(Modifier.fillMaxWidth().padding(horizontal = 4.dp).semantics { liveRegion = LiveRegionMode.Polite })
        }
        if (talk.reading) { Note("Reading the text on this phone …"); LinearProgressIndicator(Modifier.fillMaxWidth().padding(horizontal = 4.dp)) }
        talk.paper?.let { PaperOf(person, it, talk) }
        talk.problem?.let { Group { Item(it.title, it.text, icon = Icons.Rounded.Warning, serious = true) } }
    }
}

/** Everything that would be sent, before it is. */
@Composable
private fun PaperOf(person: Person, paper: Talk.Paper, talk: Talk) {
    if (paper.content.text.isEmpty()) return Group { Item("No text was found in “${paper.name}”. A sharper picture can help.", icon = Icons.Rounded.DocumentScanner) }
    Group { Item("Only the text below is sent, and only when you tap the button. The file itself is not sent to the chat.") }
    MainButton("Suggest entries for ${person.name}", "suggest", enabled = talk.sending == null) { talk.suggest() }
    Note("Is this the right person? You check every suggestion, and only you save it.")
    if (paper.content.left > 0) Group { Item("The document is long. Its last ${paper.content.left} pages were not read.", icon = Icons.Rounded.Warning) }
    Group("Text of “${paper.name}”") {
        SelectionContainer { Text(paper.content.text, Modifier.padding(horizontal = 16.dp, vertical = 12.dp).testTag("paper"), style = MaterialTheme.typography.bodyMedium) }
    }
}

/** Before the first use on this phone. */
@Composable
private fun Consent() {
    val model = LocalModel.current
    Page("Chat") {
        Group { Item("Ask about a record, or say what to log. The chat proposes entries, and only you save them.") }
        Group("Who can read it") {
            Item("When you use the built-in chat, the records it needs are decrypted inside a verified enclave run by Tinfoil.")
            Line()
            Item("Our server passes the messages on and cannot read them. This phone checks the enclave before anything is sent. If the check fails, the chat stops.")
        }
        Group("What it leaves out") {
            Item("Private entries stay out, unless you add one to a chat.")
            Line()
            Item("It gives no medical advice: nothing about doses, interactions, diagnoses or what a result means. It can make mistakes, so check what matters in the record itself.")
        }
        MainButton("Turn on the chat", "chat-on") { model.settings.chat = true }
    }
}

@Composable
private fun Writing(talk: Talk) = Surface(tonalElevation = 2.dp) {
    Row(Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 8.dp), Arrangement.spacedBy(8.dp), Alignment.Bottom) {
        OutlinedTextField(talk.draft, { talk.draft = it }, Modifier.weight(1f).testTag("field:Message"), label = { Text("Message") }, maxLines = 6)
        if (talk.sending != null) IconButton(talk::stop) { Icon(Icons.Rounded.Stop, "Stop") }
        else IconButton(talk::say, enabled = talk.draft.isNotBlank()) { Icon(Icons.AutoMirrored.Rounded.Send, "Send") }
    }
}

@Composable
private fun Bubble(fromUser: Boolean, text: String, modifier: Modifier = Modifier) = Box(modifier.fillMaxWidth(), if (fromUser) Alignment.CenterEnd else Alignment.CenterStart) {
    val colours = MaterialTheme.colorScheme
    Surface(Modifier.widthIn(max = 560.dp).padding(start = if (fromUser) 32.dp else 0.dp, end = if (fromUser) 0.dp else 32.dp), RoundedCornerShape(18.dp), if (fromUser) colours.primaryContainer else colours.surfaceContainerHigh) {
        SelectionContainer { Text(text, Modifier.padding(horizontal = 14.dp, vertical = 10.dp), style = MaterialTheme.typography.bodyLarge) }
    }
}

/** Everything that would be saved, and for whom. */
@Composable
private fun CardOf(card: ChatCard, talk: Talk, change: () -> Unit) = Group("${card.title} for ${card.personName}") {
    val model = LocalModel.current
    for (field in card.fields) Labelled(field.name, field.value)
    Labelled("When", card.whenText ?: "Now")
    if (card.private) Item("It will be a private entry", icon = Icons.Rounded.Lock)
    if (card.state == "open") {
        for (note in card.notes) Item(note, icon = Icons.Rounded.Warning)
        Column(Modifier.padding(horizontal = 12.dp, vertical = 8.dp), Arrangement.spacedBy(4.dp)) {
            MainButton("Save for ${card.personName}", "card-save") { talk.save(card.id) }
            Row(Modifier.fillMaxWidth(), Arrangement.SpaceBetween) {
                Box(Modifier.testTag("card-away")) { SmallButton("Do not save", about = card.title) { talk.putAway(card.id) } }
                if (model.book.form(card.type) != null) SmallButton("Change", about = card.title) { change() }
            }
        }
    } else Item(if (card.state == "saved") "Saved" else "Not saved")
}

@Composable
private fun CardForm(person: Person, card: ChatCard, talk: Talk, close: () -> Unit) {
    val model = LocalModel.current
    val form = model.book.form(card.type) ?: return
    var data by remember { mutableStateOf(card.data) }
    var time by remember { mutableStateOf<LocalDateTime?>(null) }
    Page(form.title, back = close, person = person) {
        Group { for (field in form.fields) FieldEditor(field, person, data[field.id]) { data = data.with(field.id, it) } }
        Group { OtherTime(if (card.whenText == null) "It was at another time" else "Change the time", time) { time = it } }
        MainButton("Done", "card-done") { talk.edit(card.id, data, time); close() }
        Note("Nothing is saved yet.")
    }
}

/** One entry for this one chat. The next chat does not see it. */
@Composable
private fun PickPrivate(person: Person, talk: Talk, close: () -> Unit) = Page("Add a private entry", back = close, person = person) {
    val act = rememberActor()
    Note("The one you choose can be read in this chat only.")
    Loaded(person.id, { read<RecordList>(it.records(person.id, emptyList(), true, 500u)).records.filter { one -> one.isPrivate } }) { list ->
        if (list.isEmpty()) Note("There are no private entries.") else Group {
            list.forEachIndexed { i, one -> if (i > 0) Line(); ShownItem(one) { act { talk.share(one); close() } } }
        }
    }
}

/** Everybody's chats. A kept one can be read, but not continued. */
@Composable
fun ChatsPage() {
    val model = LocalModel.current
    val nav = LocalNav.current
    val people = model.people.filter { !it.pending }
    Page("Chats", back = null) {
        Loaded(people.map { it.id }, { health -> people.associate { it.id to read<SavedChats>(health.chats(it.id)).chats } }) { kept ->
            Column(verticalArrangement = Arrangement.spacedBy(16.dp)) {
                for (person in people) Group {
                    val chats = kept[person.id].orEmpty()
                    PersonItem(person) { nav.to(Route.Record(person.id)) }
                    Line()
                    Item("New chat", icon = Icons.Rounded.Edit, tag = "new-chat:${person.name}") { nav.to(Route.Chat(person.id)) }
                    for (chat in chats.take(3)) {
                        Line()
                        val text = chat.messages.firstOrNull()?.text.orEmpty()
                        Item(if (text.length > 80) text.take(80).trimEnd() + " …" else text, Clock.moment(chat.began)) { nav.to(Route.OldChats(person.id)) }
                    }
                    Line()
                    Item("Kept chats", if (chats.isEmpty()) "No chats are kept." else "${chats.size}", icon = Icons.Rounded.History) { nav.to(Route.OldChats(person.id)) }
                }
                if (people.isEmpty()) { Blank(Icons.Rounded.PersonAdd, "Who is this record for? Add yourself or someone you care for."); AddPerson() }
            }
        }
    }
}

@Composable
fun OldChatsPage(person: Person) {
    val model = LocalModel.current
    val act = rememberActor()
    var asks by remember { mutableStateOf<String?>(null) }
    Page("Kept chats", person = person) {
        Loaded(person.id, { it.keepsChats(person.id) to read<SavedChats>(it.chats(person.id)).chats }) { (keeps, chats) ->
            Column(verticalArrangement = Arrangement.spacedBy(16.dp)) {
                if (person.canEdit) Group(note = "Without this, a chat is gone when you leave it. Kept chats are encrypted like everything else. Everyone who can read this record can read them.") {
                    Toggle("Keep new chats", keeps, enabled = !act.busy) { on -> act { model.write { it.keepChats(person.id, on) } } }
                }
                if (chats.isEmpty()) Note("No chats are kept.")
                for (chat in chats) {
                    Heading(Clock.moment(chat.began))
                    for (message in chat.messages) Bubble(message.from == "user", message.text)
                    if (person.canWrite) SmallButton("Delete this chat", serious = true, about = Clock.moment(chat.began)) { asks = chat.id }
                }
            }
        }
    }
    asks?.let { chat -> Ask("Delete this chat?", "Its text is deleted from our server and from the devices of everyone who shares this record, as soon as they sync.", "Delete", serious = true, close = { asks = null }) { model.write { it.deleteChat(person.id, chat) } } }
}
