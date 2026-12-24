package app.anamnesis.calendar

import android.Manifest
import android.content.ContentUris
import android.content.ContentValues
import android.content.Context
import android.content.pm.PackageManager
import android.net.Uri
import android.provider.CalendarContract
import android.provider.CalendarContract.Calendars
import android.provider.CalendarContract.Events
import android.provider.CalendarContract.Reminders
import androidx.core.content.ContextCompat

/**
 * A local calendar: it belongs to no account, so nothing sends it anywhere. Only the owner of a calendar may make or
 * remove one, so every call names itself as that owner, as the platform's guide asks for local calendars.
 */
class SystemCalendar(private val context: Context, private val account: String, private val name: String, private val colour: Int) : EventStore {
    private val resolver get() = context.contentResolver

    private fun Uri.asOwner(): Uri = buildUpon()
        .appendQueryParameter(CalendarContract.CALLER_IS_SYNCADAPTER, "true")
        .appendQueryParameter(Calendars.ACCOUNT_NAME, account)
        .appendQueryParameter(Calendars.ACCOUNT_TYPE, CalendarContract.ACCOUNT_TYPE_LOCAL).build()

    override fun allowed() = PERMISSIONS.all { ContextCompat.checkSelfPermission(context, it) == PackageManager.PERMISSION_GRANTED }

    override fun find(): Long? =
        resolver.query(Calendars.CONTENT_URI, arrayOf(Calendars._ID), OURS, arrayOf(account, CalendarContract.ACCOUNT_TYPE_LOCAL), null)?.use { if (it.moveToFirst()) it.getLong(0) else null }

    override fun make(): Long {
        val values = ContentValues().apply {
            put(Calendars.ACCOUNT_NAME, account)
            put(Calendars.ACCOUNT_TYPE, CalendarContract.ACCOUNT_TYPE_LOCAL)
            put(Calendars.OWNER_ACCOUNT, account)
            put(Calendars.NAME, account)
            put(Calendars.CALENDAR_DISPLAY_NAME, name)
            put(Calendars.CALENDAR_COLOR, colour)
            put(Calendars.CALENDAR_ACCESS_LEVEL, Calendars.CAL_ACCESS_OWNER)
            put(Calendars.VISIBLE, 1)
            put(Calendars.SYNC_EVENTS, 1)
            put(Calendars.MAX_REMINDERS, 5)
            put(Calendars.ALLOWED_REMINDERS, "${Reminders.METHOD_DEFAULT},${Reminders.METHOD_ALERT}")
        }
        return ContentUris.parseId(checkNotNull(resolver.insert(Calendars.CONTENT_URI.asOwner(), values)))
    }

    override fun events(calendar: Long): Map<Long, Event> {
        val found = mutableMapOf<Long, Event>()
        val columns = arrayOf(Events._ID, Events.TITLE, Events.EVENT_LOCATION, Events.DESCRIPTION, Events.DTSTART, Events.DTEND, Events.ALL_DAY, Events.EVENT_TIMEZONE, Events.RRULE)
        resolver.query(Events.CONTENT_URI, columns, "${Events.CALENDAR_ID} = ? AND ${Events.DELETED} = 0", arrayOf("$calendar"), null)?.use {
            while (it.moveToNext()) {
                found[it.getLong(0)] = Event(it.getString(1).orEmpty(), it.getString(2)?.ifEmpty { null }, it.getString(3)?.ifEmpty { null }, it.getLong(4), it.getLong(5), it.getInt(6) == 1, it.getString(7).orEmpty(), it.getString(8)?.ifEmpty { null })
            }
        }
        return found
    }

    private fun values(entry: Entry) = ContentValues().apply {
        val e = entry.event
        put(Events.TITLE, e.title)
        put(Events.EVENT_LOCATION, e.place)
        put(Events.DESCRIPTION, e.text)
        put(Events.DTSTART, e.start)
        // A repeating event has a length instead of an end.
        put(Events.DTEND, e.end.takeIf { e.rule == null })
        put(Events.DURATION, e.rule?.let { "PT${(e.end - e.start) / 60_000}M" })
        put(Events.RRULE, e.rule)
        put(Events.ALL_DAY, if (e.allDay) 1 else 0)
        put(Events.EVENT_TIMEZONE, e.zone)
        put(Events.HAS_ALARM, if (entry.alerts.isEmpty()) 0 else 1)
        // Doses take no time from the day; an appointment does.
        put(Events.AVAILABILITY, if (e.allDay || entry.isReminder) Events.AVAILABILITY_FREE else Events.AVAILABILITY_BUSY)
        put(Events.ACCESS_LEVEL, Events.ACCESS_PRIVATE)
    }

    override fun add(calendar: Long, entry: Entry): Long {
        val id = ContentUris.parseId(checkNotNull(resolver.insert(Events.CONTENT_URI.asOwner(), values(entry).apply { put(Events.CALENDAR_ID, calendar) })))
        alert(id, entry)
        return id
    }

    override fun change(calendar: Long, event: Long, entry: Entry) {
        resolver.update(ContentUris.withAppendedId(Events.CONTENT_URI, event).asOwner(), values(entry), null, null)
        resolver.delete(Reminders.CONTENT_URI.asOwner(), "${Reminders.EVENT_ID} = ?", arrayOf("$event"))
        alert(event, entry)
    }

    private fun alert(event: Long, entry: Entry) = entry.alerts.forEach { minutes ->
        resolver.insert(
            Reminders.CONTENT_URI.asOwner(),
            ContentValues().apply { put(Reminders.EVENT_ID, event); put(Reminders.MINUTES, minutes); put(Reminders.METHOD, Reminders.METHOD_ALERT) },
        )
    }

    override fun remove(event: Long) {
        // Days that the person changed by hand are events of their own.
        resolver.delete(Events.CONTENT_URI.asOwner(), "${Events.ORIGINAL_ID} = ?", arrayOf("$event"))
        resolver.delete(ContentUris.withAppendedId(Events.CONTENT_URI, event).asOwner(), null, null)
    }

    override fun removeCalendar() { resolver.delete(Calendars.CONTENT_URI.asOwner(), OURS, arrayOf(account, CalendarContract.ACCOUNT_TYPE_LOCAL)) }

    companion object {
        val PERMISSIONS = arrayOf(Manifest.permission.READ_CALENDAR, Manifest.permission.WRITE_CALENDAR)
        private const val OURS = "${Calendars.ACCOUNT_NAME} = ? AND ${Calendars.ACCOUNT_TYPE} = ?"
    }
}
