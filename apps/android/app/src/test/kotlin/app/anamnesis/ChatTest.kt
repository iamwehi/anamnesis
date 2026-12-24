package app.anamnesis

import uniffi.anamnesis_core.RecordKind
import app.anamnesis.data.fuzzy
import android.app.Application
import androidx.test.core.app.ApplicationProvider
import androidx.test.ext.junit.runners.AndroidJUnit4
import app.anamnesis.data.ownDraft
import app.anamnesis.text.Format
import app.anamnesis.ui.screens.ChatModel
import app.anamnesis.ui.screens.questionAbout
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import uniffi.anamnesis_core.Body
import uniffi.anamnesis_core.Collection
import uniffi.anamnesis_core.SymptomEntry
import uniffi.anamnesis_ffi.AppException
import uniffi.anamnesis_ffi.ApprovalScope

@RunWith(AndroidJUnit4::class)
class ChatTest {
    @get:Rule val main = MainThreadRule()
    private val app: Application = ApplicationProvider.getApplicationContext()
    private val repo = filled()

    private suspend fun ChatModel.idle() = busy.first { !it }
    private suspend fun ChatModel.asked(text: String) { send(text); idle() }
    private suspend fun ChatModel.lines(count: Int) = ready { it.lines.size == count }

    @Test fun `a question and its answer are stored together`() = runTest {
        val model = ChatModel(repo, null)
        model.asked("  Why was my dose lowered? ")
        val lines = model.lines(2).lines
        assertEquals("Why was my dose lowered?", lines[0].message.text)
        assertEquals(2, lines[1].records.size)
        assertEquals("one chat, made with the first question", 1, repo.chats().size)
    }

    @Test fun `the emergency note comes also without a network`() = runTest {
        repo.chatFailure = AppException.Offline()
        val model = ChatModel(repo, null)
        model.asked("I have chest pain")
        assertNotNull(model.live.value.emergency)
        assertEquals(R.string.chat_offline, model.live.value.problem!!.id)
        assertTrue("the question is kept", model.lines(1).unanswered)
    }

    @Test fun `each failure has its own words, and trying again does not ask twice`() = runTest {
        val model = ChatModel(repo, null)
        for ((failure, words) in listOf(
            AppException.Refused("too many requests") to R.string.chat_refused, AppException.Attestation("x") to R.string.error_attestation,
            AppException.Conflict() to R.string.chat_changed, AppException.Other("x") to R.string.chat_failed,
        )) {
            repo.chatFailure = failure
            if (model.live.value.sending == null) model.asked("Why was my dose lowered?") else { model.retry(); model.idle() }
            assertEquals(words, model.live.value.problem!!.id)
            model.lines(1)
        }
        repo.chatFailure = null
        model.retry()
        model.idle()
        assertNull(model.live.value.problem)
        model.lines(2)
    }

    @Test fun `only what stays ticked is shared`() = runTest {
        repo.create(ownDraft(repo.get("private")!!.body, Collection.SENSITIVE))
        val model = ChatModel(repo, null)
        model.asked("What about my mood?")
        val request = model.ready { it.approval != null }.approval!!
        assertEquals(2, request.items.size)
        val keep = request.items.last().versionId
        // An id that was never on the list is not passed on either.
        model.decide(request, setOf(keep, "something else"), ApprovalScope.THIS_ANSWER)
        model.idle()
        assertEquals(listOf(keep), repo.lastAllowed)
        assertTrue(model.lines(2).lines.last().message.usedSensitive)
        model.asked("And my mood before that?")
        assertNotNull("asked again, because it was for one answer", model.ready { it.approval != null }.approval)
    }

    @Test fun `an approval for the chat ends when the person leaves it`() = runTest {
        val model = ChatModel(repo, null)
        model.asked("What about my mood?")
        val request = model.ready { it.approval != null }.approval!!
        model.decide(request, request.items.map { it.versionId }.toSet(), ApprovalScope.THIS_CHAT)
        model.idle()
        model.asked("And my mood now?")
        assertNull(model.lines(4).approval)
        val chat = repo.chats().single().id
        model.onCleared()
        assertEquals(listOf(chat), repo.closed)
        val again = ChatModel(repo, chat)
        again.lines(4)
        again.asked("My mood once more?")
        assertNotNull(again.ready { it.approval != null }.approval)
    }

    @Test fun `a page made again still has the open question`() = runTest {
        val model = ChatModel(repo, null)
        model.asked("What about my mood?")
        val request = model.ready { it.approval != null }.approval!!
        assertEquals(request, ChatModel(repo, repo.chats().single().id).ready { it.approval != null }.approval)
    }

    @Test fun `deleting a record takes its answers out of the chat`() = runTest {
        val model = ChatModel(repo, null)
        model.asked("Why was my dose lowered?")
        repo.deleteForever(model.lines(2).lines.last().message.cites.first())
        assertTrue(model.lines(1).unanswered)
    }

    @Test fun `a question never starts with a private name`() = runTest {
        val format = Format(app, zone)
        assertNull(repo.questionAbout(repo.get("private")!!, format))
        assertFalse(repo.questionAbout(repo.get("lab")!!, format).isNullOrBlank())
        // A general entry of a sensitive symptom has that symptom's name as its title.
        val symptom = repo.list(RecordKind.SYMPTOM).first()
        val hidden = repo.create(ownDraft(symptom.body, Collection.SENSITIVE))
        val entry = repo.create(ownDraft(Body.SymptomEntry(SymptomEntry(hidden.envelope.id, fuzzy(noon, zone), 3u, null, emptyList(), emptyList()))))
        assertNull(repo.questionAbout(entry, format))
    }
}
