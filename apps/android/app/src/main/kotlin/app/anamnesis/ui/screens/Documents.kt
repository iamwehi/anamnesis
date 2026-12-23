package app.anamnesis.ui.screens

import android.content.ContentResolver
import android.content.Context
import android.graphics.Bitmap
import android.net.Uri
import android.provider.OpenableColumns
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.AutoAwesome
import androidx.compose.material.icons.rounded.CameraAlt
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.Description
import androidx.compose.material.icons.rounded.UploadFile
import androidx.compose.material.icons.rounded.VisibilityOff
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import app.anamnesis.ui.kit.MainAction
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LargeFloatingActionButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.core.content.ContextCompat
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import app.anamnesis.R
import app.anamnesis.data.HealthRepository
import app.anamnesis.data.id
import app.anamnesis.data.newestFirst
import app.anamnesis.text.UiText
import app.anamnesis.text.rememberFormat
import app.anamnesis.ui.ActionModel
import app.anamnesis.ui.Load
import app.anamnesis.ui.LocalBackend
import app.anamnesis.ui.LocalNav
import app.anamnesis.ui.ScreenModel
import app.anamnesis.ui.kit.Blank
import app.anamnesis.ui.kit.ColumnPage
import app.anamnesis.ui.kit.Item
import app.anamnesis.ui.kit.ListPage
import app.anamnesis.ui.kit.Page
import app.anamnesis.ui.kit.PhotoPreview
import app.anamnesis.ui.kit.PhotoTaker
import app.anamnesis.ui.kit.SectionTitle
import app.anamnesis.ui.kit.SwitchRow
import app.anamnesis.ui.kit.TextInput
import app.anamnesis.ui.kit.WithCamera
import app.anamnesis.ui.kit.ZoomablePage
import app.anamnesis.ui.kit.cleanJpeg
import app.anamnesis.ui.kit.pages
import java.io.ByteArrayOutputStream
import java.io.IOException
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.anamnesis_core.Body
import uniffi.anamnesis_core.Collection
import uniffi.anamnesis_core.Record
import uniffi.anamnesis_core.RecordKind
import uniffi.anamnesis_ffi.ScanFile

class DocumentsModel(repo: HealthRepository) : ScreenModel<List<Record>>(repo) {
    override suspend fun load() = repo.list(RecordKind.DOCUMENT).sortedWith(newestFirst)
}

@Composable
fun DocumentsScreen() {
    val repo = LocalBackend.current.repository
    val nav = LocalNav.current
    val model = viewModel { DocumentsModel(repo) }
    val state by model.state.collectAsStateWithLifecycle()
    ListPage(
        stringResource(R.string.documents), nav::back, state, model,
        floating = { MainAction(stringResource(R.string.add_document), Icons.Rounded.Add) { nav.to("add-document") } },
    ) { documents ->
        if (documents.isEmpty()) item { Blank(Icons.Rounded.Description, stringResource(R.string.no_documents)) }
        documents.forEachIndexed { i, record ->
            item(key = record.id) {
                val format = rememberFormat()
                Item(format.title(record), i, documents.size, format.subtitle(record.body), icon = Icons.Rounded.Description) { nav.open(record) }
            }
        }
    }
}

/** The most the server accepts for one file. */
const val MAX_FILE_BYTES = 64 * 1024 * 1024

/** The most the private AI service reads for one file. Larger ones can still be kept. */
const val MAX_SCAN_BYTES = 20 * 1024 * 1024

class AddDocumentModel(private val repo: HealthRepository) : ActionModel() {
    private val _files = MutableStateFlow<List<ScanFile>>(emptyList())
    val files: StateFlow<List<ScanFile>> = _files

    fun add(file: ScanFile) = _files.update { it + file }
    fun remove(file: ScanFile) = _files.update { list -> list.filterNot { it === file } }

    fun import(resolver: ContentResolver, uris: List<Uri>) = act {
        for (uri in uris) {
            val file = withContext(Dispatchers.IO) { read(resolver, uri) }
            if (file == null) say(UiText(R.string.file_unreadable)) else add(file)
        }
    }

