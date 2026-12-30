package app.anamnesis.health

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import app.anamnesis.R
import androidx.compose.ui.res.stringResource
import app.anamnesis.ui.kit.AnamnesisTheme
import app.anamnesis.ui.kit.ColumnPage
import app.anamnesis.ui.screens.HealthExplained

/** Opened from Health Connect, also while the app is locked. Shows fixed text only, and reads nothing from the intent. */
class HealthPrivacyActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        setContent {
            AnamnesisTheme {
                ColumnPage(stringResource(R.string.health_privacy_title), ::finish) {
                    HealthExplained(listOf(R.string.health_explained, R.string.health_explained_more, R.string.health_privacy_where, R.string.health_agents_unknown, R.string.health_explained_stop))
                }
            }
        }
    }
}
