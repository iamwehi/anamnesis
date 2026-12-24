package app.anamnesis.ui.screens

import android.content.ContentResolver
import android.graphics.Bitmap
import android.net.Uri
import android.provider.OpenableColumns
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.*
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Lock
import androidx.compose.material.icons.rounded.Warning
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.core.content.ContextCompat
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import app.anamnesis.R
import app.anamnesis.data.HealthRepository
import app.anamnesis.text.UiText
import app.anamnesis.text.resolve
import app.anamnesis.text.rememberFormat
import app.anamnesis.ui.ActionModel
import app.anamnesis.ui.LocalBackend
import app.anamnesis.ui.LocalNav
import app.anamnesis.ui.kit.ColumnPage
import app.anamnesis.ui.kit.MainButton
import app.anamnesis.ui.kit.Notice
import app.anamnesis.ui.kit.OtherButton
import app.anamnesis.ui.kit.Page
import app.anamnesis.ui.kit.PhotoPreview
import app.anamnesis.ui.kit.PhotoTaker
import app.anamnesis.ui.kit.SwitchRow
import app.anamnesis.ui.kit.WithCamera
import app.anamnesis.ui.kit.ZoomablePage
import app.anamnesis.ui.kit.cleanJpeg
import app.anamnesis.ui.kit.pages
import java.io.ByteArrayOutputStream
import java.io.IOException
import java.time.LocalDate
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.anamnesis_core.Collection
import uniffi.anamnesis_ffi.ScanFile

/** The most the server accepts for one file. */
const val MAX_FILE_BYTES = 64 * 1024 * 1024

/** The most the private AI service reads for one file. Larger ones can still be kept. */
const val MAX_SCAN_BYTES = 20 * 1024 * 1024

class ScanModel(private val repo: HealthRepository) : ActionModel() {
    private val _files = MutableStateFlow<List<ScanFile>>(emptyList())
    val files: StateFlow<List<ScanFile>> = _files
    private val _reading = MutableStateFlow(false)
    val reading: StateFlow<Boolean> = _reading
    /** Why the pages were not read. Stays on the page, because a short message is easily missed. */
    private val _problem = MutableStateFlow<UiText?>(null)
    val problem: StateFlow<UiText?> = _problem

    fun add(file: ScanFile) = _files.update { it + file }
    fun removeLast() = _files.update { it.dropLast(1) }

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

    /** Reads the pages with the private AI service. Whatever it finds waits until the person has seen it. */
    fun read(sensitive: Boolean, done: (document: String) -> Unit) {
        var document: String? = null
        if (busy.value) return
        _reading.value = true
        _problem.value = null
        act(done = { document?.let(done) }, failed = { _reading.value = false; _problem.value = describe(it); messageShown() }) {
            val outcome = repo.scan(_files.value, where(sensitive))
            LastScan.document = outcome.document
            LastScan.unreadable = outcome.unreadable
            document = outcome.document
        }
    }

    fun keep(title: String, kind: String, sensitive: Boolean, done: (String) -> Unit) {
        var id: String? = null
        act(done = { id?.let(done) }) { id = repo.attachDocument(title, kind, where(sensitive), _files.value) }
    }
}

/** Handed from the scan to the page with the results: what could not be read. Kept in memory only. */
object LastScan {
    var document: String? = null
    var unreadable: List<String> = emptyList()
}

/** Opens the camera at once. After each photo the person sees whether it can be read. */
@Composable
fun ScanScreen() {
    val repo = LocalBackend.current.repository
    val nav = LocalNav.current
    val context = LocalContext.current
    val model = viewModel { ScanModel(repo) }
    val files by model.files.collectAsStateWithLifecycle()
    val reading by model.reading.collectAsStateWithLifecycle()
    var camera by rememberSaveable { mutableStateOf(true) }
    val picker = rememberLauncherForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) { uris ->
        if (uris.isNotEmpty()) { camera = false; model.import(context.contentResolver, uris) }
    }
    when {
        reading -> Reading(model)
        camera || files.isEmpty() -> CameraPage(model, { if (files.isEmpty()) nav.back() else camera = false }, { picker.launch(arrayOf("image/*", "application/pdf")) }) { model.add(it); camera = false }
        else -> PagesPage(model, files, onMore = { camera = true }, onAgain = { model.removeLast(); camera = true })
    }
}

@Composable
private fun Reading(model: ScanModel) = Page(stringResource(R.string.scan_document), null, model) { padding ->
    BackHandler {}
    Column(Modifier.fillMaxSize().padding(padding).padding(32.dp).semantics { liveRegion = LiveRegionMode.Polite }, Arrangement.spacedBy(24.dp, Alignment.CenterVertically), Alignment.CenterHorizontally) {
        CircularProgressIndicator(Modifier.size(64.dp))
        Text(stringResource(R.string.reading), style = MaterialTheme.typography.headlineSmall)
        Text(stringResource(R.string.reading_help), style = MaterialTheme.typography.bodyLarge)
    }
}

