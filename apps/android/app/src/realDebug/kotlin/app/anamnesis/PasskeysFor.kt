package app.anamnesis

import android.app.Activity
import android.app.AlertDialog
import android.app.Application
import android.util.Base64
import app.anamnesis.data.AppSettings
import app.anamnesis.data.Cancelled
import app.anamnesis.data.PasskeyUnavailable
import app.anamnesis.data.Passkeys
import java.io.ByteArrayOutputStream
import java.io.File
import java.math.BigInteger
import java.security.KeyFactory
import java.security.KeyPairGenerator
import java.security.MessageDigest
import java.security.SecureRandom
import java.security.Signature
import java.security.interfaces.ECPrivateKey
import java.security.interfaces.ECPublicKey
import java.security.spec.ECGenParameterSpec
import java.security.spec.PKCS8EncodedKeySpec
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject

/**
 * Real passkeys need a server with a domain. To try the app with a server on this computer, a debug build can use
 * passkeys made in software: `adb shell setprop debug.anamnesis.passkey creation` (or `signin`, or `none`: when the
 * passkey gives the output that protects the records). Without that setting it uses the phone's own.
 *
 * This file is only in the debug build. `checkSoftwarePasskey` looks for [SOFTWARE_PASSKEY] in the finished apps.
 */
fun passkeysFor(app: Application, settings: AppSettings): Passkeys {
    val real = CredentialManagerPasskeys(app)
    val soft = SoftwarePasskeys(File(app.noBackupFilesDir, SOFTWARE_PASSKEY)) { settings.serverUrl }
    return object : Passkeys {
        private fun kind() = ProcessBuilder("getprop", "debug.anamnesis.passkey").start().inputStream.bufferedReader().readText().trim()

        override suspend fun create(activity: Activity, optionsJson: String): String {
            val kind = withContext(Dispatchers.IO) { kind() }
            if (kind.isEmpty()) return real.create(activity, optionsJson)
            confirm(activity, "Make a test passkey?")
            return withContext(Dispatchers.IO) { soft.create(optionsJson, kind) }
        }

        override suspend fun get(activity: Activity, optionsJson: String): String {
            if (withContext(Dispatchers.IO) { kind() }.isEmpty()) return real.get(activity, optionsJson)
            confirm(activity, "Use the test passkey?")
            return withContext(Dispatchers.IO) { soft.get(optionsJson) }
        }
    }
}

const val SOFTWARE_PASSKEY = "anamnesis-software-passkey-for-debug-builds-only"

private suspend fun confirm(activity: Activity, question: String) = withContext(Dispatchers.Main) {
    suspendCancellableCoroutine { waiting ->
        val dialog = AlertDialog.Builder(activity).setMessage(question)
            .setPositiveButton("OK") { _, _ -> waiting.resume(Unit) }
            .setNegativeButton("Cancel") { _, _ -> waiting.resumeWithException(Cancelled()) }
            .setCancelable(false)
            .show()
        waiting.invokeOnCancellation { activity.runOnUiThread { dialog.dismiss() } }
    }
}

/** Passkeys in a plain file, which the test program also reads to act as another phone. [origin] is the server's address, as a browser would send it. */
class SoftwarePasskeys(private val file: File, private val origin: () -> String) {
    private fun all(): JSONArray = if (file.exists()) JSONArray(file.readText()) else JSONArray()
    private fun JSONArray.objects() = (0 until length()).map { getJSONObject(it) }

