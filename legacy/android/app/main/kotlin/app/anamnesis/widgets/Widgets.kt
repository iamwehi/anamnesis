package app.anamnesis.widgets

import androidx.glance.layout.fillMaxHeight
import androidx.glance.text.TextAlign
import android.content.Context
import android.content.Intent
import android.os.Build
import androidx.annotation.DrawableRes
import androidx.annotation.RequiresApi
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.ui.unit.DpSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.glance.ColorFilter
import androidx.glance.GlanceId
import androidx.glance.GlanceModifier
import androidx.glance.GlanceTheme
import androidx.glance.Image
import androidx.glance.ImageProvider
import androidx.glance.LocalContext
import androidx.glance.LocalSize
import androidx.glance.action.Action
import androidx.glance.action.clickable
import androidx.glance.appwidget.GlanceAppWidget
import androidx.glance.appwidget.GlanceAppWidgetManager
import androidx.glance.appwidget.GlanceAppWidgetReceiver
import androidx.glance.appwidget.SizeMode
import androidx.glance.appwidget.action.actionStartActivity
import androidx.glance.appwidget.cornerRadius
import androidx.glance.appwidget.provideContent
import androidx.glance.appwidget.updateAll
import androidx.glance.background
import androidx.glance.layout.Alignment
import androidx.glance.layout.Column
import androidx.glance.layout.Row
import androidx.glance.layout.Spacer
import androidx.glance.layout.fillMaxSize
import androidx.glance.layout.fillMaxWidth
import androidx.glance.layout.height
import androidx.glance.layout.padding
import androidx.glance.layout.size
import androidx.glance.layout.width
import androidx.glance.material3.ColorProviders
import androidx.glance.text.FontWeight
import androidx.glance.text.Text
import androidx.glance.text.TextStyle
import app.anamnesis.AnamnesisApp
import app.anamnesis.MainActivity
import app.anamnesis.R
import app.anamnesis.data.AppSettings
import app.anamnesis.data.Box
import app.anamnesis.data.HealthRepository
import app.anamnesis.data.fuzzy
import app.anamnesis.text.Format
import app.anamnesis.ui.kit.Dark
import app.anamnesis.ui.kit.Light
import java.time.Instant
import java.time.ZoneId
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow

/** Writes the snapshot the widget draws. The widget itself never opens the records. */
class Widgets(private val context: Context, private val settings: AppSettings, private val box: Box, private val repo: () -> HealthRepository) {
    /** `at`: when it was last drawn, so what is over disappears. */
    data class Shown(val snapshot: Snapshot?, val at: Instant)

    private val _shown = MutableStateFlow<Shown?>(null)
    val shown: StateFlow<Shown?> = _shown

    fun load() { if (_shown.value == null) _shown.value = Shown(box.read(SNAPSHOT)?.let(::decodeSnapshot), Instant.now()) }

    suspend fun refresh(now: Instant = Instant.now(), zone: ZoneId = ZoneId.systemDefault()) {
        val made = try {
            makeSnapshot(repo(), now, zone, settings.widgetNames(), Format(context, zone))
        } catch (e: CancellationException) {
            throw e
        } catch (_: Exception) {
            load()
            return draw(_shown.value?.snapshot) // The old one stays.
        }
        box.write(SNAPSHOT, made.encode())
        draw(made)
    }

    suspend fun clear() {
        box.remove(SNAPSHOT)
        draw(null)
    }

    private suspend fun draw(snapshot: Snapshot?) {
        _shown.value = Shown(snapshot, Instant.now())
        MainWidget().updateAll(context)
    }

    /** A preview for the widget picker, with invented data. The system allows only a few of these calls in an hour. */
    suspend fun offerPreview() = try {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.VANILLA_ICE_CREAM && settings.previewsFor != VERSION) setPreview() else Unit
    } catch (e: CancellationException) {
        throw e
    } catch (_: Exception) {
        // Only the widget picker looks plainer. The app must not stop for that.
    }

    @RequiresApi(Build.VERSION_CODES.VANILLA_ICE_CREAM)
    private suspend fun setPreview() {
        if (GlanceAppWidgetManager(context).setWidgetPreviews(MainWidgetReceiver::class) == GlanceAppWidgetManager.SET_WIDGET_PREVIEWS_RESULT_SUCCESS) settings.previewsFor = VERSION
    }

    private companion object {
        const val SNAPSHOT = "snapshot"
        const val VERSION = 3
    }
}

private val SMALL = DpSize(130.dp, 110.dp)
private val WIDE = DpSize(270.dp, 110.dp)
private val TALL = DpSize(130.dp, 220.dp)

private val ACTIONS = listOf(
    Triple(R.string.widget_scan, R.drawable.ic_scan, "scan"), Triple(R.string.widget_ask, R.drawable.ic_ask, "chat"), Triple(R.string.how_do_i_feel, R.drawable.ic_feel, "feel"),
)

