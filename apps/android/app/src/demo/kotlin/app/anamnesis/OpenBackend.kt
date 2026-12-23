package app.anamnesis

import android.app.Application
import app.anamnesis.data.AppSettings
import app.anamnesis.data.Backend
import uniffi.anamnesis_ffi.SessionState

/** The demo starts at the welcome screen, so signing up can be tried too. Nothing is saved or sent. */
@Suppress("UNUSED_PARAMETER")
fun openBackend(app: Application, settings: AppSettings): Backend =
    fakeBackend(FakeRepository(SessionState.NO_ACCOUNT, pause = 350).fill())