    fun create(optionsJson: String, kind: String): String {
        val options = JSONObject(optionsJson)
        val pair = KeyPairGenerator.getInstance("EC").apply { initialize(ECGenParameterSpec("secp256r1")) }.generateKeyPair()
        val id = ByteArray(32).also { SecureRandom().nextBytes(it) }
        val passkey = JSONObject()
            .put("id", id.text()).put("key", pair.private.encoded.text()).put("scalar", (pair.private as ECPrivateKey).s.fixed().text()).put("secret", ByteArray(32).also { SecureRandom().nextBytes(it) }.text())
            .put("user", options.getJSONObject("user").getString("id")).put("rp", options.getJSONObject("rp").getString("id")).put("kind", kind)
        val point = (pair.public as ECPublicKey).w
        // COSE key: {1: 2, 3: -7, -1: 1, -2: x, -3: y}
        val cose = bytes(0xa5, 1, 2, 3, 0x26, 0x20, 1, 0x21, 0x58, 32) + point.affineX.fixed() + bytes(0x22, 0x58, 32) + point.affineY.fixed()
        val authData = authData(passkey, 0x40) + ByteArray(16) + bytes(0, id.size) + id + cose
        // {"fmt": "none", "attStmt": {}, "authData": ...}
        val attestation = bytes(0xa3, 0x63) + "fmt".toByteArray() + bytes(0x64) + "none".toByteArray() + bytes(0x67) + "attStmt".toByteArray() +
            bytes(0xa0, 0x68) + "authData".toByteArray() + bytes(0x59, authData.size shr 8, authData.size and 0xff) + authData
        file.writeText(all().put(passkey).toString())
        val response = JSONObject()
            .put("clientDataJSON", clientData("webauthn.create", options).text())
            .put("attestationObject", attestation.text())
            .put("transports", JSONArray(listOf("internal", "hybrid")))
        return answer(passkey, response, output(passkey, options).takeIf { kind == "creation" })
    }

    /** The newest passkey that fits, as if the person had picked it. */
    fun get(optionsJson: String): String {
        val options = JSONObject(optionsJson)
        val allowed = options.optJSONArray("allowCredentials")?.objects().orEmpty().map { it.getString("id") }
        val passkey = all().objects().lastOrNull { it.getString("rp") == options.getString("rpId") && (allowed.isEmpty() || it.getString("id") in allowed) }
            ?: throw PasskeyUnavailable(noneFound = true)
        val clientData = clientData("webauthn.get", options)
        val authData = authData(passkey, 0)
        val signature = Signature.getInstance("SHA256withECDSA").run {
            initSign(KeyFactory.getInstance("EC").generatePrivate(PKCS8EncodedKeySpec(passkey.getString("key").bytes())))
            update(authData + sha256(clientData))
            sign()
        }
        val response = JSONObject()
            .put("clientDataJSON", clientData.text()).put("authenticatorData", authData.text())
            .put("signature", signature.text()).put("userHandle", passkey.getString("user"))
        return answer(passkey, response, output(passkey, options).takeIf { passkey.getString("kind") != "none" })
    }

    private fun answer(passkey: JSONObject, response: JSONObject, output: String?): String {
        val prf = JSONObject().put("enabled", true)
        if (output != null) prf.put("results", JSONObject().put("first", output))
        return JSONObject()
            .put("id", passkey.getString("id")).put("rawId", passkey.getString("id")).put("type", "public-key")
            .put("response", response).put("clientExtensionResults", JSONObject().put("prf", prf)).toString()
    }

    /** The same salt gives the same output, as a real passkey does. */
    private fun output(passkey: JSONObject, options: JSONObject): String {
        val salt = options.getJSONObject("extensions").getJSONObject("prf").getJSONObject("eval").getString("first").bytes()
        return sha256(passkey.getString("secret").bytes() + salt).text()
    }

    private fun clientData(type: String, options: JSONObject) =
        JSONObject().put("type", type).put("challenge", options.getString("challenge")).put("origin", origin().trimEnd('/')).put("crossOrigin", false).toString().toByteArray()

    /** Flags: the person is there (1) and was recognised (4). The counter stays 0, as with synced passkeys. */
    private fun authData(passkey: JSONObject, flags: Int) = sha256(passkey.getString("rp").toByteArray()) + bytes(5 or flags, 0, 0, 0, 0)

    private fun sha256(data: ByteArray) = MessageDigest.getInstance("SHA-256").digest(data)
    private fun bytes(vararg values: Int) = ByteArrayOutputStream().apply { values.forEach(::write) }.toByteArray()
    private fun BigInteger.fixed() = toByteArray().let { if (it.size > 32) it.copyOfRange(it.size - 32, it.size) else ByteArray(32 - it.size) + it }
    private fun ByteArray.text() = Base64.encodeToString(this, FLAGS)
    private fun String.bytes() = Base64.decode(this, FLAGS)

    private companion object { const val FLAGS = Base64.URL_SAFE or Base64.NO_PADDING or Base64.NO_WRAP }
}
