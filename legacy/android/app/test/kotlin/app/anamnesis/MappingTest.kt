package app.anamnesis

import com.google.zxing.qrcode.QRCodeWriter
import com.google.zxing.EncodeHintType
import com.google.zxing.BarcodeFormat
import androidx.core.graphics.createBitmap
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Color
import androidx.exifinterface.media.ExifInterface
import androidx.test.core.app.ApplicationProvider
import androidx.test.ext.junit.runners.AndroidJUnit4
import app.anamnesis.data.fuzzy
import app.anamnesis.data.kind
import app.anamnesis.data.latestDay
import app.anamnesis.data.unknownDate
import app.anamnesis.forms.decimal
import app.anamnesis.forms.forms
import app.anamnesis.text.Format
import app.anamnesis.ui.kit.cleanJpeg
import app.anamnesis.ui.kit.decodeQr
import app.anamnesis.ui.kit.loggedRuns
import app.anamnesis.ui.screens.serverAddress
import java.io.File
import java.time.LocalDate
import java.time.YearMonth
import java.time.ZoneId
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import uniffi.anamnesis_core.*

@RunWith(AndroidJUnit4::class)
class MappingTest {
    private val format = Format(ApplicationProvider.getApplicationContext(), ZoneId.of("UTC"))

    @Test fun `opening and saving a form changes nothing`() {
        val bodies = filled().versions.values.map { it.last().body } + filled().waiting.map { it.proposed.body }
        val kinds = bodies.mapNotNull { body -> forms[body.kind()]?.let { form -> assertEquals(body, form.write(form.read(body), body)); form.kind } }.toSet()
        assertTrue("covers most types: $kinds", kinds.size >= 14)
    }

    @Test fun `parts a form does not show are kept`() {
        val code = Code("atc", "X00", "x")
        val old = Body.Condition(Condition(Term("Old", "de", listOf(code)), ConditionStatus.ACTIVE, null, null, null, null))
        val form = forms.getValue(RecordKind.CONDITION)
        val other = form.write(form.read(old) + ("status" to ConditionStatus.RESOLVED), old) as Body.Condition
        assertEquals(listOf(code), other.value.name.codes)
        val renamed = form.write(form.read(old) + ("name" to "New"), old) as Body.Condition
        assertEquals("a new name must not keep the old code", emptyList<Code>(), renamed.value.name.codes)
    }

    @Test fun `amounts keep every digit and need a unit`() {
        assertEquals("0.50", decimal("0,50"))
        assertNull(decimal("1/2"))
        assertNull(decimal("ten"))
        val regimen = forms.getValue(RecordKind.REGIMEN)
        val base = regimen.blank + mapOf("course" to listOf("c"), "effectiveFrom" to fuzzy(today))
        assertEquals(setOf("dose"), regimen.check(base + ("dose" to Quantity("5", "", null))).keys)
        assertEquals(emptySet<String>(), regimen.check(base).keys)
        assertNull("an empty dose stays empty", (regimen.write(base, null) as Body.Regimen).value.dose)
    }

    @Test fun `a number without a unit is stored as 1 and never shown so`() {
        assertEquals("1.1", format.quantity(Quantity("1.1", "1", null)))
        val lab = forms.getValue(RecordKind.LAB_RESULT)
        val typed = lab.blank + mapOf("test" to "INR", "value" to ResultValue.Number(Quantity("1.1", "", null)))
        assertEquals(emptySet<String>(), lab.check(typed).keys)
        assertEquals("1", ((lab.write(typed, null) as Body.LabResult).value.value as ResultValue.Number).quantity.unit)
        val regimen = forms.getValue(RecordKind.REGIMEN)
        assertEquals("a dose needs a real unit", setOf("dose"), regimen.check(regimen.blank + mapOf("course" to listOf("c"), "effectiveFrom" to fuzzy(today), "dose" to Quantity("2", "1", null))).keys)
    }

    @Test fun `an allergy without a stated certainty says so`() {
        val allergy = Allergy(Term("Latex", null, emptyList()), ReactionKind.ALLERGY, null, Severity.MILD, Certainty.UNKNOWN, null, ActiveStatus.ACTIVE)
        assertTrue(format.subtitle(Body.Allergy(allergy)).endsWith("certainty not stated"))
    }

    @Test fun `schedules counted from the start need an exact day`() {
        val regimen = forms.getValue(RecordKind.REGIMEN)
        val base = regimen.blank + mapOf("course" to listOf("c"), "schedule" to Schedule(ScheduleKind.Cycle(21u, 7u, listOf("08:00")), null))
        assertEquals(setOf("effectiveFrom"), regimen.check(base + ("effectiveFrom" to fuzzy(YearMonth.of(2026, 3)))).keys)
        assertTrue(regimen.check(base + ("effectiveFrom" to fuzzy(LocalDate.of(2026, 3, 1)))).isEmpty())
    }

