package app.anamnesis.ui.kit

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.RoundRect
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.drawText
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.unit.dp
import app.anamnesis.text.rememberFormat
import java.time.LocalDate
import java.time.temporal.ChronoUnit
import kotlin.math.floor
import kotlin.math.pow

/** Three round marks that hold every value. Amounts start at zero, because the length of a bar is what is read. */
fun marks(lowest: Double, highest: Double, fromZero: Boolean, inMinutes: Boolean = false): List<Double> {
    val steps = if (inMinutes) sequenceOf(60.0, 120.0, 180.0, 240.0, 360.0, 720.0, 1440.0)
    else generateSequence(0) { it + 1 }.flatMap { power -> sequenceOf(1.0, 2.0, 5.0).map { it * 10.0.pow(power) } }
    fun low(step: Double) = if (fromZero) 0.0 else floor(lowest / step) * step
    val step = steps.first { low(it) + 2 * it >= highest }
    return List(3) { low(step) + it * step }
}

/** One value a day: bars for amounts, a line for the rest. A day without a value stays empty in both. */
@Composable
fun DailyChart(
    from: LocalDate, to: LocalDate, days: Map<LocalDate, Double>, bars: Boolean, marks: List<Double>, axis: (Double) -> String, spoken: String,
    picked: LocalDate?, onPick: (LocalDate) -> Unit, modifier: Modifier = Modifier,
) {
    val colours = MaterialTheme.colorScheme
    val format = rememberFormat()
    val measurer = rememberTextMeasurer()
    val labels = MaterialTheme.typography.labelSmall.copy(color = colours.onSurfaceVariant)
    val total = ChronoUnit.DAYS.between(from, to).toInt() + 1
    val pick by rememberUpdatedState(onPick)
    val density = LocalDensity.current
    // Room for the labels grows with the text size.
    val left = with(density) { marks.maxOf { measurer.measure(axis(it), labels).size.width } + 8.dp.toPx() }
    val line = with(density) { measurer.measure("0", labels).size.height + 4.dp.toPx() }
    val runs = remember(days) { loggedRuns(days) }
    Canvas(
        modifier.fillMaxWidth().height(150.dp + with(density) { line.toDp() }).semantics { contentDescription = spoken }.pointerInput(from, to, left) {
            detectTapGestures { at -> pick(from.plusDays(((at.x - left) / ((size.width - left) / total)).toInt().coerceIn(0, total - 1).toLong())) }
        },
    ) {
        val top = line / 2
        val bottom = size.height - line - 4.dp.toPx()
        val slot = (size.width - left) / total
        fun x(day: LocalDate) = left + (ChronoUnit.DAYS.between(from, day) + 0.5f) * slot
        fun y(value: Double) = bottom - (bottom - top) * ((value - marks.first()) / (marks.last() - marks.first())).toFloat()

        for (mark in marks) {
            drawLine(colours.outlineVariant, Offset(left, y(mark)), Offset(size.width, y(mark)), 1.dp.toPx())
            val text = measurer.measure(axis(mark), labels)
            drawText(text, topLeft = Offset(left - text.size.width - 8.dp.toPx(), y(mark) - text.size.height / 2))
        }
        for ((day, atEnd) in listOf(from to false, to to true)) {
            val text = measurer.measure(format.dayShort(day), labels)
            drawText(text, topLeft = Offset(if (atEnd) size.width - text.size.width else left, bottom + 6.dp.toPx()))
        }
        picked?.let { drawLine(colours.outline, Offset(x(it), top), Offset(x(it), bottom), 1.dp.toPx()) }
        if (bars) {
            val width = (slot - 2.dp.toPx()).coerceIn(slot * 0.7f, 16.dp.toPx().coerceAtLeast(slot * 0.7f))
            for ((day, value) in days) {
                val round = CornerRadius(minOf(4.dp.toPx(), width / 2))
                val bar = RoundRect(Rect(Offset(x(day) - width / 2, y(value)), Size(width, bottom - y(value))), topLeft = round, topRight = round)
                drawPath(Path().apply { addRoundRect(bar) }, if (picked == null || day == picked) colours.primary else colours.primary.copy(alpha = 0.55f))
            }
        } else for (run in runs) {
            run.zipWithNext { a, b -> drawLine(colours.primary, Offset(x(a.first), y(a.second)), Offset(x(b.first), y(b.second)), 2.dp.toPx(), StrokeCap.Round) }
            val dot = if (total > 60) 2.dp.toPx() else 4.dp.toPx()
            for ((day, value) in run) drawCircle(colours.primary, if (day == picked) dot * 1.5f else dot, Offset(x(day), y(value)))
        }
    }
}
