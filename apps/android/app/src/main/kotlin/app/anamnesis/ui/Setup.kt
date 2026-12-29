package app.anamnesis.ui

import android.Manifest
import android.app.Activity
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.Color
import android.net.Uri
import android.os.Build
import android.provider.Settings
import androidx.activity.compose.LocalActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.Image
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.AccountCircle
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.AddLink
import androidx.compose.material.icons.rounded.CheckCircle
import androidx.compose.material.icons.rounded.CreditCard
import androidx.compose.material.icons.rounded.Description
import androidx.compose.material.icons.rounded.Info
import androidx.compose.material.icons.rounded.Key
import androidx.compose.material.icons.rounded.Lock
import androidx.compose.material.icons.rounded.MonitorHeart
import androidx.compose.material.icons.rounded.Notifications
import androidx.compose.material.icons.rounded.PersonAdd
import androidx.compose.material.icons.rounded.QrCodeScanner
import androidx.compose.material.icons.rounded.Save
import androidx.compose.material.icons.rounded.Smartphone
import androidx.compose.material.icons.rounded.Visibility
import androidx.compose.material.icons.rounded.Warning
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.FilterQuality
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.core.graphics.createBitmap
import androidx.core.graphics.set
import androidx.lifecycle.compose.LifecycleResumeEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.navigation.compose.NavHost
import androidx.navigation.compose.rememberNavController
import app.anamnesis.AppModel
import app.anamnesis.data.AppList
import app.anamnesis.data.AppWish
import app.anamnesis.data.CardChoice
import app.anamnesis.data.CardLines
import app.anamnesis.data.Clock
import app.anamnesis.data.DeviceList
import app.anamnesis.data.Person
import app.anamnesis.data.Problem
import app.anamnesis.data.read
import app.anamnesis.system.Outside
import app.anamnesis.system.LocalAppLock
import app.anamnesis.system.Passkeys
import com.google.zxing.BarcodeFormat
import com.google.zxing.EncodeHintType
import com.google.zxing.qrcode.QRCodeWriter
import java.io.File
import java.time.LocalDate
import java.util.UUID
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext
import uniffi.hl_mobile.Failure
import uniffi.hl_mobile.Health
import uniffi.hl_mobile.NewDevice
import uniffi.hl_mobile.Passkey
import uniffi.hl_mobile.appRequest

// MARK: The first start

/** Three ways in. All of them end with a key that only this phone has. */
@Composable
fun Welcome() {
    val controller = rememberNavController()
    CompositionLocalProvider(LocalNav provides remember(controller) { Nav(controller) }) {
        NavHost(controller, Route.Start) {
            page<Route.Start> { StartPage() }
            page<Route.Create> { CreatePage() }
            page<Route.Pair> { PairPage() }
            page<Route.Restore> { RestorePage() }
        }
    }
}
@Composable
private fun StartPage() {
    val model = LocalModel.current
    val nav = LocalNav.current
    val passkeys = LocalPasskeys.current
    val activity = LocalActivity.current
    Page("Anamnesis", back = null) {
        Column(Modifier.fillMaxWidth().padding(vertical = 24.dp), Arrangement.spacedBy(20.dp), Alignment.CenterHorizontally) {
            Icon(Icons.Rounded.MonitorHeart, null, Modifier.size(72.dp), MaterialTheme.colorScheme.primary)
            Text("Health records for you and the people you care for", style = MaterialTheme.typography.headlineMedium, textAlign = TextAlign.Center)
            Text("Everything is encrypted on this phone. We cannot read it, and we cannot bring it back if every key is lost.", textAlign = TextAlign.Center)
            Note("It keeps records. It does not give medical advice.")
        }
        MainButton("Start a new record", "create") { nav.to(Route.Create) }
        OtherButton("Sign in with a passkey") {
            val request = model.atPlace { it.signInOptions() }
            val answer = passkeys.get(activity ?: return@OtherButton, request.options)
            model.begin { it.signIn(request, answer) }
        }
        OtherButton("Connect with another device") { nav.to(Route.Pair) }
        OtherButton("Restore from a backup") { nav.to(Route.Restore) }
    }
}