    private fun read(resolver: ContentResolver, uri: Uri): ScanFile? = try {
        val type = resolver.getType(uri).orEmpty()
        val name = resolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { if (it.moveToFirst()) it.getString(0) else null }
        if (type != "application/pdf" && !type.startsWith("image/")) null
        else resolver.openInputStream(uri)?.use { stream ->
            val out = ByteArrayOutputStream()
            val block = ByteArray(64 * 1024)
            while (true) {
                val read = stream.read(block)
                if (read < 0) break
                if (out.size() + read > MAX_FILE_BYTES) return null
                out.write(block, 0, read)
            }
            if (type == "application/pdf") ScanFile(name ?: "document.pdf", type, out.toByteArray())
            else cleanJpeg(out.toByteArray())?.let { ScanFile((name?.substringBeforeLast('.') ?: "picture") + ".jpg", "image/jpeg", it) }
        }
    } catch (_: IOException) {
        null
    } catch (_: SecurityException) {
        null
    }

    private fun where(sensitive: Boolean) = if (sensitive) Collection.SENSITIVE else Collection.GENERAL

    /** Reads the pages with the private AI service. Whatever it finds waits as suggestions. */
    fun scan(sensitive: Boolean, done: (document: String) -> Unit) {
        var document: String? = null
        act(done = { document?.let(done) }) {
            val outcome = repo.scan(_files.value, where(sensitive))
            LastScan.document = outcome.document
            LastScan.unreadable = outcome.unreadable
            document = outcome.document
        }
    }

    fun keep(title: String, kind: String, sensitive: Boolean, done: (String) -> Unit) {
        var id: String? = null
        act(done = { id?.let(done) }) { id = repo.attachDocument(title.trim(), kind.trim(), where(sensitive), _files.value) }
    }
}

/** Handed from the scan to the review: what could not be read. Kept in memory only. */
object LastScan {
    var document: String? = null
    var unreadable: List<String> = emptyList()
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun AddDocumentScreen() {
    val repo = LocalBackend.current.repository
    val nav = LocalNav.current
    val context = LocalContext.current
    val model = viewModel { AddDocumentModel(repo) }
    val files by model.files.collectAsStateWithLifecycle()
    val busy by model.busy.collectAsStateWithLifecycle()
    var camera by rememberSaveable { mutableStateOf(false) }
    var sensitive by rememberSaveable { mutableStateOf(false) }
    var title by rememberSaveable { mutableStateOf("") }
    var kind by rememberSaveable { mutableStateOf("") }
    val picker = rememberLauncherForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) { uris -> if (uris.isNotEmpty()) model.import(context.contentResolver, uris) }
    if (camera) return PhotoScreen({ camera = false }, model::add)
    ColumnPage(stringResource(R.string.add_document), nav::back, model) {
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            OutlinedButton({ camera = true }, enabled = !busy) {
                Icon(Icons.Rounded.CameraAlt, null, Modifier.padding(end = 8.dp))
                Text(stringResource(R.string.take_photo))
            }
            OutlinedButton({ picker.launch(arrayOf("image/*", "application/pdf")) }, enabled = !busy) {
                Icon(Icons.Rounded.UploadFile, null, Modifier.padding(end = 8.dp))
                Text(stringResource(R.string.choose_file))
            }
        }
        if (files.isEmpty()) return@ColumnPage Text(stringResource(R.string.add_document_help), style = MaterialTheme.typography.bodyMedium)
        Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
            files.forEachIndexed { i, file ->
                val name = stringResource(R.string.page_number, i + 1)
                Item(name, i, files.size, file.name, trailing = { IconButton({ model.remove(file) }) { Icon(Icons.Rounded.Close, stringResource(R.string.remove_item, name)) } })
            }
        }
        SwitchRow(stringResource(R.string.keep_sensitive), sensitive, { sensitive = it }, support = stringResource(R.string.keep_sensitive_help))
        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(stringResource(R.string.scan_title), style = MaterialTheme.typography.titleMedium)
            Text(stringResource(R.string.scan_help), style = MaterialTheme.typography.bodyMedium)
            val tooLarge = files.any { it.data.size > MAX_SCAN_BYTES }
            if (tooLarge) Text(stringResource(R.string.scan_too_large), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.error)
            Button({ model.scan(sensitive) { nav.replace("review?document=$it") } }, Modifier.fillMaxWidth(), enabled = !busy && !tooLarge) {
                if (busy) CircularProgressIndicator(Modifier.padding(end = 12.dp).size(18.dp), strokeWidth = 2.dp) else Icon(Icons.Rounded.AutoAwesome, null, Modifier.padding(end = 8.dp))
                Text(stringResource(if (busy) R.string.reading else R.string.scan))
            }
        }
        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(stringResource(R.string.keep_only), style = MaterialTheme.typography.titleMedium)
            TextInput(stringResource(R.string.field_title), title, { title = it })
            TextInput(stringResource(R.string.field_document_kind), kind, { kind = it }, help = R.string.help_document_kind)
            OutlinedButton({ model.keep(title, kind, sensitive) { nav.replace("document/$it") } }, Modifier.fillMaxWidth(), enabled = !busy && title.isNotBlank() && kind.isNotBlank()) {
                Text(stringResource(R.string.keep_without_scan))
            }
        }
    }
}

