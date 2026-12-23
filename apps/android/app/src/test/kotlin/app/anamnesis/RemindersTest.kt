package app.anamnesis

import android.Manifest
import android.app.AlarmManager
import android.app.Application
import android.app.Notification
import android.app.NotificationManager
import androidx.test.core.app.ApplicationProvider
import androidx.test.ext.junit.runners.AndroidJUnit4
import app.anamnesis.data.AppSettings
import app.anamnesis.reminders.Reminder
import app.anamnesis.reminders.Reminders
import app.anamnesis.data.fuzzy
import app.anamnesis.reminders.upcomingReminders
import app.anamnesis.security.KeystoreSecureStore
import app.anamnesis.security.LockState
import java.security.KeyStoreException
import java.security.ProviderException
import javax.crypto.spec.SecretKeySpec
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Shadows.shadowOf
import org.robolectric.shadows.ShadowAlarmManager
import uniffi.anamnesis_core.*
import uniffi.anamnesis_ffi.SecureStoreException

@RunWith(AndroidJUnit4::class)
class RemindersTest {
    private val app: Application = ApplicationProvider.getApplicationContext()
    private val settings = AppSettings(app)
    private val alarms = shadowOf(app.getSystemService(AlarmManager::class.java))
    private val notifications = shadowOf(app.getSystemService(NotificationManager::class.java))

    @Test fun `only doses still ahead get a reminder`() = runTest {
        val plan = upcomingReminders(filled(), doses = true, checkIns = false, now = noon, zone = zone, days = 2)
        // Today's 08:00 dose has passed. Dinner today, then breakfast and dinner tomorrow.
        assertEquals(listOf(today.atTime(18, 0), today.plusDays(1).atTime(8, 0), today.plusDays(1).atTime(18, 0)).map { it.atZone(zone).toInstant().toEpochMilli() }, plan.map { it.at })
    }

    @Test fun `check-ins come from the core and stop once logged`() = runTest {
        val repo = filled()
        suspend fun plan() = upcomingReminders(repo, doses = false, checkIns = true, now = noon, zone = zone, days = 2).map { it.at }
        val tonight = today.atTime(20, 0).atZone(zone).toInstant().toEpochMilli()
        assertEquals(listOf(tonight, today.plusDays(1).atTime(20, 0).atZone(zone).toInstant().toEpochMilli()), plan())
        repo.put("tonight", Body.SymptomEntry(SymptomEntry("dizzy", fuzzy(noon, zone), 1u, null, emptyList(), emptyList())))
        assertFalse(tonight in plan())
    }

    @Test fun `the plan can be used after a restart without the core`() {
        val at = System.currentTimeMillis() + 60_000
        Reminders(app, settings) { filled() }.save(listOf(Reminder(at, Reminder.Kind.DOSE), Reminder(at + 1, Reminder.Kind.CHECK_IN)))
        Reminders(app, settings) { error("the core is not needed to set the alarm") }.arm()
        assertEquals(at, alarms.scheduledAlarms.single().triggerAtMs)
    }

    @Test fun `without the exact alarm permission a plain alarm is used`() {
        val reminders = Reminders(app, settings) { filled() }
        reminders.save(listOf(Reminder(System.currentTimeMillis() + 60_000, Reminder.Kind.DOSE)))
        ShadowAlarmManager.setCanScheduleExactAlarms(false)
        assertFalse(reminders.canBeOnTime())
        reminders.arm()
        assertEquals(1, alarms.scheduledAlarms.size)
        reminders.forget()
        assertEquals(0, alarms.scheduledAlarms.size)
    }

    @Test fun `the lock screen version does not name the medicine`() = runTest {
        shadowOf(app).grantPermissions(Manifest.permission.POST_NOTIFICATIONS)
        settings.setDoseReminders(true)
        val reminders = Reminders(app, settings) { filled() }
        val due = today.atTime(18, 0).atZone(zone).toInstant().toEpochMilli()
        reminders.save(listOf(Reminder(due, Reminder.Kind.DOSE)))
        reminders.fire(due)
        val shown = notifications.allNotifications.single()
        assertTrue(shown.extras.getCharSequence("android.text").toString().contains("Demozine"))
        assertEquals(Notification.VISIBILITY_PRIVATE, shown.visibility)
        assertEquals("Open the app to log it", shown.publicVersion.extras.getCharSequence("android.text").toString())
        assertFalse(shown.publicVersion.extras.toString().contains("Demozine"))
    }

    private val sealKey = SecretKeySpec(ByteArray(32) { it.toByte() }, "AES")
    private fun emptyDir() = app.noBackupFilesDir.resolve("secure-test").apply { deleteRecursively() }
    private fun fails(action: () -> Unit) = assertThrows(SecureStoreException.Failed::class.java, action)

    @Test fun `secrets are sealed and bound to their name`() {
        val dir = emptyDir()
        val store = KeystoreSecureStore(dir) { sealKey }
        assertNull("never set", store.get("a"))
        store.set("a", "secret".toByteArray())
        store.set("b", ByteArray(0))
        assertArrayEquals("secret".toByteArray(), KeystoreSecureStore(dir) { sealKey }.get("a"))
        assertArrayEquals(ByteArray(0), store.get("b"))
        val files = dir.listFiles()!!.sortedByDescending { it.length() }
        assertFalse(String(files[0].readBytes(), Charsets.ISO_8859_1).contains("secret"))
        files[0].copyTo(files[1], overwrite = true)
        fails { store.get("b") } // moved to another name
        files[0].writeBytes(files[0].readBytes().also { it[it.lastIndex] = (it.last() + 1).toByte() })
        fails { store.get("a") } // changed
        store.remove("b")
        store.remove("b")
        assertNull("removed", store.get("b"))
        assertEquals(1, dir.listFiles()!!.size)
    }

    @Test fun `trouble with the keystore is an error, never an absent value`() {
        val dir = emptyDir()
        KeystoreSecureStore(dir) { sealKey }.set("a", "secret".toByteArray())
        listOf(ProviderException("busy"), KeyStoreException("locked")).forEach { trouble ->
            val store = KeystoreSecureStore(dir) { throw trouble }
            fails { store.get("a") }
            fails { store.set("a", "other".toByteArray()) }
            assertNull("a value never set is still absent", store.get("z"))
        }
        assertArrayEquals("nothing was overwritten", "secret".toByteArray(), KeystoreSecureStore(dir) { sealKey }.get("a"))
    }

    @Test fun `a new key is made only for the very first value`() {
        val asked = mutableListOf<Boolean>()
        val store = KeystoreSecureStore(emptyDir()) { mayCreate -> asked += mayCreate; sealKey }
        store.set("a", byteArrayOf(1))
        store.set("b", byteArrayOf(2))
        store.get("a")
        assertEquals(listOf(true, false, false), asked)
    }

    @Test fun `the app locks after a minute away, not before`() {
        settings.setAppLock(true)
        var clock = 0L
        val state = LockState(settings) { clock }
        assertTrue("locked when started", state.locked.value)
        state.opened()
        state.left(); clock += LockState.GRACE_MS; state.returned()
        assertFalse(state.locked.value)
        state.left(); clock += LockState.GRACE_MS + 1; state.returned()
        assertTrue(state.locked.value)
    }
}