/** Some password managers give the key only when signing in. Then the person is asked a second time. */
private suspend fun Passkeys.make(model: AppModel, activity: Activity, options: suspend () -> Passkey, use: suspend (Passkey, String, String?) -> Boolean) {
    val request = options()
    val answer = create(activity, request.options)
    if (use(request, answer, null)) return
    val again = get(activity, model.atPlace { it.askAgain(request, answer) })
    if (!use(request, answer, again)) throw Problem.unsuitablePasskey
}

@Composable
private fun CreatePage() {
    val model = LocalModel.current
    val passkeys = LocalPasskeys.current
    val activity = LocalActivity.current
    Page("New record") {
        Text("A passkey opens your records", style = MaterialTheme.typography.headlineSmall)
        Text("Your fingerprint, face or screen lock uses it. With the same passkey you can open the records on a new phone.")
        Group { Item("If you lose the passkey, all your devices and the recovery file, the records are gone. Nobody can reset this, and neither can we.", icon = Icons.Rounded.Warning) }
        MainButton("Create a passkey") {
            passkeys.make(model, activity ?: return@MainButton, { model.atPlace { it.passkeyOptions() } }) { request, answer, again -> model.begin { it.createWithPasskey(request, answer, again) } }
        }
        OtherButton("Only on this phone for now", "create-local") { model.begin { it.create() } }
    }
}

/** With a backup, and the recovery file or a passkey of the account. */
@Composable
private fun RestorePage() {
    val model = LocalModel.current
    val passkeys = LocalPasskeys.current
    val activity = LocalActivity.current
    val context = LocalContext.current
    val act = rememberActor()
    var backup by remember { mutableStateOf<ByteArray?>(null) }
    var recovery by remember { mutableStateOf<ByteArray?>(null) }
    var connected by remember { mutableStateOf(true) }
    suspend fun bytes(from: Uri) = withContext(Dispatchers.IO) { context.contentResolver.openInputStream(from)?.use { it.readBytes() } } ?: throw Problem("The file cannot be read", "Please choose it again.")
    val first = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { from -> if (from != null) act { backup = bytes(from) } }
    val second = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { from -> if (from != null) act { recovery = bytes(from) } }
    Page("Restore") {
        Text("You need the backup, and the recovery file or a passkey that opens it.")
        Group {
            Item("Backup", if (backup == null) "Choose the file" else "Chosen", icon = Icons.Rounded.Save) { first.launch(arrayOf("*/*")) }
            Line()
            Item("Recovery file", if (recovery == null) "Choose the file" else "Chosen", icon = Icons.Rounded.Key) { second.launch(arrayOf("*/*")) }
            Line()
            Toggle("It was connected to our server", connected, "Then this phone connects again and gets what was written since the backup.") { connected = it }
        }
        MainButton(if (recovery == null) "Restore with a passkey" else "Restore", "restore", enabled = backup != null) {
            val file = backup ?: return@MainButton
            val key = recovery
            if (key != null) model.restore { it.restore(file, key, connected) } else {
                val request = model.atPlace { it.backupPasskeyOptions(connected) }
                val answer = passkeys.get(activity ?: return@MainButton, request.options)
                model.restore { it.restoreWithPasskey(file, request, answer, connected) }
            }
        }
    }
}

