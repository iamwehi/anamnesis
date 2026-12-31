package app.anamnesis

import androidx.test.ext.junit.runners.AndroidJUnit4
import app.anamnesis.ui.Talk
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.Dispatchers
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith

/** "Stop" while the chat is still being opened, for example behind a sync. */
@RunWith(AndroidJUnit4::class)
class TalkTest {
    private fun until(what: String, check: () -> Boolean) {
        repeat(500) { if (check()) return; Thread.sleep(10) }
        throw AssertionError(what)
    }

    @Test fun `a stopped message is never sent`() {
        val (asked, go) = CountDownLatch(1) to CountDownLatch(1)
        val test = TestApp(work = Dispatchers.IO) { health, person, _ -> asked.countDown(); go.await(5, TimeUnit.SECONDS); writtenChat(health, person) }.start()
        val talk = Talk(test.model, test.model.people[0].id)
        talk.draft = "This must not go out"
        talk.say()
        assertTrue(asked.await(5, TimeUnit.SECONDS))
        talk.stop()
        assertNull(talk.sending)
        assertEquals("This must not go out", talk.draft)
        go.countDown()
        Thread.sleep(300)
        assertTrue(talk.lines.isEmpty())
        // The answers are given one after the other. The first one is still there, so nothing was asked before.
        talk.draft = "She has a headache"
        talk.say()
        until("no answer") { talk.lines.size == 2 }
        assertEquals("She has a headache", talk.lines[0].text)
        assertTrue(talk.lines[1].text.contains("check the card"))
        assertEquals(1, talk.lines[1].cards.size)
        assertNull(talk.problem)
    }
}
