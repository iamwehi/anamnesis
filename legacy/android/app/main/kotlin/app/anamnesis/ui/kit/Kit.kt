package app.anamnesis.ui.kit

import androidx.compose.material3.OutlinedButton
import androidx.compose.foundation.layout.heightIn
import androidx.compose.material3.ExtendedFloatingActionButton
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.ErrorOutline
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItem
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.MediumTopAppBar
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarDuration
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import app.anamnesis.R
import app.anamnesis.text.resolve
import app.anamnesis.ui.ActionModel
import app.anamnesis.ui.Load

/** Text and rows stop growing here, so lines stay readable on tablets. */
private val ReadableWidth = 720.dp

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun Page(
    title: String,
    onBack: (() -> Unit)?,
    model: ActionModel? = null,
    actions: @Composable RowScope.() -> Unit = {},
    floating: @Composable () -> Unit = {},
    content: @Composable (PaddingValues) -> Unit,
) {
    val snackbar = remember { SnackbarHostState() }
    if (model != null) {
        val message by model.message.collectAsStateWithLifecycle()
        val context = LocalContext.current
        LaunchedEffect(message) {
            message?.let {
                snackbar.showSnackbar(it.resolve(context), withDismissAction = true, duration = SnackbarDuration.Long)
                model.messageShown()
            }
        }
    }
    val scroll = if (onBack == null) TopAppBarDefaults.exitUntilCollapsedScrollBehavior() else TopAppBarDefaults.pinnedScrollBehavior()
    Scaffold(
        modifier = Modifier.nestedScroll(scroll.nestedScrollConnection),
        topBar = {
            val heading = @Composable { Text(title, Modifier.semantics { heading() }) }
            if (onBack == null) {
                MediumTopAppBar(title = heading, actions = actions, scrollBehavior = scroll)
            } else {
                TopAppBar(
                    title = heading,
                    navigationIcon = {
                        IconButton(onClick = onBack) { Icon(Icons.AutoMirrored.Rounded.ArrowBack, stringResource(R.string.back)) }
                    },
                    actions = actions,
                    scrollBehavior = scroll,
                )
            }
        },
        snackbarHost = { SnackbarHost(snackbar) },
        floatingActionButton = floating,
        content = content,
    )
}

/** A page whose content is a list built from loaded data. */
@Composable
fun <T> ListPage(
    title: String,
    onBack: (() -> Unit)?,
    state: Load<T>,
    model: ActionModel? = null,
    actions: @Composable RowScope.() -> Unit = {},
    floating: @Composable () -> Unit = {},
    content: LazyListScope.(T) -> Unit,
) = Page(title, onBack, model, actions, floating) { padding ->
    when (state) {
        is Load.Loading -> Box(Modifier.fillMaxSize().padding(padding), Alignment.Center) { CircularProgressIndicator() }
        is Load.Failed -> Box(Modifier.fillMaxSize().padding(padding), Alignment.Center) { Blank(Icons.Rounded.ErrorOutline, state.why.resolve()) }
        is Load.Ready -> Box(Modifier.fillMaxSize().imePadding(), Alignment.TopStart) {
            LazyColumn(
                modifier = Modifier.widthIn(max = ReadableWidth).fillMaxSize(),
                contentPadding = PaddingValues(16.dp, padding.calculateTopPadding() + 4.dp, 16.dp, padding.calculateBottomPadding() + 96.dp),
                verticalArrangement = Arrangement.spacedBy(2.dp),
            ) { content(state.value) }
        }
    }
}

/** A page for forms and longer text. */
@Composable
fun ColumnPage(
    title: String,
    onBack: (() -> Unit)?,
    model: ActionModel? = null,
    actions: @Composable RowScope.() -> Unit = {},
    content: @Composable ColumnScope.() -> Unit,
) = Page(title, onBack, model, actions) { padding ->
    Box(Modifier.fillMaxSize().padding(top = padding.calculateTopPadding()).imePadding(), Alignment.TopStart) {
        Column(
            Modifier.widthIn(max = ReadableWidth).fillMaxSize().verticalScroll(rememberScrollState())
                .padding(start = 16.dp, end = 16.dp, top = 8.dp, bottom = padding.calculateBottomPadding() + 24.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp),
            content = content,
        )
    }
}

@Composable
fun SectionTitle(text: String, modifier: Modifier = Modifier) = Text(
    text,
    modifier.padding(start = 4.dp, top = 22.dp, bottom = 8.dp).semantics { heading() },
    style = MaterialTheme.typography.titleSmall,
    color = MaterialTheme.colorScheme.primary,
)

/** Rows that belong together: large outer corners, small inner ones, a hairline gap between. */
@Composable
fun Grouped(index: Int, count: Int, modifier: Modifier = Modifier, onClick: (() -> Unit)? = null, content: @Composable () -> Unit) {
    val top = if (index == 0) 20.dp else 4.dp
    val bottom = if (index == count - 1) 20.dp else 4.dp
    val shape = RoundedCornerShape(top, top, bottom, bottom)
    val colour = MaterialTheme.colorScheme.surfaceContainer
    if (onClick == null) Surface(modifier.fillMaxWidth(), shape, colour, content = content)
    else Surface(onClick, modifier.fillMaxWidth(), shape = shape, color = colour, content = content)
}

