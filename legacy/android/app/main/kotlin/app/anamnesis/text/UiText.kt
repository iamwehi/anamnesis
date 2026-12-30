package app.anamnesis.text

import uniffi.anamnesis_ffi.SecureStoreException
import android.content.Context
import androidx.annotation.StringRes
import androidx.compose.runtime.Composable
import androidx.compose.ui.res.stringResource
import app.anamnesis.R
import app.anamnesis.data.PasskeyUnavailable
import uniffi.anamnesis_ffi.AppException

/** Text a view model wants shown, before it is turned into words. */
data class UiText(@param:StringRes val id: Int, val args: List<Any> = emptyList()) {
    constructor(@StringRes id: Int, vararg args: Any) : this(id, args.toList())

    fun resolve(context: Context): String = context.getString(id, *args.toTypedArray())
}

@Composable
fun UiText.resolve(): String = stringResource(id, *args.toTypedArray())

/** Plain words for a failure. Never includes record contents. */
fun describeError(error: Throwable): UiText = when (error) {
    is AppException.Offline -> UiText(R.string.error_offline)
    is AppException.SignedOut -> UiText(R.string.error_signed_out)
    is AppException.PasskeyNeeded -> UiText(R.string.error_passkey_needed)
    is AppException.PasskeyUnsuitable -> UiText(R.string.error_passkey_unsuitable)
    is AppException.OthersMustSignOut -> UiText(R.string.others_must_sign_out)
    is AppException.ServerRestored -> UiText(R.string.error_restored)
    is AppException.Refused -> UiText(R.string.error_refused, error.detail)
    is AppException.Rules -> error.violations.firstOrNull()
        ?.let { UiText(R.string.error_rule, it.message) } ?: UiText(R.string.error_unknown)
    is AppException.Conflict -> UiText(R.string.error_conflict)
    is AppException.Attestation -> UiText(R.string.error_attestation)
    is AppException.StorageUnavailable, is SecureStoreException -> UiText(R.string.error_storage)
    is AppException.LocalDataLost -> UiText(R.string.error_data_lost)
    is AppException.Other -> UiText(R.string.error_other, error.detail)
    is PasskeyUnavailable -> UiText(if (error.noneFound) R.string.error_no_passkey else R.string.error_passkey_unsupported)
    else -> UiText(R.string.error_unknown)
}
