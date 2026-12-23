package app.anamnesis.widgets

import app.anamnesis.text.label
import android.content.Context
import android.content.Intent
import android.os.Build
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.ui.unit.DpSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.datastore.preferences.core.stringPreferencesKey
import androidx.glance.Button
import androidx.glance.GlanceId
import androidx.glance.GlanceModifier
import androidx.glance.GlanceTheme
import androidx.glance.LocalContext
import androidx.glance.LocalSize
import androidx.glance.action.Action
import androidx.glance.action.ActionParameters
import androidx.glance.action.actionParametersOf
import androidx.glance.action.clickable
import androidx.glance.appwidget.GlanceAppWidget
import androidx.glance.appwidget.GlanceAppWidgetManager
import androidx.glance.appwidget.GlanceAppWidgetReceiver
import androidx.glance.appwidget.SizeMode
import androidx.glance.appwidget.action.ActionCallback
import androidx.glance.appwidget.action.actionRunCallback
import androidx.glance.appwidget.action.actionStartActivity
import androidx.glance.appwidget.cornerRadius
import androidx.glance.appwidget.lazy.LazyColumn
import androidx.glance.appwidget.lazy.items
import androidx.glance.appwidget.provideContent
import androidx.glance.appwidget.updateAll
import androidx.glance.background
import androidx.glance.currentState
import androidx.glance.layout.Alignment
import androidx.glance.layout.Box
import androidx.glance.layout.Column
import androidx.glance.layout.Row
import androidx.glance.layout.Spacer
import androidx.glance.layout.fillMaxSize
import androidx.glance.layout.fillMaxWidth
import androidx.glance.layout.height
import androidx.glance.layout.padding
import androidx.glance.layout.width
import androidx.glance.material3.ColorProviders
import androidx.glance.semantics.contentDescription
import androidx.glance.semantics.semantics
import androidx.glance.text.FontWeight
import androidx.glance.text.Text
import androidx.glance.text.TextAlign
import androidx.glance.text.TextStyle
import app.anamnesis.AnamnesisApp
import app.anamnesis.MainActivity
import app.anamnesis.R
import app.anamnesis.data.AppSettings
import app.anamnesis.data.HealthRepository
import app.anamnesis.data.fuzzy
import app.anamnesis.quick.DoseKey
import app.anamnesis.quick.Tap
import app.anamnesis.text.Format
import app.anamnesis.ui.kit.Dark
import app.anamnesis.ui.kit.Light
import java.time.Instant
import java.time.ZoneId
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update
import app.anamnesis.quick.Box as SealedBox

/** Writes the snapshot the widgets draw. The widgets themselves never open the records. */
class Widgets(private val context: Context, private val settings: AppSettings, private val box: SealedBox, private val repo: () -> HealthRepository) {
    /** `round` changes at every refresh, so times on the widgets are looked at again. */
    data class Shown(val snapshot: Snapshot?, val problem: Boolean, val round: Int)

    private val _shown = MutableStateFlow<Shown?>(null)
    val shown: StateFlow<Shown?> = _shown

    fun load() = _shown.value ?: Shown(box.read(SNAPSHOT)?.let(::decodeSnapshot), box.read(PROBLEM) != null, 0).also { _shown.compareAndSet(null, it) }

    suspend fun refresh(now: Instant = Instant.now(), zone: ZoneId = ZoneId.systemDefault()) {
        val made = try {
            makeSnapshot(repo(), now, zone, settings.widgetNames(), Format(context, zone))
        } catch (e: CancellationException) {
            throw e
        } catch (_: Exception) {
            return draw() // The old one stays, and says so itself when it is out of date.
        }
        box.write(SNAPSHOT, made.encode())
        load()
        _shown.update { it!!.copy(snapshot = made) }
        draw()
    }

    /** The last tap could not be logged. Stays until the app was opened. */
    fun problem(on: Boolean) {
        if (on) box.write(PROBLEM, "1") else box.remove(PROBLEM)
        load()
        _shown.update { it!!.copy(problem = on) }
    }

    suspend fun clear() {
        box.remove(SNAPSHOT)
        box.remove(PROBLEM)
        _shown.value = Shown(null, false, (_shown.value?.round ?: 0) + 1)
        draw()
    }

    private suspend fun draw() {
        _shown.update { it?.copy(round = it.round + 1) }
        ALL.forEach { it.updateAll(context) }
    }

    /** Previews for the widget picker, with invented data. The system allows only a few of these calls in an hour. */
    suspend fun offerPreviews() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.VANILLA_ICE_CREAM || settings.previewsFor == VERSION) return
        val manager = GlanceAppWidgetManager(context)
        val done = listOf(TodayWidgetReceiver::class, SymptomWidgetReceiver::class, AppointmentWidgetReceiver::class).all {
            manager.setWidgetPreviews(it) == GlanceAppWidgetManager.SET_WIDGET_PREVIEWS_RESULT_SUCCESS
        }
        if (done) settings.previewsFor = VERSION
    }

    companion object {
        private const val SNAPSHOT = "snapshot"
        private const val PROBLEM = "problem"
        private const val VERSION = 1
        private val ALL = listOf(TodayWidget(), SymptomWidget(), AppointmentWidget())
    }
}

