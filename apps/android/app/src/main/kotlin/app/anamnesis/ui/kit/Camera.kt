package app.anamnesis.ui.kit

import androidx.compose.runtime.saveable.rememberSaveable
import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.provider.Settings
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.camera.core.CameraSelector
import androidx.camera.core.ImageAnalysis
import androidx.camera.core.ImageCapture
import androidx.camera.core.ImageCaptureException
import androidx.camera.core.ImageProxy
import androidx.camera.core.Preview
import androidx.camera.core.UseCase
import androidx.camera.lifecycle.ProcessCameraProvider
import androidx.camera.view.PreviewView
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.PhotoCamera
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.content.ContextCompat
import androidx.lifecycle.compose.LifecycleResumeEffect
import androidx.lifecycle.compose.LocalLifecycleOwner
import app.anamnesis.R
import com.google.zxing.BarcodeFormat
import com.google.zxing.BinaryBitmap
import com.google.zxing.DecodeHintType
import com.google.zxing.PlanarYUVLuminanceSource
import com.google.zxing.ReaderException
import com.google.zxing.common.HybridBinarizer
import com.google.zxing.qrcode.QRCodeReader
import java.util.concurrent.Executor
import java.util.concurrent.Executors
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException
import kotlinx.coroutines.suspendCancellableCoroutine

/** Asks for the camera at once, shows [content] when it may be used, and explains itself otherwise. */
@Composable
fun WithCamera(why: Int, modifier: Modifier = Modifier, content: @Composable () -> Unit) {
    val context = LocalContext.current
    fun allowed() = ContextCompat.checkSelfPermission(context, Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED
    var granted by remember { mutableStateOf(allowed()) }
    var refused by remember { mutableStateOf(false) }
    val ask = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted = it; refused = !it }
    var asked by rememberSaveable { mutableStateOf(false) }
    LaunchedEffect(Unit) { if (!asked && !granted) { asked = true; ask.launch(Manifest.permission.CAMERA) } }
    LifecycleResumeEffect(Unit) {
        granted = allowed()
        onPauseOrDispose {}
    }
    if (granted) content()
    else Box(modifier.fillMaxSize(), Alignment.Center) {
        Blank(Icons.Rounded.PhotoCamera, stringResource(why), action = stringResource(if (refused) R.string.open_settings else R.string.allow_camera)) {
            if (refused) context.startActivity(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", context.packageName, null)))
            else ask.launch(Manifest.permission.CAMERA)
        }
    }
}

/** Live preview that reports the first QR code it sees. Frames are read in memory and dropped. */
@Composable
fun QrScanner(modifier: Modifier = Modifier, onFound: (String) -> Unit) {
    val found by rememberUpdatedState(onFound)
    val analysis = remember { ImageAnalysis.Builder().setBackpressureStrategy(ImageAnalysis.STRATEGY_KEEP_ONLY_LATEST).build() }
    val main = ContextCompat.getMainExecutor(LocalContext.current)
    DisposableEffect(analysis) {
        val worker = Executors.newSingleThreadExecutor()
        var done = false
        analysis.setAnalyzer(worker) { frame ->
            val text = frame.use(::readQr)
            if (text != null) main.execute {
                if (!done) {
                    done = true
                    found(text)
                }
            }
        }
        onDispose {
            done = true
            analysis.clearAnalyzer()
            worker.shutdown()
        }
    }
    CameraPreview(modifier, analysis)
}

private fun readQr(frame: ImageProxy): String? {
    val plane = frame.planes[0]
    val bytes = ByteArray(plane.buffer.remaining()).also { plane.buffer.get(it) }
    return decodeQr(bytes, plane.rowStride, frame.width, minOf(frame.height, bytes.size / plane.rowStride))
}

fun decodeQr(luminance: ByteArray, stride: Int, width: Int, height: Int): String? = try {
    val source = PlanarYUVLuminanceSource(luminance, stride, height, 0, 0, width, height, false)
    val hints = mapOf(DecodeHintType.TRY_HARDER to true, DecodeHintType.POSSIBLE_FORMATS to listOf(BarcodeFormat.QR_CODE))
    QRCodeReader().decode(BinaryBitmap(HybridBinarizer(source)), hints).text
} catch (_: ReaderException) {
    null
}

/** Takes photos straight into memory, so no unencrypted picture reaches the gallery or a cache folder. */
class PhotoTaker {
    internal val capture = ImageCapture.Builder().setCaptureMode(ImageCapture.CAPTURE_MODE_MAXIMIZE_QUALITY).setJpegQuality(92).build()

    /** JPEG bytes, with the camera's rotation tag. */
    suspend fun take(executor: Executor): ByteArray = suspendCancellableCoroutine { result ->
        capture.takePicture(
            executor,
            object : ImageCapture.OnImageCapturedCallback() {
                override fun onCaptureSuccess(image: ImageProxy) =
                    result.resume(image.use { picture -> picture.planes[0].buffer.let { buffer -> ByteArray(buffer.remaining()).also { buffer.get(it) } } })

                override fun onError(error: ImageCaptureException) = result.resumeWithException(error)
            },
        )
    }
}

@Composable
fun PhotoPreview(taker: PhotoTaker, modifier: Modifier = Modifier) = CameraPreview(modifier, taker.capture)

@Composable
private fun CameraPreview(modifier: Modifier, use: UseCase) {
    val context = LocalContext.current
    val owner = LocalLifecycleOwner.current
    val view = remember { PreviewView(context) }
    var provider by remember { mutableStateOf<ProcessCameraProvider?>(null) }
    LaunchedEffect(Unit) {
        val future = ProcessCameraProvider.getInstance(context)
        future.addListener({ provider = future.get() }, ContextCompat.getMainExecutor(context))
    }
    DisposableEffect(provider) {
        val camera = provider
        if (camera != null) {
            val preview = Preview.Builder().build().apply { surfaceProvider = view.surfaceProvider }
            val selector = if (camera.hasCamera(CameraSelector.DEFAULT_BACK_CAMERA)) CameraSelector.DEFAULT_BACK_CAMERA else CameraSelector.DEFAULT_FRONT_CAMERA
            if (camera.hasCamera(selector)) camera.bindToLifecycle(owner, selector, preview, use)
        }
        onDispose { camera?.unbindAll() }
    }
    AndroidView({ view }, modifier)
}
