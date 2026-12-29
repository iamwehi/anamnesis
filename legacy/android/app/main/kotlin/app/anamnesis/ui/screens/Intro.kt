package app.anamnesis.ui.screens

import androidx.compose.ui.platform.LocalDensity
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.pager.HorizontalPager
import androidx.compose.foundation.pager.rememberPagerState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.CheckCircle
import androidx.compose.material.icons.rounded.Description
import androidx.compose.material.icons.rounded.DocumentScanner
import androidx.compose.material.icons.rounded.Event
import androidx.compose.material.icons.rounded.Fingerprint
import androidx.compose.material.icons.rounded.Lock
import androidx.compose.material.icons.rounded.Medication
import androidx.compose.material.icons.rounded.MoreVert
import androidx.compose.material.icons.rounded.Science
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import app.anamnesis.R
import app.anamnesis.ui.LocalBackend
import app.anamnesis.ui.kit.ColumnPage
import app.anamnesis.ui.kit.MainButton
import app.anamnesis.ui.kit.OtherButton
import app.anamnesis.ui.kit.Page

private enum class Slide(val title: Int, val text: Int, val picture: @Composable () -> Unit) {
    SCAN(R.string.intro_scan, R.string.intro_scan_text, { ScanPicture() }),
    ASK(R.string.intro_ask, R.string.intro_ask_text, { AskPicture() }),
    PRIVATE(R.string.intro_private, R.string.intro_private_text, { PrivatePicture() }),
}

/** What the app does, before it asks for anything. Both ways in are on every page. */
@Composable
fun Intro(server: String, model: OnboardingModel, busy: Boolean, onCreate: () -> Unit, onSignIn: () -> Unit) {
    val demo = LocalBackend.current.isDemo
    var changing by rememberSaveable { mutableStateOf(false) }
    var menu by remember { mutableStateOf(false) }
    val pager = rememberPagerState { Slide.entries.size }
    Page(
        stringResource(R.string.app_name), null, model,
        actions = {
            if (!demo) {
                IconButton({ menu = true }, enabled = !busy) { Icon(Icons.Rounded.MoreVert, stringResource(R.string.more)) }
                DropdownMenu(menu, { menu = false }) { DropdownMenuItem({ Text(stringResource(R.string.server_line, server)) }, { menu = false; changing = true }) }
            }
        },
    ) { padding ->
        Column(Modifier.fillMaxSize().padding(padding), horizontalAlignment = Alignment.CenterHorizontally) {
            HorizontalPager(pager, Modifier.weight(1f).widthIn(max = 720.dp)) { i ->
                val slide = Slide.entries[i]
                // Scrolls when the text is very large.
                Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(horizontal = 24.dp), Arrangement.spacedBy(16.dp, Alignment.CenterVertically), Alignment.CenterHorizontally) {
                    Box(Modifier.fillMaxWidth().heightIn(min = 200.dp).background(MaterialTheme.colorScheme.primaryContainer, RoundedCornerShape(28.dp)).padding(20.dp), Alignment.Center) { slide.picture() }
                    Text(stringResource(slide.title), Modifier.semantics { heading() }, style = MaterialTheme.typography.headlineMedium, textAlign = TextAlign.Center)
                    Text(stringResource(slide.text), style = MaterialTheme.typography.bodyLarge, textAlign = TextAlign.Center)
                }
            }
            val place = stringResource(R.string.intro_page, pager.currentPage + 1, Slide.entries.size)
            Row(Modifier.padding(vertical = 16.dp).clearAndSetSemantics { contentDescription = place }, Arrangement.spacedBy(8.dp)) {
                Slide.entries.forEachIndexed { i, _ ->
                    val colour = if (i == pager.currentPage) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.outlineVariant
                    Box(Modifier.size(10.dp).background(colour, CircleShape))
                }
            }
            Column(Modifier.widthIn(max = 720.dp).padding(horizontal = 16.dp).padding(bottom = 16.dp), Arrangement.spacedBy(12.dp)) {
                MainButton(stringResource(R.string.create_account), busy, onClick = onCreate)
                OtherButton(stringResource(R.string.sign_in), !busy, onSignIn)
                if (demo) Text(stringResource(R.string.demo_notice), Modifier.fillMaxWidth(), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, textAlign = TextAlign.Center)
            }
        }
    }
    if (changing) ServerDialog(server, { url, done -> model.useServer(url, done) }) { changing = false }
}