@Composable
private fun PhotoScreen(onClose: () -> Unit, onPhoto: (ScanFile) -> Unit) {
    val taker = remember { PhotoTaker() }
    val scope = rememberCoroutineScope()
    val executor = ContextCompat.getMainExecutor(LocalContext.current)
    var taken by rememberSaveable { mutableIntStateOf(0) }
    var working by remember { mutableStateOf(false) }
    BackHandler(onBack = onClose)
    fun take() {
        if (working) return
        working = true
        scope.launch {
            try {
                val photo = taker.take(executor)
                val bytes = withContext(Dispatchers.Default) { cleanJpeg(photo) } ?: throw IOException()
                taken += 1
                onPhoto(ScanFile("photo-$taken.jpg", "image/jpeg", bytes))
            } catch (e: CancellationException) {
                throw e
            } catch (_: Exception) {
                // The camera closed or failed. The person can press again.
            } finally {
                working = false
            }
        }
    }
    val title = if (taken == 0) stringResource(R.string.take_photo) else pluralStringResource(R.plurals.pages_taken, taken, taken)
    Page(title, onClose, actions = { TextButton(onClose) { Text(stringResource(R.string.done)) } }) { padding ->
        WithCamera(R.string.camera_for_documents, Modifier.padding(padding)) {
            Box(Modifier.fillMaxSize().padding(padding)) {
                PhotoPreview(taker, Modifier.fillMaxSize())
                LargeFloatingActionButton(::take, Modifier.align(Alignment.BottomCenter).padding(24.dp)) {
                    if (working) CircularProgressIndicator() else Icon(Icons.Rounded.CameraAlt, stringResource(R.string.take_photo))
                }
            }
        }
    }
}

/** Decrypts and draws the original pages. Empty when they cannot be opened, for example offline. */
class PagesModel(private val repo: HealthRepository, private val document: String?) : ActionModel() {
    private val _pages = MutableStateFlow<List<Bitmap>?>(null)
    val pages: StateFlow<List<Bitmap>?> = _pages

    fun open(context: Context) {
        if (_pages.value != null || document == null) return
        val app = context.applicationContext
        act(failed = { _pages.value = emptyList() }) {
            val files = (repo.get(document)?.body as? Body.Document)?.value?.files.orEmpty()
            _pages.value = files.flatMapIndexed { i, file -> pages(app, repo.documentFile(document, i), file.mediaType) }
        }
    }
}

@Composable
fun DocumentScreen(id: String) {
    val repo = LocalBackend.current.repository
    val nav = LocalNav.current
    val format = rememberFormat()
    val context = LocalContext.current
    val model = viewModel { RecordDetailModel(repo, id) }
    val original = viewModel(key = "pages") { PagesModel(repo, id) }
    LaunchedEffect(original) { original.open(context) }
    val pages by original.pages.collectAsStateWithLifecycle()
    val state by model.state.collectAsStateWithLifecycle()
    val data = (state as? Load.Ready)?.value
    ListPage(
        data?.let { format.title(it.record) } ?: stringResource(R.string.kind_document), nav::back, state, model,
        actions = { if (data != null) RecordMenu(data.record, remember(model) { RecordActions(repo, model) }) },
    ) { loaded ->
        if (loaded == null) {
            item { Blank(Icons.Rounded.Description, stringResource(R.string.record_gone)) }
            return@ListPage
        }
        val shown = pages
        when {
            shown == null -> item { Box(Modifier.fillMaxWidth().padding(48.dp), Alignment.Center) { CircularProgressIndicator() } }
            shown.isEmpty() -> item { Blank(Icons.Rounded.VisibilityOff, stringResource(R.string.original_unavailable)) }
            else -> shown.forEachIndexed { i, page ->
                item(key = "page-$i") { ZoomablePage(page, stringResource(R.string.page_of, i + 1, shown.size), Modifier.padding(bottom = 8.dp)) }
            }
        }
        item { SectionTitle(stringResource(R.string.details)) }
        recordBody(loaded.record.body, loaded.names)
        provenance(loaded.record, emptyList(), loaded.versions, loaded.noteAgent)
    }
}
