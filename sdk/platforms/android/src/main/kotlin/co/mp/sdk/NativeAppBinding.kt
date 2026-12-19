package co.mp.sdk

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlin.coroutines.coroutineContext

/** Serializes authentication and binding for one trusted host SDK instance. */
internal class NativeAppBinding<Session : AutoCloseable>(
    private val bindApp: suspend (String, String) -> Session,
    private val logout: suspend () -> Unit,
) {
    private val mutex = Mutex()

    /** Binds the admitted launch, requesting authentication when its device needs an account. */
    suspend fun bind(appId: String, ticket: String, present: suspend (() -> Unit) -> Boolean): Session = mutex.withLock {
        var session: Session? = null
        var authenticated = false
        try {
            coroutineContext.ensureActive()
            try {
                withContext(NonCancellable) { session = bindApp(appId, ticket) }
            } catch (rejected: NativeAccountException.Platform) {
                if (rejected.code != 9011) throw rejected
                coroutineContext.ensureActive()
                if (!present { authenticated = true }) throw NativeAccountException.Platform(9003)
                coroutineContext.ensureActive()
                withContext(NonCancellable) { session = bindApp(appId, ticket) }
            }
            coroutineContext.ensureActive()
            checkNotNull(session)
        } catch (failure: Exception) {
            session?.close()
            if (authenticated && (failure is CancellationException ||
                    failure is NativeAccountException.Platform && failure.code == 9003)) {
                withContext(NonCancellable) { logout() }
            }
            throw failure
        }
    }
}
