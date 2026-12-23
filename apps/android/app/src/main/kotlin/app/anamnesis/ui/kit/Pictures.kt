package app.anamnesis.ui.kit

import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.ImageDecoder
import android.graphics.Matrix
import android.graphics.pdf.PdfRenderer
import android.os.ParcelFileDescriptor
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.rememberTransformableState
import androidx.compose.foundation.gestures.transformable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.FilterQuality
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.core.graphics.createBitmap
import androidx.exifinterface.media.ExifInterface
import app.anamnesis.R
import com.google.zxing.BarcodeFormat
import com.google.zxing.EncodeHintType
import com.google.zxing.qrcode.QRCodeWriter
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.IOException
import java.nio.ByteBuffer
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

private const val MAX_SIDE = 2400

private const val MAX_IMPORT_SIDE = 4000

/**
 * Any picture this device can read, HEIC included, as an upright JPEG. Drawing it again leaves out everything else in
 * the file, such as where and when it was taken. Null when it is not a readable picture.
 */
fun cleanJpeg(data: ByteArray): ByteArray? = try {
    // The decoder applies the rotation tag itself.
    val picture = ImageDecoder.decodeBitmap(ImageDecoder.createSource(ByteBuffer.wrap(data))) { decoder, info, _ ->
        decoder.allocator = ImageDecoder.ALLOCATOR_SOFTWARE
        val scale = MAX_IMPORT_SIDE / maxOf(info.size.width, info.size.height).toFloat()
        if (scale < 1) decoder.setTargetSize((info.size.width * scale).toInt().coerceAtLeast(1), (info.size.height * scale).toInt().coerceAtLeast(1))
    }
    // JPEG has no transparency: without this, clear areas would turn black.
    val opaque = if (!picture.hasAlpha()) picture else createBitmap(picture.width, picture.height).also {
        Canvas(it).apply { drawColor(Color.WHITE); drawBitmap(picture, 0f, 0f, null) }
    }
    ByteArrayOutputStream().also { opaque.compress(Bitmap.CompressFormat.JPEG, 92, it) }.toByteArray()
} catch (_: IOException) {
    null
}

/** Pages of a document as pictures. Large ones are made smaller so they fit in memory. */
suspend fun pages(context: Context, data: ByteArray, mediaType: String): List<Bitmap> = withContext(Dispatchers.IO) {
    if (mediaType == "application/pdf") pdfPages(context, data) else listOfNotNull(photo(data))
}

private fun photo(data: ByteArray): Bitmap? {
    val size = BitmapFactory.Options().apply { inJustDecodeBounds = true }
    BitmapFactory.decodeByteArray(data, 0, data.size, size)
    var sample = 1
    while (maxOf(size.outWidth, size.outHeight) / (sample * 2) >= MAX_SIDE) sample *= 2
    val picture = BitmapFactory.decodeByteArray(data, 0, data.size, BitmapFactory.Options().apply { inSampleSize = sample }) ?: return null
    val turn = ExifInterface(ByteArrayInputStream(data)).rotationDegrees
    if (turn == 0) return picture
    return Bitmap.createBitmap(picture, 0, 0, picture.width, picture.height, Matrix().apply { postRotate(turn.toFloat()) }, true)
}

private fun pdfPages(context: Context, data: ByteArray): List<Bitmap> {
    // The renderer needs a real file. It is unlinked as soon as it is open, so no readable copy stays behind.
    val file = File.createTempFile("page", null, context.noBackupFilesDir)
    val open = try {
        file.writeBytes(data)
        ParcelFileDescriptor.open(file, ParcelFileDescriptor.MODE_READ_ONLY)
    } finally {
        file.delete()
    }
    return PdfRenderer(open).use { pdf ->
        (0 until minOf(pdf.pageCount, 20)).map { index ->
            pdf.openPage(index).use { page ->
                val scale = 1600f / maxOf(page.width, page.height)
                createBitmap((page.width * scale).toInt().coerceAtLeast(1), (page.height * scale).toInt().coerceAtLeast(1)).also {
                    it.eraseColor(Color.WHITE)
                    page.render(it, null, null, PdfRenderer.Page.RENDER_MODE_FOR_DISPLAY)
                }
            }
        }
    }
}

/** A page that can be pinched and dragged. */
@Composable
fun ZoomablePage(page: Bitmap, description: String, modifier: Modifier = Modifier) {
    var zoom by remember(page) { mutableFloatStateOf(1f) }
    var move by remember(page) { mutableStateOf(Offset.Zero) }
    val gesture = rememberTransformableState { change, pan, _ ->
        zoom = (zoom * change).coerceIn(1f, 6f)
        move = if (zoom == 1f) Offset.Zero else move + pan
    }
    Box(modifier.fillMaxWidth().clipToBounds().transformable(gesture, canPan = { zoom > 1f })) {
        Image(
            page.asImageBitmap(), description,
            Modifier.fillMaxWidth().aspectRatio(page.width / page.height.toFloat())
                .graphicsLayer(scaleX = zoom, scaleY = zoom, translationX = move.x, translationY = move.y),
        )
    }
}

fun qrBitmap(text: String): Bitmap {
    val matrix = QRCodeWriter().encode(text, BarcodeFormat.QR_CODE, 0, 0, mapOf(EncodeHintType.MARGIN to 0))
    val pixels = IntArray(matrix.width * matrix.height) { if (matrix[it % matrix.width, it / matrix.width]) Color.BLACK else Color.WHITE }
    return createBitmap(matrix.width, matrix.height).apply { setPixels(pixels, 0, width, 0, 0, width, height) }
}

/** Always black on white with a border, also in the dark theme, because many scanners need it. */
@Composable
fun QrCode(text: String, modifier: Modifier = Modifier) {
    val code = remember(text) { qrBitmap(text).asImageBitmap() }
    Box(modifier.aspectRatio(1f).background(androidx.compose.ui.graphics.Color.White, RoundedCornerShape(20.dp)).padding(24.dp)) {
        Image(code, stringResource(R.string.qr_code), Modifier.fillMaxSize(), filterQuality = FilterQuality.None)
    }
}