/** Shows a code that a device of the account scans. */
@Composable
private fun PairPage() {
    val model = LocalModel.current
    var device by remember { mutableStateOf<NewDevice?>(null) }
    var problem by remember { mutableStateOf<Problem?>(null) }
    var attempt by remember { mutableIntStateOf(0) }
    LaunchedEffect(attempt) {
        try {
            val new = model.atPlace { it.startPairing() }
            device = new
            repeat(150) {
                delay(2_000)
                try { if (model.begin { it.finishPairing(new) }) return@LaunchedEffect } catch (_: Failure.Offline) {}
            }
            problem = Problem("", "The code has expired.")
        } catch (e: CancellationException) { throw e } catch (e: Exception) { problem = Problem.of(e) }
    }
    Page("Connect") {
        Text("On your other device, open Settings, Devices, and choose “Add a device”. Then scan this code.")
        val now = device
        val why = problem
        if (why != null) {
            Blank(Icons.Rounded.Warning, why.text)
            MainButton("New code") { problem = null; device = null; attempt++ }
        } else if (now != null) CodeView(remember(now) { now.code() })
        Note("The code works once, for five minutes. Whoever scans it with their own device gets this phone into their account, so show it to nobody else.")
    }
    KeepScreenOn()
}
@Composable
private fun KeepScreenOn() {
    val view = androidx.compose.ui.platform.LocalView.current
    androidx.compose.runtime.DisposableEffect(view) { view.keepScreenOn = true; onDispose { view.keepScreenOn = false } }
}

/** A QR code, and the same as text. */
@Composable
fun CodeView(code: String) {
    var asText by remember { mutableStateOf(false) }
    val picture = remember(code) { qr(code) }
    Column(Modifier.fillMaxWidth(), Arrangement.spacedBy(8.dp), Alignment.CenterHorizontally) {
        Image(picture.asImageBitmap(), "Code to scan", Modifier.widthIn(max = 280.dp).fillMaxWidth().aspectRatio(1f), filterQuality = FilterQuality.None)
        SmallButton(if (asText) "Hide the text" else "Show it as text") { asText = !asText }
        if (asText) SelectionContainer { Text(code, fontFamily = FontFamily.Monospace, style = MaterialTheme.typography.bodySmall) }
    }
}
private fun qr(text: String): Bitmap {
    val code = QRCodeWriter().encode(text, BarcodeFormat.QR_CODE, 0, 0, mapOf(EncodeHintType.MARGIN to 3))
    val picture = createBitmap(code.width, code.height)
    for (x in 0 until code.width) for (y in 0 until code.height) picture[x, y] = if (code[x, y]) Color.BLACK else Color.WHITE
    return picture
}
/** Scans a code, or takes it as text. */
@Composable
private fun CodeEntry(explanation: String, action: String, leaves: Boolean = true, use: suspend (String) -> Unit) {
    val nav = LocalNav.current
    var text by remember { mutableStateOf("") }
    var scans by remember { mutableStateOf(false) }
    Text(explanation)
    if (scans) {
        WithCamera("The camera is needed to scan the code. You can also type it.") { QrScanner(Modifier.fillMaxWidth().aspectRatio(1f)) { text = it; scans = false } }
        OtherButton("Back") { scans = false }
    } else {
        Group { Item("Scan the code", icon = Icons.Rounded.QrCodeScanner) { scans = true }; TextLine("Or type it", text) { text = it } }
        MainButton(action, "use-code", enabled = text.isNotBlank()) { use(text.trim()); if (leaves) nav.back() }
    }
}

// MARK: Sharing

fun roleName(role: String) = when (role) {
    "owner" -> "Owner: may do everything, also share"
    "editor" -> "Editor: may write and correct everything"
    "logger" -> "Logger: may log doses, symptoms and notes"
    "viewer" -> "Viewer: may only read"
    else -> role
}
private val roles = listOf("viewer", "logger", "editor", "owner")

