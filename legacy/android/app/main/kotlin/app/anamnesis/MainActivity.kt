package app.anamnesis

import app.anamnesis.ui.LocalHealth
import android.content.Intent
import android.os.Build
import android.os.Bundle
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.runtime.CompositionLocalProvider
import androidx.fragment.app.FragmentActivity
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.lifecycleScope
import androidx.lifecycle.repeatOnLifecycle
import app.anamnesis.security.AppLock
import app.anamnesis.security.LocalAppLock
import app.anamnesis.ui.LocalBackend
import app.anamnesis.ui.LocalSettings
import app.anamnesis.ui.Root
import app.anamnesis.ui.kit.AnamnesisTheme
import kotlinx.coroutines.launch

/** A fragment activity because BiometricPrompt needs one. */
class MainActivity : FragmentActivity() {
    private lateinit var lock: AppLock

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        val app = application as AnamnesisApp
        lock = AppLock.of(this, app.settings)
        if (savedInstanceState == null) take(intent)
        lifecycleScope.launch {
            repeatOnLifecycle(Lifecycle.State.STARTED) { app.followChanges(this) }
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            lifecycleScope.launch { app.settings.appLock.collect { on -> setRecentsScreenshotEnabled(!on) } }
        }
        setContent {
            CompositionLocalProvider(
                LocalBackend provides app.backend,
                LocalSettings provides app.settings,
                LocalAppLock provides lock,
                LocalHealth provides app.health,
            ) {
                AnamnesisTheme { Root() }
            }
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        take(intent)
    }

    /** This activity is open to every app, so only a page that harms nothing is accepted. */
    private fun take(intent: Intent) {
        intent.getStringExtra(PAGE)?.takeIf { PAGES.matches(it) }?.let { (application as AnamnesisApp).asked.value = it }
    }

    override fun onStop() {
        super.onStop()
        if (isChangingConfigurations) return
        lock.left()
        // A change made just now must reach the reminders, also when the app is left at once.
        (application as AnamnesisApp).run { scope.launch { keepUp() } }
    }

    companion object {
        const val PAGE = "page"
        private val PAGES = Regex("scan|chat|feel|record/[A-Za-z0-9-]{1,64}")
    }
}
