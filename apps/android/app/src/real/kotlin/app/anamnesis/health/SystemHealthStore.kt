package app.anamnesis.health

import android.content.Context
import android.content.Intent
import androidx.core.net.toUri
import androidx.activity.result.contract.ActivityResultContract
import androidx.health.connect.client.HealthConnectClient
import androidx.health.connect.client.PermissionController
import androidx.health.connect.client.permission.HealthPermission
import androidx.health.connect.client.records.Record
import androidx.health.connect.client.records.RestingHeartRateRecord
import androidx.health.connect.client.records.SleepSessionRecord
import androidx.health.connect.client.records.StepsRecord
import androidx.health.connect.client.records.WeightRecord
import androidx.health.connect.client.request.AggregateGroupByPeriodRequest
import androidx.health.connect.client.request.ReadRecordsRequest
import androidx.health.connect.client.time.TimeRangeFilter
import java.time.LocalDate
import java.time.LocalDateTime
import java.time.Period
import kotlin.reflect.KClass
import uniffi.anamnesis_ffi.ImportMetric

/** Health Connect. Nothing is written to it, and nothing that is read here is logged. */
class SystemHealthStore(private val context: Context, private val connect: () -> HealthConnectClient = { HealthConnectClient.getOrCreate(context) }) : HealthStore {
    private val client by lazy(connect)

    override fun presence() = when (HealthConnectClient.getSdkStatus(context)) {
        HealthConnectClient.SDK_AVAILABLE -> HealthStore.Presence.READY
        HealthConnectClient.SDK_UNAVAILABLE_PROVIDER_UPDATE_REQUIRED -> HealthStore.Presence.NEEDS_APP
        else -> HealthStore.Presence.NONE
    }

    override val permissions = PERMISSIONS.values.toSet()
    override val ask: ActivityResultContract<Set<String>, Set<String>> = PermissionController.createRequestPermissionResultContract()
    override suspend fun allowed(): Set<ImportMetric> = client.permissionController.getGrantedPermissions().let { given -> PERMISSIONS.filterValues { it in given }.keys }

    override fun settings(): Intent? = when (presence()) {
        HealthStore.Presence.READY -> HealthConnectClient.getHealthConnectManageDataIntent(context)
        HealthStore.Presence.NEEDS_APP -> Intent(Intent.ACTION_VIEW, "market://details?id=$PROVIDER&url=healthconnect%3A%2F%2Fonboarding".toUri())
            .setPackage("com.android.vending").putExtra("overlay", true).putExtra("callerId", context.packageName)
        HealthStore.Presence.NONE -> null
    }

    override fun apps(): Map<HealthApp, Intent> = APPS.mapNotNull { (app, name) -> context.packageManager.getLaunchIntentForPackage(name)?.let { app to it } }.toMap()

    // Not limited to one app: the store merges these by the order that the person set there.
    override suspend fun steps(from: LocalDate, to: LocalDate): Map<LocalDate, Long> =
        client.aggregateGroupByPeriod(AggregateGroupByPeriodRequest(setOf(StepsRecord.COUNT_TOTAL), TimeRangeFilter.between(from.atStartOfDay(), to.plusDays(1).atStartOfDay()), DAY))
            .mapNotNull { day -> day.result[StepsRecord.COUNT_TOTAL]?.let { day.startTime.toLocalDate() to it } }.toMap()

    override suspend fun sleep(from: LocalDate, to: LocalDate): Map<LocalDate, Long> =
        client.aggregateGroupByPeriod(AggregateGroupByPeriodRequest(setOf(SleepSessionRecord.SLEEP_DURATION_TOTAL), TimeRangeFilter.between(evening(from.minusDays(1)), evening(to)), DAY))
            .mapNotNull { day -> day.result[SleepSessionRecord.SLEEP_DURATION_TOTAL]?.let { day.startTime.toLocalDate().plusDays(1) to it.toMinutes() } }.toMap()

    override suspend fun restingPulse(from: LocalDate, to: LocalDate) = all(RestingHeartRateRecord::class, from, to) { Reading(it.metadata.dataOrigin.packageName, it.time, it.zoneOffset, it.beatsPerMinute.toDouble()) }
    override suspend fun weight(from: LocalDate, to: LocalDate) = all(WeightRecord::class, from, to) { Reading(it.metadata.dataOrigin.packageName, it.time, it.zoneOffset, it.weight.inKilograms) }

    private suspend fun <T : Record> all(type: KClass<T>, from: LocalDate, to: LocalDate, reading: (T) -> Reading): List<Reading> {
        val found = mutableListOf<Reading>()
        var page: String? = null
        do {
            val answer = client.readRecords(ReadRecordsRequest(type, TimeRangeFilter.between(from.atStartOfDay(), to.plusDays(1).atStartOfDay()), pageToken = page))
            answer.records.mapTo(found, reading)
            page = answer.pageToken
        } while (!page.isNullOrEmpty())
        return found
    }

    private fun evening(day: LocalDate): LocalDateTime = day.atTime(18, 0)

    private companion object {
        /** The app of Health Connect, up to Android 13. */
        const val PROVIDER = "com.google.android.apps.healthdata"
        /** Also under `queries` in the manifest, or they are never found. */
        val APPS = mapOf(HealthApp.SAMSUNG to "com.sec.android.app.shealth", HealthApp.GOOGLE to "com.fitbit.FitbitMobile")
        val DAY: Period = Period.ofDays(1)
        val PERMISSIONS = mapOf(
            ImportMetric.STEPS to HealthPermission.getReadPermission(StepsRecord::class),
            ImportMetric.SLEEP to HealthPermission.getReadPermission(SleepSessionRecord::class),
            ImportMetric.RESTING_HEART_RATE to HealthPermission.getReadPermission(RestingHeartRateRecord::class),
            ImportMetric.WEIGHT to HealthPermission.getReadPermission(WeightRecord::class),
        )
    }
}