private val SMALL = DpSize(110.dp, 90.dp)
private val WIDE = DpSize(230.dp, 90.dp)
private val TALL = DpSize(230.dp, 200.dp)
val SYMPTOM = stringPreferencesKey("symptom")

private val doseParameter = ActionParameters.Key<String>("dose")
private val symptomParameter = ActionParameters.Key<String>("symptom")
private val severityParameter = ActionParameters.Key<Int>("severity")

class TakeAction : ActionCallback {
    override suspend fun onAction(context: Context, glanceId: GlanceId, parameters: ActionParameters) {
        val key = parameters[doseParameter]?.let(DoseKey::decode) ?: return
        (context.applicationContext as AnamnesisApp).tapped(listOf(Tap.Dose(key, taken = true, at = System.currentTimeMillis())))
    }
}

class SeverityAction : ActionCallback {
    override suspend fun onAction(context: Context, glanceId: GlanceId, parameters: ActionParameters) {
        val tap = Tap.Symptom(parameters[symptomParameter] ?: return, parameters[severityParameter] ?: return, System.currentTimeMillis())
        (context.applicationContext as AnamnesisApp).tapped(listOf(tap))
    }
}

private fun open(context: Context, page: String? = null): Action =
    actionStartActivity(Intent(context, MainActivity::class.java).setAction("widget:$page").putExtra(MainActivity.PAGE, page).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP))

@Composable
private fun title() = TextStyle(GlanceTheme.colors.onSurface, 16.sp, FontWeight.Medium)
@Composable
private fun small() = TextStyle(GlanceTheme.colors.onSurfaceVariant, 13.sp)

abstract class AppWidget : GlanceAppWidget() {
    override val sizeMode: SizeMode = SizeMode.Responsive(setOf(SMALL, WIDE, TALL))

    @Composable
    protected abstract fun Content(snapshot: Snapshot, now: Instant, format: Format)

    override suspend fun provideGlance(context: Context, id: GlanceId) {
        val widgets = (context.applicationContext as AnamnesisApp).widgets
        widgets.load()
        provideContent {
            val shown by widgets.shown.collectAsState()
            shown?.let { Frame(it.snapshot, it.problem) }
        }
    }

    override suspend fun providePreview(context: Context, widgetCategory: Int) {
        val now = Instant.now()
        val zone = ZoneId.systemDefault()
        val day = now.atZone(zone).toLocalDate().plusDays(3)
        val visit = AppointmentLine("sample", Format(context).date(fuzzy(day.atTime(10, 30), zone)), context.getString(R.string.sample_appointment), context.getString(R.string.sample_place), listOf(context.getString(R.string.sample_prepare)), Long.MAX_VALUE)
        val sample = sampleSnapshot(now, zone, { context.getString(if (it == 1) R.string.sample_medicine_1 else R.string.sample_medicine_2) }, context.getString(R.string.sample_amount), context.getString(R.string.sample_symptom), visit)
        provideContent { Frame(sample, false) }
    }

    @Composable
    private fun Frame(snapshot: Snapshot?, problem: Boolean) {
        val colours = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) GlanceTheme.colors else ColorProviders(Light, Dark)
        GlanceTheme(colours) {
            val context = LocalContext.current
            val now = Instant.now()
            val message = when {
                problem -> R.string.widget_problem
                snapshot == null -> R.string.widget_closed
                snapshot.isOld(now, ZoneId.systemDefault()) -> R.string.widget_old
                else -> null
            }
            var modifier = GlanceModifier.fillMaxSize().background(GlanceTheme.colors.widgetBackground)
            modifier = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) modifier.cornerRadius(android.R.dimen.system_app_widget_background_radius) else modifier.cornerRadius(16.dp)
            Box(modifier.clickable(open(context)).padding(12.dp), Alignment.CenterStart) {
                if (message != null) Text(context.getString(message), style = title())
                else Content(snapshot!!, now, Format(context))
            }
        }
    }
}

class TodayWidget : AppWidget() {
    @Composable
    override fun Content(snapshot: Snapshot, now: Instant, format: Format) {
        val context = LocalContext.current
        val view = snapshot.todayView(now, ZoneId.systemDefault()) as? TodayView.Ready ?: return
        val size = LocalSize.current
        val left = when {
            view.doses.isEmpty() -> context.getString(R.string.no_doses)
            view.left == 0 -> context.getString(R.string.widget_all_logged)
            else -> context.resources.getQuantityString(R.plurals.widget_left, view.left, view.left)
        }
        Column(GlanceModifier.fillMaxSize()) {
            Text(left, style = small())
            Spacer(GlanceModifier.height(6.dp))
            if (size.width < WIDE.width) {
                view.next?.let { dose ->
                    Text(line(dose, context, format), style = title(), maxLines = 2)
                    Spacer(GlanceModifier.height(6.dp))
                    Take(dose, context, format, GlanceModifier.fillMaxWidth())
                }
            } else {
                // On a low widget the doses that are left come first.
                val doses = if (size.height < TALL.height) view.doses.sortedBy { it.logged } else view.doses
                LazyColumn(GlanceModifier.fillMaxSize()) {
                    items(doses) { dose ->
                        Row(GlanceModifier.fillMaxWidth().padding(vertical = 3.dp), verticalAlignment = Alignment.CenterVertically) {
                            Column(GlanceModifier.defaultWeight().clickable(open(context))) {
                                Text(line(dose, context, format), style = title(), maxLines = 2)
                                if (dose.name != null) Text(dose.amount ?: context.getString(R.string.dose_unknown), style = small())
                            }
                            Spacer(GlanceModifier.width(8.dp))
                            if (dose.logged) Text(context.getString(dose.state.label()), style = small()) else Take(dose, context, format)
                        }
                    }
                }
            }
        }
    }