@Composable
fun SharingPage(person: Person) {
    val model = LocalModel.current
    val nav = LocalNav.current
    var role by remember { mutableStateOf("logger") }
    var naming by remember { mutableStateOf<String?>(null) }
    var removes by remember { mutableStateOf<String?>(null) }
    var leaves by remember { mutableStateOf(false) }
    var deletes by remember { mutableStateOf(false) }
    var makesOwner by remember { mutableStateOf<String?>(null) }
    Page("Sharing", person = person) {
        if (model.status?.server == null) Connect()
        Group("Who can open this record", "Everyone here can see all the others, their roles and who wrote what.") {
            person.members.forEachIndexed { i, member ->
                if (i > 0) Line()
                val name = if (member.me) "Me" else model.name(member.account)
                if (member.me) Item(name, roleName(member.role))
                else {
                    val act = rememberActor()
                    if (person.isOwner) Choice(name, member.role, roles.map { it to roleName(it) }, true) { new -> if (new == "owner") makesOwner = member.account else if (new != member.role) act { model.write { it.setRole(person.id, member.account, new) } } }
                    else Item(name, roleName(member.role))
                    Row(Modifier.fillMaxWidth(), Arrangement.End) {
                        SmallButton("Name", about = name) { naming = member.account }
                        if (person.isOwner) SmallButton("Remove", serious = true, about = name) { removes = member.account }
                    }
                }
            }
        }
        if (person.isOwner && model.status?.server != null) Group("Invite someone", "They find their code in Settings, Account.") {
            Choice("The new person may", role, roles.map { it to roleName(it) }, true) { role = it }
            Line()
            Item("Enter their code", icon = Icons.Rounded.PersonAdd, tag = "invite") { nav.to(Route.Invite(person.id, role)) }
        }
        Loaded(person.id, { read<AppList>(it.apps(person.id)) }) { list ->
            val connects = person.canEdit && model.status?.server != null
            if (list.apps.isNotEmpty() || connects) Group("Connected apps") {
                for (one in list.apps) {
                    Item(one.name, (if (one.write) "Reads and adds: " else "Reads: ") + one.collections.joinToString() + one.lastDay?.let { "\nUntil ${Clock.day(it)}" }.orEmpty())
                    if (person.canEdit) SmallButton("Disconnect", serious = true, about = one.name) { model.write { it.revokeApp(person.id, one.id) } }
                    Line()
                }
                if (connects) Item("Connect an app", "Another app can read a part of this record", icon = Icons.Rounded.AddLink, tag = "connect-app") { nav.to(Route.ConnectApp(person.id)) }
            }
        }
        if (person.members.size > 1) { OtherButton("Leave this record", serious = true) { leaves = true }; Note("To hand it over, make someone else an owner first.") }
        if (person.isOwner && person.members.count { it.role == "owner" } == 1) OtherButton("Delete this record", "delete-record", serious = true) { deletes = true }
    }
    naming?.let { NameDialog(it) { naming = null } }
    removes?.let { account -> Ask("Remove ${model.name(account)} from the record of ${person.name}?", "They cannot read anything new. What they have seen already, they may keep.", "Remove", serious = true, close = { removes = null }) { model.write { it.removeMember(person.id, account) } } }
    makesOwner?.let { account -> Ask("Make ${model.name(account)} an owner?", "An owner can remove everybody else, also you.", "Make them an owner", serious = true, close = { makesOwner = null }) { model.write { it.setRole(person.id, account, "owner") } } }
    if (deletes) Ask("Delete the record of ${person.name}?", "It is deleted for good, here and on the server, for everybody it is shared with. Nobody can bring it back.", "Delete this record", serious = true, close = { deletes = false }) { model.write { it.deleteRecord(person.id) } }
    if (leaves) Ask("Leave the record of ${person.name}?", "You can no longer open it afterwards.", "Leave", serious = true, close = { leaves = false }) { model.write { it.leave(person.id) } }
}
@Composable
fun InvitePage(person: Person, role: String) {
    val model = LocalModel.current
    Page("Invite someone", person = person) {
        Group { Labelled("The new person", roleName(role)) }
        CodeEntry("Scan the account code of the person who gets access to the record of ${person.name}.", "Give access") { code -> model.write { it.share(person.id, code, role) } }
    }
}
/** First the link, then whose record, then what the app gets. Whatever gives more is off until the user turns it on. */
@Composable
fun ConnectAppPage(from: String?) {
    val model = LocalModel.current
    val nav = LocalNav.current
    DisposableEffect(Unit) { onDispose { model.appLink = null } }
    Page("Connect an app") {
        val link = model.appLink
        // A link that comes from outside while this page is open is another question, so nobody is chosen for it.
        var entered by remember { mutableStateOf<String?>(null) }
        val wish = remember(link) { link?.let { runCatching { read<AppWish>(appRequest(it)) } } }
        val found = wish?.getOrNull()
        if (link == null || found == null) {
            if (wish != null) Group { Item("This is not the link of an app", icon = Icons.Rounded.Warning) }
            CodeEntry("Scan the code that the other app shows, or paste its link. Get it from the app itself.", "Go on", leaves = false) { entered = it; model.appLink = it }
            return@Page
        }
        var person by remember(link) { mutableStateOf(from.takeIf { link == entered }) }
        var given by remember(link) { mutableStateOf(found.collections.filter { !it.private }.map { it.id }.toSet()) }
        var history by remember(link) { mutableStateOf(false) }
        var write by remember(link) { mutableStateOf(false) }
        var days by remember(link) { mutableStateOf("30") }
        Group { Item("It calls itself “${found.name}”", "Nobody has checked this name. Go on only if you just opened this app yourself.", icon = Icons.Rounded.Warning) }
        // Nobody is chosen in advance.
        Group("Whose record") { for (one in model.people.filter { it.canEdit }) PersonItem(one, chosen = person == one.id) { person = one.id } }
        Group("What it may read") { for (part in found.collections) Toggle(part.title, part.id in given) { on -> given = if (on) given + part.id else given - part.id } }
        Group(note = "The makers of the app can see what it reads.") {
            Toggle("Also what was written before", history) { history = it }
            if (found.write) Toggle("It may add entries", write, "They carry its name.") { write = it }
            Choice("How long", days, listOf("7" to "7 days", "30" to "30 days", "90" to "90 days", "365" to "1 year"), true) { days = it }
        }
        val name = person?.let { model.person(it) }?.name
        MainButton(name?.let { "Connect to $it" } ?: "Choose whose record", "connect", enabled = name != null && given.isNotEmpty()) {
            val whose = person ?: return@MainButton
            val last = LocalDate.now().plusDays(days.toLong()).toString()
            model.write { it.connectApp(whose, link, given.toList(), write, history, last) }
            nav.back()
        }
    }
}
/** A name for an account or a device. */
@Composable
private fun NameDialog(key: String, close: () -> Unit) {
    val model = LocalModel.current
    var name by remember { mutableStateOf(model.names[key].orEmpty()) }
    Ask("Name", "Only this phone knows this name.", "Save", close = close, field = { TextLine("Name", name) { name = it } }) { model.write { it.setName(key, name) } }
}
@Composable
private fun Connect() {
    val model = LocalModel.current
    Group { Item("This record is only on this phone.", "Connect to the server to use other devices or to share. It gets only encrypted data.") }
    MainButton("Connect") { model.connect() }
}