    @Test fun `dates are only as exact as they were given`() {
        assertEquals("March 2026", format.date(fuzzy(YearMonth.of(2026, 3))))
        assertEquals("2019", format.date(FuzzyDate("2019", null, Precision.YEAR, null)))
        assertEquals("Date unknown", format.date(unknownDate))
        assertEquals(LocalDate.of(2026, 2, 28), fuzzy(YearMonth.of(2026, 2)).latestDay())
    }

    @Test fun `schedules and amounts read as sentences`() {
        assertEquals("<0.5 mmol/L", format.quantity(Quantity("0.5", "mmol/L", Comparator.LESS)))
        assertEquals("When needed for pain, at least 6 hours apart, at most 4 tablets a day", format.schedule(Schedule(ScheduleKind.AsNeeded("pain", 6u, Quantity("4", "tablets", null)), null)))
        assertEquals("Every 2 days, for 7 days", format.schedule(Schedule(ScheduleKind.IntervalDays(2u, emptyList()), ScheduleEnd.AfterDays(7u))))
    }

    @Test fun `the chart line never crosses a day without an entry`() {
        val runs = loggedRuns(mapOf(today to 1, today.minusDays(1) to 0, today.minusDays(3) to 5))
        assertEquals(listOf(listOf(today.minusDays(3)), listOf(today.minusDays(1), today)), runs.map { run -> run.map { it.first } })
    }

    @Test fun `qr codes can be read back`() {
        val small = qrBitmap("7Q4K-2MXD-9TRA-HW3P")
        val scale = 8
        val side = (small.width + 8) * scale
        val grey = ByteArray(side * side) { i ->
            val x = i % side / scale - 4
            val y = i / side / scale - 4
            if (x in 0 until small.width && y in 0 until small.height && small.getPixel(x, y) == Color.BLACK) 0 else -1
        }
        assertEquals("7Q4K-2MXD-9TRA-HW3P", decodeQr(grey, side, side, side))
        assertNull(decodeQr(ByteArray(10_000), 100, 100, 100))
    }

    @Test fun `imported photos are upright and carry no location`() {
        val file = File.createTempFile("photo", ".jpg")
        try {
            // Wide, left half red and right half blue. The tag says: turn a quarter clockwise.
            val wide = Bitmap.createBitmap(80, 40, Bitmap.Config.ARGB_8888).apply { for (x in 0 until 80) for (y in 0 until 40) setPixel(x, y, if (x < 40) Color.RED else Color.BLUE) }
            file.outputStream().use { wide.compress(Bitmap.CompressFormat.JPEG, 100, it) }
            ExifInterface(file).apply {
                setAttribute(ExifInterface.TAG_ORIENTATION, ExifInterface.ORIENTATION_ROTATE_90.toString())
                setLatLong(12.5, 34.5)
                saveAttributes()
            }
            assertNotNull("the original has a location", ExifInterface(file).latLong)
            val clean = cleanJpeg(file.readBytes())!!
            val exif = ExifInterface(clean.inputStream())
            assertNull(exif.latLong)
            assertEquals(0, exif.rotationDegrees)
            val picture = BitmapFactory.decodeByteArray(clean, 0, clean.size)
            assertEquals(40 to 80, picture.width to picture.height)
            assertTrue("red is on top", Color.red(picture.getPixel(20, 10)) > 200 && Color.blue(picture.getPixel(20, 70)) > 200)
        } finally {
            file.delete()
        }
        assertNull(cleanJpeg("not a picture".toByteArray()))
    }

    @Test fun `server addresses must be private or on this computer`() {
        assertEquals("https://records.example", serverAddress(" https://records.example/ "))
        listOf("http://records.example", "records.example", "https://", "https://a@b.example", "ftp://b.example", "https://b.example?q").forEach { assertNull(it, serverAddress(it)) }
    }
}

/** What a scanner sees. */
private fun qrBitmap(text: String): Bitmap {
    val matrix = QRCodeWriter().encode(text, BarcodeFormat.QR_CODE, 0, 0, mapOf(EncodeHintType.MARGIN to 0))
    val pixels = IntArray(matrix.width * matrix.height) { if (matrix[it % matrix.width, it / matrix.width]) Color.BLACK else Color.WHITE }
    return createBitmap(matrix.width, matrix.height).apply { setPixels(pixels, 0, width, 0, 0, width, height) }
}
