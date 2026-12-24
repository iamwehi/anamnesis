package app.anamnesis

import androidx.test.core.app.ApplicationProvider
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.work.ListenableWorker.Result
import androidx.work.NetworkType
import androidx.work.WorkInfo
import androidx.work.WorkManager
import androidx.work.testing.TestListenableWorkerBuilder
import androidx.work.testing.WorkManagerTestInitHelper
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith

/** Only in the demo: with the real data the run opens the native library, which is built for phones. */
@RunWith(AndroidJUnit4::class)
class DailySyncTest {
    private val app: AnamnesisApp = ApplicationProvider.getApplicationContext()
    private fun waiting() = WorkManager.getInstance(app).getWorkInfosForUniqueWork(DailySync.NAME).get().filter { it.state == WorkInfo.State.ENQUEUED }

    @Before fun workManager() = WorkManagerTestInitHelper.initializeTestWorkManager(app)

    @Test fun `one sync a day while signed in, and none after signing out`() {
        repeat(3) { DailySync.follow(app, signedIn = true) }
        val work = waiting().single()
        assertEquals(24 * 60 * 60_000L, work.periodicityInfo!!.repeatIntervalMillis)
        assertEquals(NetworkType.CONNECTED, work.constraints.requiredNetworkType)
        DailySync.follow(app, signedIn = false)
        assertTrue(waiting().isEmpty())
    }

    @Test fun `without an account the run does nothing and ends the plan`() = runBlocking {
        DailySync.follow(app, signedIn = true)
        assertEquals(Result.success(), TestListenableWorkerBuilder<DailySync>(app).build().doWork())
        assertTrue(waiting().isEmpty())
    }
}