// MARK: Settings

@Composable
fun SettingsPage() {
    val model = LocalModel.current
    val nav = LocalNav.current
    Page("Settings", back = null) {
        Group {
            Item("Account and server", icon = Icons.Rounded.AccountCircle) { nav.to(Route.Account) }
            Line()
            Item("Backup and recovery", "Not backed up".takeIf { model.status?.backedUp == false }, icon = Icons.Rounded.Save) { nav.to(Route.Backup) }
            Line()
            Item("Devices", icon = Icons.Rounded.Smartphone) { nav.to(Route.Devices) }
        }
        Group {
            Item("Reminders", icon = Icons.Rounded.Notifications) { nav.to(Route.Reminders) }
            Line()
            Item("Emergency card", icon = Icons.Rounded.CreditCard) { nav.to(Route.Card) }
            Line()
            Item("App lock", icon = Icons.Rounded.Lock) { nav.to(Route.Lock) }
        }
        Group { Item("About", icon = Icons.Rounded.Info) { nav.to(Route.About) } }
        Note("This app keeps records. It does not give medical advice. It has no advertising and does not track you.")
    }
}

@Composable
fun EraseButton() {
    val model = LocalModel.current
    var asks by remember { mutableStateOf(false) }
    OtherButton("Clear this phone", serious = true) { asks = true }
    if (asks) Ask(
        "Clear the records on this phone?",
        if (model.status?.backedUp == true) "Changes that were not sent are lost. You can open the rest again with your passkey, another device, or a backup and your recovery file."
        else "This phone has the only key. Without it nobody can ever open these records again, and neither can we.",
        "Clear this phone", serious = true, close = { asks = false },
    ) { model.erase() }
}

