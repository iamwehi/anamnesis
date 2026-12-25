package app.anamnesis

import android.app.Application
import android.content.ComponentName
import android.content.Intent
import android.content.IntentFilter
import androidx.health.connect.client.HealthConnectClient
import androidx.health.connect.client.PermissionController
import androidx.health.connect.client.aggregate.AggregationResult
import androidx.health.connect.client.aggregate.AggregationResultGroupedByPeriod
import androidx.health.connect.client.records.Record
import androidx.health.connect.client.records.RestingHeartRateRecord
import androidx.health.connect.client.records.WeightRecord
import androidx.health.connect.client.records.metadata.Metadata
import androidx.health.connect.client.request.AggregateGroupByPeriodRequest
import androidx.health.connect.client.request.ReadRecordsRequest
import androidx.health.connect.client.response.ReadRecordsResponse
import androidx.health.connect.client.time.TimeRangeFilter
import androidx.health.connect.client.units.Mass
import androidx.test.core.app.ApplicationProvider
import androidx.test.ext.junit.runners.AndroidJUnit4
import app.anamnesis.health.HealthApp
import app.anamnesis.health.HealthPrivacyActivity
import app.anamnesis.health.Reading
import app.anamnesis.health.SystemHealthStore
import java.lang.reflect.Proxy
import java.time.Instant
import java.time.LocalDate
import java.time.LocalDateTime
import java.time.Period
import java.time.ZoneOffset
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Shadows.shadowOf
import uniffi.anamnesis_ffi.ImportMetric

private inline fun <reified T> nothing(): T = Proxy.newProxyInstance(T::class.java.classLoader, arrayOf(T::class.java)) { _, method, _ -> error("not expected: ${method.name}") } as T

/** How Health Connect is asked, and how its answers are read. */
@RunWith(AndroidJUnit4::class)
class SystemHealthStoreTest {
    private val app: Application = ApplicationProvider.getApplicationContext()
    private val first = LocalDate.of(2026, 6, 1)
    private val last = LocalDate.of(2026, 6, 3)

    private inner class Connect : HealthConnectClient by nothing<HealthConnectClient>() {
        var buckets: List<AggregationResultGroupedByPeriod> = emptyList()
        var pages: Map<String?, Pair<List<Record>, String?>> = emptyMap()
        var given = emptySet<String>()
        val periods = mutableListOf<AggregateGroupByPeriodRequest>()
        val requests = mutableListOf<ReadRecordsRequest<*>>()
        override val permissionController: PermissionController = object : PermissionController by nothing<PermissionController>() {
            override suspend fun getGrantedPermissions() = given
        }
        override suspend fun aggregateGroupByPeriod(request: AggregateGroupByPeriodRequest) = buckets.also { periods += request }
        @Suppress("UNCHECKED_CAST")
        override suspend fun <T : Record> readRecords(request: ReadRecordsRequest<T>): ReadRecordsResponse<T> {
            requests += request
            val (records, next) = pages.getValue(request.pageToken)
            return ReadRecordsResponse(records as List<T>, next)
        }
    }
    private val connect = Connect()
    private val store = SystemHealthStore(app) { connect }
    private fun bucket(key: String, value: Long?, from: LocalDateTime) =
        AggregationResultGroupedByPeriod(AggregationResult(if (value == null) emptyMap() else mapOf(key to value), emptyMap(), emptySet()), from, from.plusDays(1))

    @Test fun `steps are asked by whole local days, from all apps`() = runTest {
        connect.buckets = listOf(bucket("Steps_count_total", 5000, first.atStartOfDay()), bucket("Steps_count_total", null, first.plusDays(1).atStartOfDay()))
        assertEquals("a day without data is missing", mapOf(first to 5000L), store.steps(first, last))
        val wanted = AggregateGroupByPeriodRequest(setOf(androidx.health.connect.client.records.StepsRecord.COUNT_TOTAL), TimeRangeFilter.between(first.atStartOfDay(), last.plusDays(1).atStartOfDay()), Period.ofDays(1), emptySet())
        assertEquals(wanted, connect.periods.single())
    }

