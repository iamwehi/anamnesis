package app.anamnesis.data

import android.content.Context
import androidx.core.content.edit
import app.anamnesis.BuildConfig
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow

/** Choices about the app itself. Never holds health data. */
class AppSettings(context: Context) {
    private val prefs = context.getSharedPreferences("app_settings", Context.MODE_PRIVATE)

    private val _appLock = MutableStateFlow(prefs.getBoolean(APP_LOCK, false))
    val appLock: StateFlow<Boolean> = _appLock
    private val _doseReminders = MutableStateFlow(prefs.getBoolean(DOSES, false))
    val doseReminders: StateFlow<Boolean> = _doseReminders
    private val _checkInReminders = MutableStateFlow(prefs.getBoolean(CHECK_INS, false))
    val checkInReminders: StateFlow<Boolean> = _checkInReminders

    private val _calendar = MutableStateFlow(prefs.getBoolean(CALENDAR, false))
    val calendar: StateFlow<Boolean> = _calendar
    private val _calendarDetails = MutableStateFlow(prefs.getBoolean(CALENDAR_DETAILS, false))
    val calendarDetails: StateFlow<Boolean> = _calendarDetails
    private val _calendarDoses = MutableStateFlow(prefs.getBoolean(CALENDAR_DOSES, false))
    val calendarDoses: StateFlow<Boolean> = _calendarDoses
    /** Null until the person chooses. */
    private val _widgetNames = MutableStateFlow(if (prefs.contains(WIDGET_NAMES)) prefs.getBoolean(WIDGET_NAMES, false) else null)
    val widgetNamesChoice: StateFlow<Boolean?> = _widgetNames

    /** Names are shown unless the app lock is on; with the lock only when the person allowed them. */
    fun widgetNames(): Boolean = _widgetNames.value ?: !appLock.value

    /** A calendar was made and still has to be removed one day. */
    var calendarLeft: Boolean
        get() = prefs.getBoolean(CALENDAR_LEFT, false)
        set(value) = prefs.edit { putBoolean(CALENDAR_LEFT, value) }
    /** Which version of the widget previews the system has. */
    var previewsFor: Int
        get() = prefs.getInt(PREVIEWS, 0)
        set(value) = prefs.edit { putInt(PREVIEWS, value) }

    var serverUrl: String
        get() = prefs.getString(SERVER, null) ?: BuildConfig.DEFAULT_SERVER
        set(value) = prefs.edit { putString(SERVER, value) }

    /** Turning the lock on also hides names on widgets until they are allowed again. */
    fun setAppLock(on: Boolean) {
        save(APP_LOCK, on, _appLock)
        prefs.edit { remove(WIDGET_NAMES) }
        _widgetNames.value = null
    }
    fun setCalendar(on: Boolean) = save(CALENDAR, on, _calendar)
    fun setCalendarDetails(on: Boolean) = save(CALENDAR_DETAILS, on, _calendarDetails)
    fun setCalendarDoses(on: Boolean) = save(CALENDAR_DOSES, on, _calendarDoses)
    fun setWidgetNames(on: Boolean) {
        prefs.edit { putBoolean(WIDGET_NAMES, on) }
        _widgetNames.value = on
    }
    fun setDoseReminders(on: Boolean) = save(DOSES, on, _doseReminders)
    fun setCheckInReminders(on: Boolean) = save(CHECK_INS, on, _checkInReminders)

    /** After signing out. The server address stays, so the person can sign in again. */
    fun clearPersonal() {
        setAppLock(false)
        setDoseReminders(false)
        setCheckInReminders(false)
        setCalendar(false)
        setCalendarDetails(false)
        setCalendarDoses(false)
    }

    private fun save(key: String, on: Boolean, flow: MutableStateFlow<Boolean>) {
        prefs.edit { putBoolean(key, on) }
        flow.value = on
    }

    private companion object {
        const val APP_LOCK = "app_lock"
        const val DOSES = "dose_reminders"
        const val CHECK_INS = "check_in_reminders"
        const val CALENDAR = "calendar"
        const val CALENDAR_DETAILS = "calendar_details"
        const val CALENDAR_DOSES = "calendar_doses"
        const val CALENDAR_LEFT = "calendar_left"
        const val WIDGET_NAMES = "widget_names"
        const val PREVIEWS = "widget_previews"
        const val SERVER = "server_url"
    }
}