    private fun line(dose: DoseLine, context: Context, format: Format) = context.getString(R.string.widget_dose, format.time(dose.at), dose.name ?: context.getString(R.string.widget_medicine))

    @Composable
    private fun Take(dose: DoseLine, context: Context, format: Format, modifier: GlanceModifier = GlanceModifier) = Button(
        context.getString(R.string.take), actionRunCallback<TakeAction>(actionParametersOf(doseParameter to dose.key.encode())),
        modifier.semantics { contentDescription = context.getString(R.string.take_spoken, line(dose, context, format)) }, maxLines = 1,
    )
}

class SymptomWidget : AppWidget() {
    @Composable
    override fun Content(snapshot: Snapshot, now: Instant, format: Format) {
        val context = LocalContext.current
        val chosen = currentState(SYMPTOM)
        val symptom = if (chosen == null) snapshot.symptoms.firstOrNull() else snapshot.symptoms.firstOrNull { it.id == chosen }
        if (symptom == null) return Text(context.getString(if (chosen == null) R.string.widget_no_symptom else R.string.widget_symptom_gone), style = title())
        val name = symptom.name ?: context.getString(R.string.widget_symptom)
        val last = symptom.lastSeverity
        Column(GlanceModifier.fillMaxSize(), Alignment.CenterVertically) {
            Text(name, style = title(), maxLines = 1)
            Text(if (last == null) context.getString(R.string.widget_how_strong) else context.getString(R.string.widget_last, last, symptom.lastAt.orEmpty()), style = small(), maxLines = 1)
            Spacer(GlanceModifier.height(6.dp))
            listOf(0..5, 6..10).forEach { range ->
                Row(GlanceModifier.fillMaxWidth().defaultWeight()) {
                    range.forEach { severity ->
                        Box(GlanceModifier.defaultWeight().fillMaxSize().padding(2.dp)) {
                            Box(
                                GlanceModifier.fillMaxSize().cornerRadius(12.dp).background(GlanceTheme.colors.secondaryContainer)
                                    .clickable(actionRunCallback<SeverityAction>(actionParametersOf(symptomParameter to symptom.id, severityParameter to severity)))
                                    .semantics { contentDescription = context.getString(R.string.widget_log_spoken, name, severity) },
                                Alignment.Center,
                            ) { Text("$severity", style = TextStyle(GlanceTheme.colors.onSecondaryContainer, 15.sp, FontWeight.Medium, textAlign = TextAlign.Center)) }
                        }
                    }
                    if (range.last == 10) Spacer(GlanceModifier.defaultWeight())
                }
            }
        }
    }
}

class AppointmentWidget : AppWidget() {
    @Composable
    override fun Content(snapshot: Snapshot, now: Instant, format: Format) {
        val context = LocalContext.current
        val next = snapshot.appointments.firstOrNull { it.until > now.toEpochMilli() } ?: return Text(context.getString(R.string.widget_no_appointment), style = title())
        val small = LocalSize.current.height < TALL.height
        Column(GlanceModifier.fillMaxSize().clickable(open(context, "record/${next.id}"))) {
            Text(context.getString(R.string.widget_next_appointment), style = small())
            Text(next.time, style = title(), maxLines = 2)
            next.title?.let { Text(it, style = TextStyle(GlanceTheme.colors.onSurface, 14.sp), maxLines = 1) }
            next.place?.let { Text(it, style = small(), maxLines = if (small) 1 else 2) }
            if (next.prepare.isNotEmpty()) {
                Spacer(GlanceModifier.height(4.dp))
                Text(context.getString(R.string.widget_prepare, next.prepare.take(if (small) 1 else 5).joinToString(if (small) ", " else "\n• ", if (small) "" else "\n• ")), style = small(), maxLines = if (small) 1 else 7)
            }
        }
    }
}

class TodayWidgetReceiver : GlanceAppWidgetReceiver() { override val glanceAppWidget = TodayWidget() }
class SymptomWidgetReceiver : GlanceAppWidgetReceiver() { override val glanceAppWidget = SymptomWidget() }
class AppointmentWidgetReceiver : GlanceAppWidgetReceiver() { override val glanceAppWidget = AppointmentWidget() }
