package app.anamnesis.calendar

import android.content.Context
import android.content.Intent
import android.content.pm.ApplicationInfo

/** Whether a calendar app on this phone can ring. Android tells nothing to an app that was never opened, so its alerts stay silent. */
enum class Ringer {
    READY, NEVER_OPENED, NONE;

    companion object {
        val OPEN: Intent get() = Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_APP_CALENDAR).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)

        fun of(context: Context): Ringer {
            val apps = context.packageManager.queryIntentActivities(OPEN, 0).map { it.activityInfo.applicationInfo }
            return when {
                apps.isEmpty() -> NONE
                apps.any { it.flags and ApplicationInfo.FLAG_STOPPED == 0 } -> READY
                else -> NEVER_OPENED
            }
        }
    }
}