@Composable
private fun CameraPage(model: ScanModel, onClose: () -> Unit, onChoose: () -> Unit, onPhoto: (ScanFile) -> Unit) {
    val sample = LocalBackend.current.samplePaper
    val taker = remember { PhotoTaker() }
    val scope = rememberCoroutineScope()
    val executor = ContextCompat.getMainExecutor(LocalContext.current)
    val busy by model.busy.collectAsStateWithLifecycle()
    var working by remember { mutableStateOf(false) }
    BackHandler(onBack = onClose)
    fun take() {
        if (working) return
        working = true
        scope.launch {
            try {
                val photo = taker.take(executor)
                val bytes = withContext(Dispatchers.Default) { cleanJpeg(photo) } ?: throw IOException()
                onPhoto(ScanFile("photo.jpg", "image/jpeg", bytes))
            } catch (e: CancellationException) {
                throw e
            } catch (_: Exception) {
                model.say(UiText(R.string.photo_failed))
            } finally {
                working = false
            }
        }
    }
    Page(stringResource(R.string.scan_document), onClose, model) { padding ->
        Column(Modifier.fillMaxSize().padding(padding), horizontalAlignment = Alignment.CenterHorizontally) {
            Box(Modifier.weight(1f).fillMaxWidth()) {
                WithCamera(R.string.camera_for_documents) {
                    Column(horizontalAlignment = Alignment.CenterHorizontally) {
                        PhotoPreview(taker, Modifier.weight(1f).fillMaxWidth())
                        Column(Modifier.widthIn(max = 720.dp).padding(16.dp, 16.dp, 16.dp, 0.dp)) { MainButton(stringResource(R.string.take_photo), working, onClick = ::take) }
                    }
                }
            }
            Column(Modifier.widthIn(max = 720.dp).padding(16.dp, 12.dp, 16.dp, 16.dp), Arrangement.spacedBy(12.dp)) {
                OtherButton(stringResource(R.string.choose_file), !busy && !working, onChoose)
                if (sample != null) OtherButton(stringResource(R.string.sample_paper)) { onPhoto(sample()) }
            }
        }
    }
}

@Composable
private fun PagesPage(model: ScanModel, files: List<ScanFile>, onMore: () -> Unit, onAgain: () -> Unit) {
    val nav = LocalNav.current
    val context = LocalContext.current
    val format = rememberFormat()
    val busy by model.busy.collectAsStateWithLifecycle()
    var sensitive by rememberSaveable { mutableStateOf(false) }
    val pictures by produceState<List<Bitmap>?>(null, files) {
        value = try { files.flatMap { pages(context, it.data, it.mediaType) } } catch (e: CancellationException) { throw e } catch (_: Exception) { emptyList() }
    }
    val tooLarge = files.any { it.data.size > MAX_SCAN_BYTES }
    BackHandler(onBack = onAgain)
    val problem by model.problem.collectAsStateWithLifecycle()
    ColumnPage(stringResource(R.string.can_you_read_it), onAgain, model) {
        problem?.let { Notice(it.resolve() + "\n" + stringResource(R.string.not_read_help), Icons.Rounded.Warning, title = stringResource(R.string.not_read), serious = true) }
        val shown = pictures
        if (shown == null) Box(Modifier.fillMaxWidth().padding(48.dp), Alignment.Center) { CircularProgressIndicator() }
        else shown.forEachIndexed { i, page -> ZoomablePage(page, stringResource(R.string.page_of, i + 1, shown.size)) }
        if (tooLarge) Notice(stringResource(R.string.scan_too_large), Icons.Rounded.Warning, serious = true)
        MainButton(stringResource(R.string.read_it), busy, enabled = !tooLarge) { model.read(sensitive) { nav.replace("found?document=$it") } }
        Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            Icon(Icons.Rounded.Lock, null, tint = MaterialTheme.colorScheme.onSurfaceVariant)
            Text(stringResource(R.string.scan_help), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        OtherButton(stringResource(R.string.add_page), !busy, onMore)
        OtherButton(stringResource(R.string.photo_again), !busy, onAgain)
        SwitchRow(stringResource(R.string.keep_sensitive), sensitive, { sensitive = it }, support = stringResource(R.string.keep_sensitive_help))
        val title = stringResource(R.string.document_from, format.day(LocalDate.now()))
        val kind = stringResource(R.string.kind_document)
        TextButton({ model.keep(title, kind, sensitive) { nav.replace("document/$it") } }, Modifier.fillMaxWidth().heightIn(min = 56.dp), enabled = !busy) { Text(stringResource(R.string.keep_only)) }
    }
}
