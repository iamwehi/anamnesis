package app.anamnesis

import app.anamnesis.ui.Load
import app.anamnesis.ui.ScreenModel
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.setMain
import org.junit.rules.TestWatcher
import org.junit.runner.Description

@OptIn(ExperimentalCoroutinesApi::class)
class MainThreadRule : TestWatcher() {
    override fun starting(description: Description) = Dispatchers.setMain(UnconfinedTestDispatcher())
    override fun finished(description: Description) = Dispatchers.resetMain()
}

val zone: ZoneId = ZoneId.systemDefault()
/** Noon today, so "before" and "after" stay the same whenever the tests run. */
val noon: Instant = LocalDate.now().atTime(12, 0).atZone(zone).toInstant()
val today: LocalDate = LocalDate.ofInstant(noon, zone)

fun filled() = FakeRepository(now = { noon }).fill()

suspend fun <T> ScreenModel<T>.ready(until: (T) -> Boolean = { true }): T =
    (state.first { it is Load.Failed || it is Load.Ready && until(it.value) } as Load.Ready<T>).value
