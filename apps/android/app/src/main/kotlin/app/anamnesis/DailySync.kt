package app.anamnesis

import android.content.Context
import androidx.work.Constraints
import androidx.work.CoroutineWorker
import androidx.work.ExistingPeriodicWorkPolicy
import androidx.work.NetworkType
import androidx.work.PeriodicWorkRequestBuilder
import androidx.work.WorkManager
import androidx.work.WorkerParameters
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.CancellationException
import uniffi.anamnesis_ffi.AppException
import uniffi.anamnesis_ffi.SessionState

/**
 * Once a day, so that a medicine changed or stopped on another phone does not keep an old reminder here.
 * It says nothing. What changed is shown when the app is opened next.
 */
class DailySync(context: Context, parameters: WorkerParameters) : CoroutineWorker(context, parameters) {
    override suspend fun doWork(): Result {
        val app = applicationContext as AnamnesisApp
        val repo = app.backend.repository
        try {
            if (repo.state() == SessionState.NO_ACCOUNT) return Result.success().also { app.keepUp() }
            repo.sync()
        } catch (e: CancellationException) {
            throw e
        } catch (_: AppException.Offline) {
            if (runAttemptCount < 3) return Result.retry()
        } catch (_: Exception) {
            // Such as access that ended. The app says so when it is opened. The records here still count.
        }
        app.keepUp()
        return Result.success()
    }

    companion object {
        const val NAME = "daily-sync"

        fun follow(context: Context, signedIn: Boolean) {
            val work = WorkManager.getInstance(context)
            if (!signedIn) return work.cancelUniqueWork(NAME).let {}
            val request = PeriodicWorkRequestBuilder<DailySync>(1, TimeUnit.DAYS)
                .setInitialDelay(1, TimeUnit.DAYS)
                .setConstraints(Constraints.Builder().setRequiredNetworkType(NetworkType.CONNECTED).build())
                .build()
            work.enqueueUniquePeriodicWork(NAME, ExistingPeriodicWorkPolicy.KEEP, request)
        }
    }
}