@Composable
private fun DeleteAccountButton() {
    val model = LocalModel.current
    var asks by remember { mutableStateOf(false) }
    OtherButton("Delete my account", "delete-account", serious = true) { asks = true }
    if (asks) Ask("Delete your account?", "Your account and all your records are deleted for good, on the server and on this phone. Nobody can bring them back.", "Delete everything", serious = true, close = { asks = false }) { model.deleteAccount() }
}

@Composable
fun AccountPage() {
    val model = LocalModel.current
    Page("Account and server") {
        Heading("My account code")
        if (model.account.isNotEmpty()) CodeView(model.account)
        Note("Someone who wants to share a record with you scans this. It opens nothing by itself.")
        val status = model.status
        val server = status?.server
        if (server == null) Connect() else {
            Group("Server") {
                Labelled("Address", server)
                Labelled("Waiting to be sent", "${status.unsent}")
                model.syncProblem?.let { Item(it.text) }
            }
            OtherButton("Sync now") { model.syncNow() }
        }
        EraseButton()
        if (server != null) DeleteAccountButton()
    }
}

@Composable
fun DevicesPage() {
    val model = LocalModel.current
    val nav = LocalNav.current
    val lock = LocalAppLock.current
    var naming by remember { mutableStateOf<String?>(null) }
    var removes by remember { mutableStateOf<Pair<String, String>?>(null) }
    Page("Devices") {
        Loaded(Unit, { read<DeviceList>(it.devices()) }) { list ->
            Group(note = "Each of them can open all your records.") {
                list.devices.forEachIndexed { i, device ->
                    if (i > 0) Line()
                    val icon = when (device.kind) { "passkey" -> Icons.Rounded.Key; "recovery" -> Icons.Rounded.Description; else -> Icons.Rounded.Smartphone }
                    val name = model.names[device.id] ?: device.label
                    Item(name, "This phone".takeIf { device.`this` }, icon = icon)
                    Row(Modifier.fillMaxWidth(), Arrangement.End) {
                        SmallButton("Name", about = name) { naming = device.id }
                        if (!device.`this`) SmallButton("Remove", serious = true, about = name) { removes = device.id to name }
                    }
                }
            }
        }
        if (model.status?.server == null) Connect() else Group { Item("Add a device", icon = Icons.Rounded.Add, tag = "add-device") { nav.to(Route.AddDevice) } }
    }
    naming?.let { NameDialog(it) { naming = null } }
    removes?.let { (id, name) ->
        Ask("Remove “$name”?", "It cannot open anything new. What it has stored stays on it.", "Remove", serious = true, close = { removes = null }) {
            if (lock?.confirm("Remove this device") != false) model.write { it.removeDevice(id) }
        }
    }
}
@Composable
fun AddDevicePage() {
    val model = LocalModel.current
    val lock = LocalAppLock.current
    Page("Add a device") {
        CodeEntry("On the new device choose “Connect with another device” and scan the code that it shows. Only do this with a device that you are holding yourself: it can open all your records.", "Let it in") { code ->
            // Whoever borrows an unlocked phone must not be able to add their own.
            if (lock?.confirm("Let the new device in") == false) throw CancellationException()
            model.write { it.approveDevice(code) }
        }
    }
}

