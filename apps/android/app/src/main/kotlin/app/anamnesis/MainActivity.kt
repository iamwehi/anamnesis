package app.anamnesis

import android.content.Intent
import android.os.Build
import android.os.Bundle
import android.view.WindowManager
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import android.view.inputmethod.EditorInfo
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.platform.InterceptPlatformTextInput
import androidx.fragment.app.FragmentActivity
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.lifecycleScope
import androidx.lifecycle.repeatOnLifecycle
import app.anamnesis.system.AppLock
import app.anamnesis.system.LocalAppLock
import app.anamnesis.ui.AnamnesisTheme
import app.anamnesis.ui.LocalModel
import app.anamnesis.ui.LocalOutside
import app.anamnesis.ui.LocalPasskeys
import app.anamnesis.ui.Root
import kotlinx.coroutines.launch

/** Keyboards learn from what is typed, and some send it to their maker. Health data is not for them. */
@OptIn(ExperimentalComposeUiApi::class)
@Composable
private fun PrivateKeyboard(content: @Composable () -> Unit) = InterceptPlatformTextInput({ request, next ->
    next.startInputMethod { info -> request.createInputConnection(info).also { info.imeOptions = info.imeOptions or EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING } }
}, content)

/** A fragment activity because BiometricPrompt needs one. */
class MainActivity : FragmentActivity() {
    private lateinit var lock: AppLock

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        val app = application as AnamnesisApp
        lock = AppLock.of(this, app.settings)
        // The list of recent apps shows a blank page, with or without the lock.
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) setRecentsScreenshotEnabled(false)
        else window.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
        lifecycleScope.launch {
            begin(app)
            repeatOnLifecycle(Lifecycle.State.STARTED) { app.model.keepUp() }
        }
        if (savedInstanceState == null) take(intent)
        setContent {
            CompositionLocalProvider(LocalModel provides app.model, LocalAppLock provides lock, LocalPasskeys provides app.passkeys, LocalOutside provides app.outside) {
                AnamnesisTheme { PrivateKeyboard { Root() } }
            }
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        take(intent)
    }
    /** Whatever the link says, it only opens a page that asks. */
    private fun take(intent: Intent) {
        if (intent.action == Intent.ACTION_VIEW && intent.data?.scheme == "anamnesis") (application as AnamnesisApp).model.appLink = intent.dataString
    }

    override fun onStop() {
        super.onStop()
        if (!isChangingConfigurations) lock.left()
    }
}
