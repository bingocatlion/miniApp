package co.mp.sdk

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeout
import kotlinx.coroutines.yield
import org.junit.Assert.assertEquals
import org.junit.Assert.assertSame
import org.junit.Assert.fail
import org.junit.Test

class NativeAppBindingTest {
    /** Requires login only after a valid unbound ticket and retries the same ticket. */
    @Test
    fun retriesTheOriginalTicketWhenAuthenticationSucceeds() = runBlocking {
        val calls = mutableListOf<Pair<String, String>>()
        val session = AutoCloseable { error("the caller owns the returned session") }
        val binding = NativeAppBinding(
            bindApp = { appId, ticket ->
                calls += appId to ticket
                if (calls.size == 1) throw NativeAccountException.Platform(9011)
                session
            },
            logout = { error("a successful login stays active") },
        )
        var dialogs = 0
        val result = binding.bind("app", "ticket") { accepted ->
            dialogs++
            accepted()
            true
        }
        assertSame(session, result)
        assertEquals(1, dialogs)
        assertEquals(listOf("app" to "ticket", "app" to "ticket"), calls)
    }

    /** Keeps an invalid ticket away from the credential prompt. */
    @Test
    fun keepsInvalidTicketsAwayFromAuthentication() = runBlocking {
        val binding = NativeAppBinding<AutoCloseable>(
            bindApp = { _, _ -> throw NativeAccountException.Platform(1302) },
            logout = { error("invalid tickets do not authenticate") },
        )
        try {
            binding.bind("app", "invalid") { error("invalid tickets cannot open the prompt") }
            fail("invalid ticket must fail")
        } catch (rejected: NativeAccountException.Platform) {
            assertEquals(1302, rejected.code)
        }
    }

    /** Retires a late sign-in before releasing the binding queue to another attempt. */
    @Test
    fun revokesAuthenticationAcceptedAfterDismissal() = runBlocking {
        val calls = mutableListOf<String>()
        val binding = NativeAppBinding<AutoCloseable>(
            bindApp = { _, ticket ->
                calls += ticket
                throw NativeAccountException.Platform(9011)
            },
            logout = { calls += "logout" },
        )
        try {
            binding.bind("app", "ticket") { accepted ->
                accepted()
                false
            }
            fail("cancelled prompt must fail")
        } catch (rejected: NativeAccountException.Platform) {
            assertEquals(9003, rejected.code)
        }
        assertEquals(listOf("ticket", "logout"), calls)
    }

    /** Cancelling the Activity's coroutine keeps subsequent callers behind the rollback. */
    @Test
    fun waitsForRollbackBeforeBindingFromTheNextScreen() = runBlocking {
        val calls = mutableListOf<String>()
        val pendingAuth = CompletableDeferred<Unit>()
        val finishAuth = CompletableDeferred<Unit>()
        val pendingLogout = CompletableDeferred<Unit>()
        val finishLogout = CompletableDeferred<Unit>()
        val binding = NativeAppBinding(
            bindApp = { _, ticket ->
                calls += ticket
                if (ticket == "old") throw NativeAccountException.Platform(9011)
                AutoCloseable { }
            },
            logout = {
                pendingLogout.complete(Unit)
                finishLogout.await()
            },
        )
        val old = launch {
            binding.bind("app", "old") { accepted ->
                withContext(NonCancellable) {
                    pendingAuth.complete(Unit)
                    finishAuth.await()
                    accepted()
                }
                true
            }
        }
        pendingAuth.await()
        old.cancel()
        val next = launch { binding.bind("app", "new") { error("unexpected prompt") }.close() }
        finishAuth.complete(Unit)
        try {
            withTimeout(5_000) { pendingLogout.await() }
            yield()
            assertEquals(listOf("old"), calls)
        } finally {
            finishLogout.complete(Unit)
        }
        old.join()
        next.join()
        assertEquals(listOf("old", "new"), calls)
    }
}