@Composable
fun BackupPage() {
    val model = LocalModel.current
    val lock = LocalAppLock.current
    val context = LocalContext.current
    val passkeys = LocalPasskeys.current
    val activity = LocalActivity.current
    val act = rememberActor()
    var asks by remember { mutableStateOf(false) }
    // The file counts only when it can be read back from where the person put it. It is never written to this phone.
    val recovery = rememberLauncherForActivityResult(ActivityResultContracts.CreateDocument("application/octet-stream")) { to ->
        if (to != null) act {
            writeTo(context, to, model.load { it.newRecovery() })
            val stored = withContext(Dispatchers.IO) { context.contentResolver.openInputStream(to)?.use { it.readBytes() } } ?: throw Problem("The file cannot be read", "Please choose another place.")
            model.write { it.addRecovery(stored) }
        }
    }
    // The core writes a file, the person has chosen where it goes, and nothing stays here.
    val backup = rememberLauncherForActivityResult(ActivityResultContracts.CreateDocument("application/octet-stream")) { to ->
        if (to != null) act {
            val folder = File(context.noBackupFilesDir, "out-${UUID.randomUUID()}")
            try {
                withContext(Dispatchers.IO) { folder.mkdirs() }
                val file = File(folder, "file")
                model.load { it.saveBackup(file.path) }
                writeTo(context, to, withContext(Dispatchers.IO) { file.readBytes() })
            } finally { folder.deleteRecursively() }
        }
    }
    Page("Backup and recovery") {
        val safe = model.status?.backedUp == true
        Group { Item(if (safe) "Backed up" else "Not backed up", "You are safe with two keys that you cannot lose together: a passkey and a second device, passkeys from two providers, or one of them and a recovery file.", icon = if (safe) Icons.Rounded.CheckCircle else Icons.Rounded.Warning) }
        if (model.status?.server == null) Connect()
        else MainButton("Add a passkey") {
            passkeys.make(model, activity ?: return@MainButton, { model.load { it.passkeyOptions() } }) { request, answer, again -> model.write { it.addPasskey(request, answer, again) } }
        }
        OtherButton("Save a recovery file") { asks = true }
        Note("Whoever has this file and a copy of your data can open everything. Keep it away from the backup, for example on a stick in a drawer.")
        OtherButton("Save a backup") { backup.launch("backup.hlbackup") }
        Note("It is encrypted and useless without one of your keys.")
        Note("If every key is lost, the records are gone. Nobody can bring them back, and neither can we.")
    }
    if (asks) Ask("Save a file that can open everything?", "Do not store it next to a backup.", "Save the recovery file", close = { asks = false }) { if (lock?.confirm("Save the recovery file") != false) recovery.launch("recovery.json") }
}

@Composable
fun RemindersPage() {
    val model = LocalModel.current
    val outside = LocalOutside.current
    val context = LocalContext.current
    val act = rememberActor()
    var allowed by remember { mutableStateOf(outside.mayNotify()) }
    var exact by remember { mutableStateOf(outside.mayBeExact()) }
    val on = remember { mutableStateMapOf<String, Boolean>() }
    LaunchedEffect(model.revision) { for (person in model.people) if (!person.pending) model.orShow { load { it.remindsOf(person.id) } }?.let { on[person.id] = it } }
    LifecycleResumeEffect(Unit) {
        val before = exact
        allowed = outside.mayNotify(); exact = outside.mayBeExact()
        if (exact != before) act { model.refresh() }
        onPauseOrDispose {}
    }
    fun settings(action: String, change: Intent.() -> Unit) = context.startActivity(Intent(action).apply(change))
    val notifications = { settings(Settings.ACTION_APP_NOTIFICATION_SETTINGS) { putExtra(Settings.EXTRA_APP_PACKAGE, context.packageName) } }
    val ask = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { allowed = outside.mayNotify(); if (!it) notifications() }
    Page("Reminders") {
        if (!allowed) {
            MainButton("Allow notifications") { if (Build.VERSION.SDK_INT >= 33) ask.launch(Manifest.permission.POST_NOTIFICATIONS) else notifications() }
            Note("Without them this phone cannot remind you.")
        }
        if (!exact && Build.VERSION.SDK_INT >= 31) {
            Group { Item("Reminders can come late", "Android may delay them by some minutes. Allow “Alarms & reminders” to get them on time.", icon = Icons.Rounded.Warning) }
            OtherButton("Allow exact alarms") { settings(Settings.ACTION_REQUEST_SCHEDULE_EXACT_ALARM) { data = Uri.fromParts("package", context.packageName, null) } }
        }
        Group("Remind me of the doses of", "Reminders come from this phone and work offline. Open the app now and then, so that new ones are planned.") {
            for (person in model.people.filter { !it.pending }) Toggle(person.name, on[person.id] ?: true) { new -> act { model.write { it.setReminders(person.id, new) } } }
        }
        Group(note = "Off: the lock screen shows only the person and the time.") {
            Toggle("Name the medicines", model.settings.namesMedicines) { model.settings.namesMedicines = it; act { model.refresh() } }
        }
    }
}