private fun open(context: Context, page: String): Action =
    actionStartActivity(Intent(context, MainActivity::class.java).setAction("widget:$page").putExtra(MainActivity.PAGE, page).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP))

/** Scan, Ask, How do I feel, and the next appointment. */
class MainWidget : GlanceAppWidget() {
    override val sizeMode: SizeMode = SizeMode.Responsive(setOf(SMALL, WIDE, TALL))

    override suspend fun provideGlance(context: Context, id: GlanceId) {
        val widgets = (context.applicationContext as AnamnesisApp).widgets
        widgets.load()
        provideContent {
            val shown by widgets.shown.collectAsState()
            Content(shown?.snapshot)
        }
    }

    override suspend fun providePreview(context: Context, widgetCategory: Int) {
        val zone = ZoneId.systemDefault()
        val now = Instant.now()
        val time = Format(context).date(fuzzy(now.atZone(zone).toLocalDate().plusDays(3).atTime(10, 30), zone))
        val sample = Snapshot(zone.id, listOf(AppointmentLine("sample", time, context.getString(R.string.sample_appointment), context.getString(R.string.sample_place), Long.MAX_VALUE)))
        provideContent { Content(sample) }
    }

    @Composable
    private fun Content(snapshot: Snapshot?) {
        val context = LocalContext.current
        GlanceTheme(ColorProviders(Light, Dark)) {
            var modifier = GlanceModifier.fillMaxSize().background(GlanceTheme.colors.widgetBackground)
            modifier = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) modifier.cornerRadius(android.R.dimen.system_app_widget_background_radius) else modifier.cornerRadius(16.dp)
            val wide = LocalSize.current.width >= WIDE.width
            // In the smallest size there is room for the three buttons only.
            val next = snapshot?.next(Instant.now(), ZoneId.systemDefault()).takeIf { LocalSize.current != SMALL }
            Column(modifier.padding(6.dp), Alignment.CenterVertically) {
                if (wide) Row(GlanceModifier.fillMaxWidth().defaultWeight()) {
                    ACTIONS.forEachIndexed { i, (text, icon, page) ->
                        if (i > 0) Spacer(GlanceModifier.width(6.dp))
                        Tile(text, icon, page, GlanceModifier.defaultWeight().fillMaxHeight())
                    }
                } else ACTIONS.forEachIndexed { i, (text, icon, page) ->
                    if (i > 0) Spacer(GlanceModifier.height(4.dp))
                    Big(text, icon, page, GlanceModifier.fillMaxWidth().defaultWeight())
                }
                if (next != null) Column(GlanceModifier.fillMaxWidth().padding(8.dp, 6.dp).clickable(open(context, "record/${next.id}"))) {
                    Text(next.time, style = TextStyle(GlanceTheme.colors.onSurface, 15.sp, FontWeight.Medium), maxLines = 1)
                    Text(listOfNotNull(next.title ?: context.getString(R.string.widget_next_appointment), next.place).joinToString(", "), style = TextStyle(GlanceTheme.colors.onSurfaceVariant, 13.sp), maxLines = 1)
                }
            }
        }
    }

    @Composable
    private fun Big(text: Int, @DrawableRes icon: Int, page: String, modifier: GlanceModifier) {
        val context = LocalContext.current
        Row(modifier.cornerRadius(18.dp).background(GlanceTheme.colors.primary).clickable(open(context, page)).padding(horizontal = 10.dp), verticalAlignment = Alignment.CenterVertically) {
            Image(ImageProvider(icon), null, GlanceModifier.size(22.dp), colorFilter = ColorFilter.tint(GlanceTheme.colors.onPrimary))
            Spacer(GlanceModifier.width(8.dp))
            Text(context.getString(text), style = TextStyle(GlanceTheme.colors.onPrimary, 15.sp, FontWeight.Medium), maxLines = 1)
        }
    }

    /** The picture above the words, where three stand side by side. */
    @Composable
    private fun Tile(text: Int, @DrawableRes icon: Int, page: String, modifier: GlanceModifier) {
        val context = LocalContext.current
        Column(modifier.cornerRadius(18.dp).background(GlanceTheme.colors.primary).clickable(open(context, page)).padding(4.dp), Alignment.CenterVertically, Alignment.CenterHorizontally) {
            Image(ImageProvider(icon), null, GlanceModifier.size(24.dp), colorFilter = ColorFilter.tint(GlanceTheme.colors.onPrimary))
            Text(context.getString(text), style = TextStyle(GlanceTheme.colors.onPrimary, 14.sp, FontWeight.Medium, textAlign = TextAlign.Center), maxLines = 2)
        }
    }
}

class MainWidgetReceiver : GlanceAppWidgetReceiver() { override val glanceAppWidget = MainWidget() }
