package app.anamnesis.data

import app.anamnesis.system.Cancelled
import kotlinx.coroutines.CancellationException
import uniffi.hl_mobile.Failure

/** An error in words the user can act on. */
data class Problem(val title: String, val text: String) : Exception(title) {
    companion object {
        /** Null for a cancelled action, which needs no message. */
        fun of(error: Throwable): Problem? = when (error) {
            is Problem -> error
            is Cancelled, is CancellationException -> null
            is Failure.Offline -> Problem("You are offline", "This needs an internet connection. Your records still work without one.")
            is Failure.Usage -> Problem("Please check this", error.text.asSentence())
            is Failure.Refused -> Problem("Not allowed", error.text.asSentence())
            is Failure.Conflict -> Problem("Please look again", error.text.asSentence())
            is Failure.Server -> Problem("The server did not accept this", error.text.asSentence())
            is Failure.Damaged -> Problem("Something in the record is damaged", error.text.asSentence())
            is Failure.NoRecord -> Problem("Something went wrong", error.text.asSentence())
            is Failure.Other -> Problem("Something went wrong", error.text.asSentence())
            else -> Problem("Something went wrong", "Please try again.")
        }
        val unsuitablePasskey get() = Problem("This passkey cannot open encrypted data", "This password manager cannot do it. Choose another one, for example Google Password Manager.")
    }
}