/** Off until the user has picked every single line. */
@Composable
fun CardPage() {
    val model = LocalModel.current
    val act = rememberActor()
    val choice = model.card
    fun save(new: CardChoice?) = act { model.chooseCard(new) }
    Page("Emergency card") {
        Group { Item("Anyone who holds this phone can read the lines you pick, even when it is locked.", "Pick the lines here. Then turn on the lock screen below, or add the widget “Emergency card”.", icon = Icons.Rounded.Visibility) }
        Group("Whose card") { for (person in model.people.filter { !it.pending }) PersonItem(person, chosen = person.id == choice?.person) { if (person.id != choice?.person) save(CardChoice(person.id)) } }
        val person = choice?.let { model.person(it.person) }
        if (choice != null && person != null) {
            Loaded(choice.person, { read<CardLines>(it.card(choice.person)) }) { all ->
                Group("On the card", "What you do not pick is not on the card, and the card does not say that something is left out. Private entries are never offered.") {
                    Toggle("Name: ${person.name}", choice.showsName) { save(choice.copy(showsName = it)) }
                    for (line in all.lines) Toggle(line.text, line.id in choice.lines, Outside.sectionName(line.section)) { save(choice.copy(lines = if (it) choice.lines + line.id else choice.lines - line.id)) }
                }
            }
            Group(note = if (LocalOutside.current.mayNotify()) "A silent notification that stays on the lock screen." else "Notifications are off, so it cannot appear there. Allow them in Settings, Reminders.") { Toggle("Show it on the lock screen", choice.onLockScreen, enabled = choice.lines.isNotEmpty()) { save(choice.copy(onLockScreen = it)) } }
            OtherButton("Turn the card off", serious = true) { model.chooseCard(null) }
        }
    }
}

@Composable
fun LockPage() {
    val model = LocalModel.current
    val lock = LocalAppLock.current
    val act = rememberActor()
    val on by model.settings.appLock.collectAsStateWithLifecycle()
    val available = lock?.available() == true
    Page("App lock") {
        Group(note = if (available) "Asks when you come back after a minute." else "Set a screen lock for your phone first. It also protects your records.") {
            // Turning the lock off needs the same check as opening it.
            Toggle("Lock with fingerprint, face or screen lock", on, enabled = available) { new -> act { if (lock?.ask("App lock") == true) model.settings.setAppLock(new) } }
        }
    }
}

@Composable
fun AboutPage() = Page("About") {
    Group { Item("This app keeps health records. It shows what people wrote down. It does not check doses, warn about interactions or say what a result means. Ask a doctor or pharmacist about that.") }
    Group { Item("Everything is encrypted on this phone before it leaves it. The server stores what it cannot read.") }
    Group { Item("We cannot read your health records. When you use the built-in chat, the records it needs are decrypted inside a verified enclave run by Tinfoil. When you connect another AI, that AI's provider sees what it reads.") }
}