/** The one thing to know before the passkey is made. */
@Composable
fun AboutPasskey(model: OnboardingModel, busy: Boolean, onBack: () -> Unit, onMake: () -> Unit) = ColumnPage(stringResource(R.string.passkey_title), onBack, model) {
    BackHandler(onBack = onBack)
    Box(Modifier.fillMaxWidth().background(MaterialTheme.colorScheme.primaryContainer, RoundedCornerShape(28.dp)).padding(24.dp), Alignment.Center) { PrivatePicture() }
    Text(stringResource(R.string.only_key), style = MaterialTheme.typography.bodyLarge)
    MainButton(stringResource(R.string.go_on), busy, onClick = onMake)
}

/** Right after the account exists. */
@Composable
fun FirstScan(model: OnboardingModel, onScan: () -> Unit, onLater: () -> Unit) = ColumnPage(stringResource(R.string.first_scan), null, model) {
    BackHandler(onBack = onLater)
    Box(Modifier.fillMaxWidth().background(MaterialTheme.colorScheme.primaryContainer, RoundedCornerShape(28.dp)).padding(24.dp), Alignment.Center) { ScanPicture() }
    Text(stringResource(R.string.first_scan_text), style = MaterialTheme.typography.bodyLarge)
    MainButton(stringResource(R.string.scan_document), onClick = onScan)
    OtherButton(stringResource(R.string.later), onClick = onLater)
}

// The pictures. They repeat what the words say, so screen readers skip them.

@Composable
private fun ScanPicture() = Row(Modifier.clearAndSetSemantics {}, Arrangement.spacedBy(16.dp), Alignment.CenterVertically) {
    Surface(shape = RoundedCornerShape(12.dp), color = Color.White, shadowElevation = 3.dp) {
        Column(Modifier.size(104.dp, 136.dp).padding(14.dp), Arrangement.spacedBy(9.dp)) {
            Icon(Icons.Rounded.DocumentScanner, null, Modifier.size(28.dp), tint = MaterialTheme.colorScheme.primary)
            listOf(1f, .75f, .9f, .6f).forEach { Box(Modifier.fillMaxWidth(it).height(6.dp).background(Color(0xFFC9CED3), CircleShape)) }
        }
    }
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        listOf(Icons.Rounded.Medication, Icons.Rounded.Science, Icons.Rounded.Event).forEach { Sorted(it) }
    }
}

@Composable
private fun Sorted(icon: ImageVector) = Surface(shape = RoundedCornerShape(14.dp), color = MaterialTheme.colorScheme.surface) {
    Row(Modifier.padding(12.dp, 9.dp), Arrangement.spacedBy(10.dp), Alignment.CenterVertically) {
        Icon(icon, null, tint = MaterialTheme.colorScheme.primary)
        Box(Modifier.size(56.dp, 6.dp).background(MaterialTheme.colorScheme.outlineVariant, CircleShape))
        Icon(Icons.Rounded.CheckCircle, null, Modifier.size(20.dp), tint = MaterialTheme.colorScheme.primary)
    }
}

/** A small example chat. It is read out, because it shows what can be asked. */
@Composable
private fun AskPicture() = Column(Modifier.fillMaxWidth(), Arrangement.spacedBy(8.dp)) {
    Said(stringResource(R.string.intro_question_1), true)
    Said(stringResource(R.string.intro_answer_1), false)
    // With large text one example is enough: the title below must stay in sight.
    if (LocalDensity.current.fontScale < 1.5f) {
        Said(stringResource(R.string.intro_question_2), true)
        Said(stringResource(R.string.intro_answer_2), false)
    }
}

@Composable
private fun Said(text: String, mine: Boolean) = Box(Modifier.fillMaxWidth(), if (mine) Alignment.CenterEnd else Alignment.CenterStart) {
    val colours = MaterialTheme.colorScheme
    Surface(shape = RoundedCornerShape(18.dp), color = if (mine) colours.primary else colours.surface, contentColor = if (mine) colours.onPrimary else colours.onSurface) {
        Text(text, Modifier.widthIn(max = 260.dp).padding(14.dp, 9.dp), style = MaterialTheme.typography.bodyMedium)
    }
}

@Composable
private fun PrivatePicture() = Row(Modifier.clearAndSetSemantics {}, Arrangement.spacedBy(20.dp), Alignment.CenterVertically) {
    listOf(Icons.Rounded.Description, Icons.Rounded.Lock, Icons.Rounded.Fingerprint).forEachIndexed { i, icon ->
        Icon(icon, null, Modifier.size(if (i == 1) 96.dp else 56.dp), tint = MaterialTheme.colorScheme.onPrimaryContainer)
    }
}
