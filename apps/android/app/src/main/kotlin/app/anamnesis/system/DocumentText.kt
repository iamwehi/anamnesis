package app.anamnesis.system

import android.content.Context
import android.graphics.Bitmap
import app.anamnesis.data.Problem
import app.anamnesis.ui.eachPage
import com.google.mlkit.common.MlKit
import com.google.mlkit.vision.common.InputImage
import com.google.mlkit.vision.text.TextRecognition
import com.google.mlkit.vision.text.TextRecognizer
import com.google.mlkit.vision.text.latin.TextRecognizerOptions
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.withContext
import uniffi.hl_mobile.TextPiece
import uniffi.hl_mobile.pageText

/** The text of a scan. [left] pages were not read, because there are too many. */
class DocumentText(val text: String, val left: Int = 0)

fun interface TextReader { suspend fun read(data: ByteArray): DocumentText }

private var started = false

/** Reads on this phone, with a model that is part of the app. Nothing is sent anywhere. */
class PhoneTextReader(private val context: Context) : TextReader {
    /** What can be seen on the pages. A PDF can also hold text that nobody sees, so its pages are read like pictures. */
    override suspend fun read(data: ByteArray): DocumentText {
        val failed = Problem("This file cannot be read", "It stays saved. You can still write entries by hand.")
        withContext(Dispatchers.Main) { if (!started) { MlKit.initialize(context.applicationContext); started = true } }
        return TextRecognition.getClient(TextRecognizerOptions.DEFAULT_OPTIONS).use { reader ->
            val (texts, count) = try { eachPage(context, data) { page(reader, it) } } catch (e: CancellationException) { throw e } catch (_: Exception) { throw failed }
            if (texts.isEmpty()) throw failed
            DocumentText(texts.filter { it.isNotEmpty() }.joinToString("\n\n"), count - texts.size)
        }
    }

    private suspend fun page(reader: TextRecognizer, page: Bitmap): String {
        val found = suspendCancellableCoroutine { done ->
            reader.process(InputImage.fromBitmap(page, 0)).addOnSuccessListener { done.resume(it) }.addOnFailureListener { done.resumeWithException(it) }
        }
        return withContext(Dispatchers.Default) {
            pageText(found.textBlocks.flatMap { it.lines }.mapNotNull { line ->
                val box = line.boundingBox ?: return@mapNotNull null
                TextPiece(line.text, box.left.toDouble(), box.top.toDouble(), box.bottom.toDouble())
            })
        }
    }
}
