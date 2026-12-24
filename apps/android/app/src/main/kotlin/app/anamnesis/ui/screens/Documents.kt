package app.anamnesis.ui.screens

import android.content.Context
import android.graphics.Bitmap
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Description
import androidx.compose.material.icons.rounded.VisibilityOff
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import app.anamnesis.R
import app.anamnesis.data.HealthRepository
import app.anamnesis.data.id
import app.anamnesis.text.rememberFormat
import app.anamnesis.ui.ActionModel
import app.anamnesis.ui.Load
import app.anamnesis.ui.LocalBackend
import app.anamnesis.ui.LocalNav
import app.anamnesis.ui.kit.Blank
import app.anamnesis.ui.kit.ListPage
import app.anamnesis.ui.kit.SectionTitle
import app.anamnesis.ui.kit.ZoomablePage
import app.anamnesis.ui.kit.pages
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import uniffi.anamnesis_core.Body
import uniffi.anamnesis_core.Record

/** Decrypts and draws the original pages. Empty when they cannot be opened, for example offline. */
class PagesModel(private val repo: HealthRepository, private val document: String?, /** To see an entry that does not count, instead of the document. */ private val late: Record? = null) : ActionModel() {
    private val _pages = MutableStateFlow<List<Bitmap>?>(null)
    val pages: StateFlow<List<Bitmap>?> = _pages

    fun open(context: Context) {
        if (_pages.value != null || document == null) return
        val app = context.applicationContext
        act(failed = { _pages.value = emptyList() }) {
            val files = ((late ?: repo.get(document))?.body as? Body.Document)?.value?.files.orEmpty()
            _pages.value = files.flatMapIndexed { i, file -> pages(app, late?.let { repo.lateEntryFile(it.envelope.versionId, i) } ?: repo.documentFile(document, i), file.mediaType) }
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
