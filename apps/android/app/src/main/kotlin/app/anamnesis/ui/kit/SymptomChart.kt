package app.anamnesis.ui.kit

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.PathEffect
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.drawText
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.unit.dp
import app.anamnesis.R
import app.anamnesis.text.rememberFormat
import java.time.LocalDate
import java.time.temporal.ChronoUnit

/** Runs of days in a row that were logged. The line is never drawn across a day that was not. */
fun loggedRuns(days: Map<LocalDate, Int>): List<List<Pair<LocalDate, Int>>> {
    val runs = mutableListOf<MutableList<Pair<LocalDate, Int>>>()
    for ((day, value) in days.toSortedMap()) {
        val run = runs.lastOrNull()
        if (run != null && run.last().first.plusDays(1) == day) run += day to value else runs += mutableListOf(day to value)
    }
    return runs
}

/** Severity by day, 0 to 10. Numbered dashed lines mark medicine changes. Tap a day to read it. */
@Composable
fun SymptomChart(from: LocalDate, to: LocalDate, days: Map<LocalDate, Int>, changes: List<LocalDate>, modifier: Modifier = Modifier) {
    val colours = MaterialTheme.colorScheme
    val format = rememberFormat()
    val measurer = rememberTextMeasurer()
    val labels = MaterialTheme.typography.labelSmall.copy(color = colours.onSurfaceVariant)
    val marks = MaterialTheme.typography.labelMedium.copy(color = colours.onSurface)
    val total = ChronoUnit.DAYS.between(from, to).toInt() + 1
    var picked by remember(from, to) { mutableStateOf<LocalDate?>(null) }
    val spoken = pluralStringResource(R.plurals.chart_spoken, days.size, days.size, total, days.values.maxOrNull() ?: 0, changes.size)
    // Room for the axis labels grows with the text size.
    val density = LocalDensity.current
    val left = with(density) { measurer.measure("10", labels).size.width + 8.dp.toPx() }
    val line = with(density) { measurer.measure("0", marks).size.height + 4.dp.toPx() }
    val runs = remember(days) { loggedRuns(days) }
    Column(modifier) {
        Canvas(
            Modifier.fillMaxWidth().height(200.dp + with(density) { line.toDp() })
                .semantics { contentDescription = spoken }
                .pointerInput(from, to) {
                    detectTapGestures { at ->
                        val step = (size.width - left - 8.dp.toPx()) / (total - 1).coerceAtLeast(1)
                        picked = from.plusDays(Math.round((at.x - left) / step).coerceIn(0, total - 1).toLong())
                    }
                },
        ) {
            val right = size.width - 8.dp.toPx()
            val top = line + 4.dp.toPx()
            val bottom = size.height - line
            val step = (right - left) / (total - 1).coerceAtLeast(1)
            fun x(day: LocalDate) = left + ChronoUnit.DAYS.between(from, day) * step
            fun y(value: Int) = bottom - (bottom - top) * value / 10f

            for (value in listOf(0, 5, 10)) {
                drawLine(colours.outlineVariant, Offset(left, y(value)), Offset(right, y(value)), 1.dp.toPx())
                val text = measurer.measure(value.toString(), labels)
                drawText(text, topLeft = Offset(left - text.size.width - 8.dp.toPx(), y(value) - text.size.height / 2))
            }
            for ((day, atEnd) in listOf(from to false, to to true)) {
                val text = measurer.measure(format.dayShort(day), labels)
                drawText(text, topLeft = Offset(if (atEnd) right - text.size.width else left, bottom + 6.dp.toPx()))
            }
            changes.forEachIndexed { i, day ->
                drawLine(colours.tertiary, Offset(x(day), top), Offset(x(day), bottom), 1.5.dp.toPx(), pathEffect = PathEffect.dashPathEffect(floatArrayOf(6.dp.toPx(), 4.dp.toPx())))
                val text = measurer.measure((i + 1).toString(), marks)
                drawText(text, topLeft = Offset((x(day) - text.size.width / 2).coerceIn(0f, size.width - text.size.width), 0f))
            }
            picked?.let { drawLine(colours.outline, Offset(x(it), top), Offset(x(it), bottom), 1.dp.toPx()) }
            for (run in runs) {
                run.zipWithNext { a, b -> drawLine(colours.primary, Offset(x(a.first), y(a.second)), Offset(x(b.first), y(b.second)), 2.dp.toPx(), StrokeCap.Round) }
                val dot = if (total > 60) 3.dp.toPx() else 4.5.dp.toPx()
                for ((day, value) in run) {
                    drawCircle(colours.surfaceContainer, dot + 2.dp.toPx(), Offset(x(day), y(value)))
                    drawCircle(colours.primary, if (day == picked) dot * 1.4f else dot, Offset(x(day), y(value)))
                }
            }
        }
        picked?.let { day ->
            Text(
                format.day(day) + ": " + (days[day]?.let { stringResource(R.string.severity_of_ten, it) } ?: stringResource(R.string.not_noted)),
                style = MaterialTheme.typography.bodyMedium,
            )
        }
    }
}

/** The same line in small, to be read at a glance. Gaps stay gaps here too. */
@Composable
fun SmallChart(from: LocalDate, to: LocalDate, days: Map<LocalDate, Int>, modifier: Modifier = Modifier) {
    val colours = MaterialTheme.colorScheme
    val total = ChronoUnit.DAYS.between(from, to).toInt() + 1
    val runs = remember(days) { loggedRuns(days) }
    val spoken = pluralStringResource(R.plurals.small_chart_spoken, days.size, days.size, total)
    Canvas(modifier.semantics { contentDescription = spoken }) {
        val edge = 3.dp.toPx()
        val step = (size.width - 2 * edge) / (total - 1).coerceAtLeast(1)
        fun at(point: Pair<LocalDate, Int>) = Offset(edge + ChronoUnit.DAYS.between(from, point.first) * step, size.height - edge - (size.height - 2 * edge) * point.second / 10f)
        drawLine(colours.outlineVariant, Offset(0f, size.height - edge), Offset(size.width, size.height - edge), 1.dp.toPx())
        for (run in runs) {
            run.zipWithNext { a, b -> drawLine(colours.primary, at(a), at(b), 2.dp.toPx(), StrokeCap.Round) }
            for (point in run) drawCircle(colours.primary, 2.dp.toPx(), at(point))
        }
    }
}