@Composable
fun Item(
    title: String,
    index: Int = 0,
    count: Int = 1,
    support: String? = null,
    over: String? = null,
    icon: ImageVector? = null,
    trailing: (@Composable () -> Unit)? = null,
    onClick: (() -> Unit)? = null,
) = Grouped(index, count, onClick = onClick) {
    ListItem(
        headlineContent = { Text(title) },
        overlineContent = over?.let { { Text(it) } },
        supportingContent = support?.takeIf { it.isNotBlank() }?.let { { Text(it) } },
        leadingContent = icon?.let { { Icon(it, null, tint = MaterialTheme.colorScheme.primary) } },
        trailingContent = trailing,
        colors = ListItemDefaults.colors(containerColor = Color.Transparent),
    )
}

/** A short message that needs attention, with at most one thing to do about it. */
@Composable
fun Notice(
    text: String,
    icon: ImageVector,
    modifier: Modifier = Modifier,
    title: String? = null,
    serious: Boolean = false,
    action: String? = null,
    onAction: () -> Unit = {},
) {
    val colours = MaterialTheme.colorScheme
    Surface(
        modifier.fillMaxWidth(),
        RoundedCornerShape(20.dp),
        color = if (serious) colours.errorContainer else colours.secondaryContainer,
        contentColor = if (serious) colours.onErrorContainer else colours.onSecondaryContainer,
    ) {
        Row(Modifier.padding(16.dp), horizontalArrangement = Arrangement.spacedBy(16.dp)) {
            Icon(icon, null)
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                if (title != null) Text(title, style = MaterialTheme.typography.titleMedium)
                Text(text, style = MaterialTheme.typography.bodyMedium)
                if (action != null) {
                    TextButton(onAction, Modifier.align(Alignment.End), colors = ButtonDefaults.textButtonColors(contentColor = LocalContentColor.current)) { Text(action) }
                }
            }
        }
    }
}

@Composable
fun Blank(icon: ImageVector, text: String, modifier: Modifier = Modifier, action: String? = null, onAction: () -> Unit = {}) = Column(
    modifier.fillMaxWidth().padding(32.dp),
    Arrangement.spacedBy(16.dp),
    Alignment.CenterHorizontally,
) {
    Icon(icon, null, Modifier.size(40.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
    Text(text, style = MaterialTheme.typography.bodyLarge, color = MaterialTheme.colorScheme.onSurfaceVariant, textAlign = TextAlign.Center)
    if (action != null) Button(onAction) { Text(action) }
}

@Composable
fun Labelled(label: String, value: String, modifier: Modifier = Modifier) = Column(modifier) {
    Text(label, style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
    Text(value, style = MaterialTheme.typography.bodyLarge)
}

/** The full-width button at the end of a form. */
@Composable
fun MainButton(text: String, busy: Boolean = false, enabled: Boolean = true, serious: Boolean = false, onClick: () -> Unit) =
    Button(
        onClick, Modifier.fillMaxWidth().heightIn(min = 56.dp), enabled = enabled && !busy,
        colors = if (serious) ButtonDefaults.buttonColors(MaterialTheme.colorScheme.error, MaterialTheme.colorScheme.onError) else ButtonDefaults.buttonColors(),
    ) {
        if (busy) {
            CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp)
            Spacer(Modifier.size(12.dp))
        }
        Text(text, style = MaterialTheme.typography.titleMedium)
    }

/** The second choice on a page, as large as the first. */
@Composable
fun OtherButton(text: String, enabled: Boolean = true, onClick: () -> Unit) =
    OutlinedButton(onClick, Modifier.fillMaxWidth().heightIn(min = 56.dp), enabled = enabled) { Text(text, style = MaterialTheme.typography.titleMedium) }

@Composable
fun Confirm(title: String, text: String, confirm: String, serious: Boolean = true, onDismiss: () -> Unit, onConfirm: () -> Unit) = AlertDialog(
    onDismissRequest = onDismiss,
    title = { Text(title) },
    text = { Text(text, Modifier.verticalScroll(rememberScrollState())) },
    confirmButton = {
        TextButton(
            { onDismiss(); onConfirm() },
            colors = if (serious) ButtonDefaults.textButtonColors(contentColor = MaterialTheme.colorScheme.error) else ButtonDefaults.textButtonColors(),
        ) { Text(confirm) }
    },
    dismissButton = { TextButton(onDismiss) { Text(stringResource(R.string.cancel)) } },
)

/** The floating button of a page. The label is given to the icon too, because Material hides the text from screen readers. */
@Composable
fun MainAction(label: String, icon: ImageVector, onClick: () -> Unit) =
    ExtendedFloatingActionButton(onClick = onClick, icon = { Icon(icon, label) }, text = { Text(label) })
