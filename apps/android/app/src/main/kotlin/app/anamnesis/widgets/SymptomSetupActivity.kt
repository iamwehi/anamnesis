package app.anamnesis.widgets

import android.app.Activity
import android.appwidget.AppWidgetManager
import android.content.Intent
import android.os.Bundle
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.MonitorHeart
import androidx.compose.runtime.getValue
import androidx.compose.runtime.produceState
import androidx.compose.ui.res.stringResource
import androidx.fragment.app.FragmentActivity
import androidx.glance.appwidget.GlanceAppWidgetManager
import androidx.glance.appwidget.state.updateAppWidgetState
import androidx.lifecycle.lifecycleScope
import app.anamnesis.AnamnesisApp
import app.anamnesis.R
import app.anamnesis.data.id
import app.anamnesis.security.AppLock
import app.anamnesis.text.describeError
import app.anamnesis.text.rememberFormat
import app.anamnesis.ui.Load
import app.anamnesis.ui.kit.AnamnesisTheme
import app.anamnesis.ui.kit.Blank
import app.anamnesis.ui.kit.Item
import app.anamnesis.ui.kit.ListPage
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch
import uniffi.anamnesis_core.Body
import uniffi.anamnesis_core.Record
import uniffi.anamnesis_core.RecordKind

/** Chooses the symptom for one widget. */
class SymptomSetupActivity : FragmentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val id = intent.getIntExtra(AppWidgetManager.EXTRA_APPWIDGET_ID, AppWidgetManager.INVALID_APPWIDGET_ID)
        val answer = Intent().putExtra(AppWidgetManager.EXTRA_APPWIDGET_ID, id)
        setResult(Activity.RESULT_CANCELED, answer)
        if (id == AppWidgetManager.INVALID_APPWIDGET_ID) return finish()
        enableEdgeToEdge()
        val app = application as AnamnesisApp
        lifecycleScope.launch {
            // Names are behind the app lock here too.
            if (app.settings.appLock.value && !AppLock.of(this@SymptomSetupActivity, app.settings).ask(R.string.unlock_app)) return@launch finish()
            show(app) { symptom ->
                lifecycleScope.launch {
                    val widget = GlanceAppWidgetManager(this@SymptomSetupActivity).getGlanceIdBy(id)
                    updateAppWidgetState(this@SymptomSetupActivity, widget) { it[SYMPTOM] = symptom.id }
                    SymptomWidget().update(this@SymptomSetupActivity, widget)
                    setResult(Activity.RESULT_OK, answer)
                    finish()
                }
            }
        }
    }

    private fun show(app: AnamnesisApp, choose: (Record) -> Unit) = setContent {
        AnamnesisTheme {
            val state by produceState<Load<List<Record>>>(Load.Loading) {
                value = try {
                    Load.Ready(app.backend.repository.list(RecordKind.SYMPTOM).filter { (it.body as Body.Symptom).value.ended == null })
                } catch (e: CancellationException) {
                    throw e
                } catch (e: Exception) {
                    Load.Failed(describeError(e))
                }
            }
            val format = rememberFormat()
            ListPage(stringResource(R.string.choose_symptom), ::finish, state) { symptoms ->
                if (symptoms.isEmpty()) item { Blank(Icons.Rounded.MonitorHeart, stringResource(R.string.widget_no_symptom)) }
                symptoms.forEachIndexed { i, symptom -> item(key = symptom.id) { Item(format.title(symptom), i, symptoms.size) { choose(symptom) } } }
            }
        }
    }
}