    @Test fun `a night is asked from evening to evening and named by its end`() = runTest {
        val key = androidx.health.connect.client.records.SleepSessionRecord.SLEEP_DURATION_TOTAL.metricKey
        connect.buckets = listOf(bucket(key, 25_860_000, first.minusDays(1).atTime(18, 0)))
        val found = store.sleep(first, last)
        val wanted = AggregateGroupByPeriodRequest(setOf(androidx.health.connect.client.records.SleepSessionRecord.SLEEP_DURATION_TOTAL), TimeRangeFilter.between(first.minusDays(1).atTime(18, 0), last.atTime(18, 0)), Period.ofDays(1), emptySet())
        assertEquals(wanted, connect.periods.single())
        assertEquals(mapOf(first to 431L), found)
    }

    @Test fun `all pages are read`() = runTest {
        val at = Instant.parse("2026-06-01T05:00:00Z")
        fun weight(kg: Double) = WeightRecord(at, ZoneOffset.ofHours(2), Mass.kilograms(kg), Metadata.manualEntry())
        connect.pages = mapOf(null to (listOf(weight(71.0), weight(72.0)) to "next"), "next" to (listOf(weight(73.0)) to null))
        assertEquals(listOf(71.0, 72.0, 73.0), store.weight(first, last).map { it.value })
        assertEquals(listOf(null, "next"), connect.requests.map { it.pageToken })
        connect.pages = mapOf(null to (listOf(RestingHeartRateRecord(at, null, 58, Metadata.manualEntry())) to null))
        assertEquals(listOf(Reading("", at, null, 58.0)), store.restingPulse(first, last))
    }

    @Test fun `it asks for exactly the four permissions of the manifest`() = runTest {
        val names = setOf("READ_STEPS", "READ_SLEEP", "READ_RESTING_HEART_RATE", "READ_WEIGHT").map { "android.permission.health.$it" }.toSet()
        assertEquals(names, store.permissions)
        val info = app.packageManager.getPackageInfo(app.packageName, android.content.pm.PackageManager.GET_PERMISSIONS)
        assertEquals(names, info.requestedPermissions!!.filter { ".health." in it }.toSet())
        connect.given = setOf("android.permission.health.READ_SLEEP", "android.permission.health.READ_STEPS_CADENCE")
        assertEquals(setOf(ImportMetric.SLEEP), store.allowed())
    }

    @Test fun `only the health apps on this phone are offered`() {
        assertTrue(store.apps().isEmpty())
        val samsung = ComponentName("com.sec.android.app.shealth", "Home")
        shadowOf(app.packageManager).run {
            addActivityIfNotPresent(samsung)
            addIntentFilterForActivity(samsung, IntentFilter(Intent.ACTION_MAIN).apply { addCategory(Intent.CATEGORY_LAUNCHER) })
        }
        assertEquals(mapOf(HealthApp.SAMSUNG to samsung), store.apps().mapValues { it.value.component })
    }

    @Test fun `Health Connect finds the page that explains the use`() {
        fun opens(intent: Intent) = app.packageManager.queryIntentActivities(intent.setPackage(app.packageName), 0).map { it.activityInfo }
        assertEquals(HealthPrivacyActivity::class.java.name, opens(Intent("androidx.health.ACTION_SHOW_PERMISSIONS_RATIONALE")).single().name)
        val usage = opens(Intent("android.intent.action.VIEW_PERMISSION_USAGE").addCategory("android.intent.category.HEALTH_PERMISSIONS")).single()
        assertEquals("only the system may open it", "android.permission.START_VIEW_PERMISSION_USAGE", usage.permission)
        assertTrue(usage.exported)
    }
}
