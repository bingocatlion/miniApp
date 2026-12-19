package co.mp.sdk.dimina;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertSame;
import static org.junit.Assert.assertTrue;

import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.atomic.AtomicReference;
import kotlin.ResultKt;
import kotlin.coroutines.Continuation;
import kotlin.coroutines.ContinuationInterceptor;
import kotlin.coroutines.intrinsics.IntrinsicsKt;
import org.junit.Test;

public class SdkAsyncTest {
    /** Synchronous completion is decoded without a second, resumed result. */
    @Test
    public void shouldReceiveImmediateCompletion() {
        List<String> results = new ArrayList<>();
        SdkAsync.<String>start(Runnable::run, continuation -> "ready", (value, failure) -> {
            assertNull(failure);
            results.add(value);
        });
        assertEquals(List.of("ready"), results);
    }

    /** The foreign caller never waits for a suspended Kotlin result. */
    @Test
    public void shouldReturnBeforeSuspendedCompletion() {
        AtomicReference<Continuation<? super String>> resume = new AtomicReference<>();
        List<String> results = new ArrayList<>();
        SdkAsync.<String>start(Runnable::run, continuation -> {
            assertNotNull(continuation.getContext().get(ContinuationInterceptor.Key));
            resume.set(continuation);
            return IntrinsicsKt.getCOROUTINE_SUSPENDED();
        }, (value, failure) -> {
            assertNull(failure);
            results.add(value);
        });
        assertTrue(results.isEmpty());
        resume.get().resumeWith("ready");
        assertEquals(List.of("ready"), results);
    }

    /** A resumed Kotlin exception travels through the failure callback. */
    @Test
    public void shouldForwardResumedFailure() {
        Exception expected = new Exception("fixture failure");
        AtomicReference<Continuation<? super String>> resume = new AtomicReference<>();
        AtomicReference<Throwable> failure = new AtomicReference<>();
        SdkAsync.<String>start(Runnable::run, continuation -> {
            resume.set(continuation);
            return IntrinsicsKt.getCOROUTINE_SUSPENDED();
        }, (value, cause) -> {
            assertNull(value);
            failure.set(cause);
        });
        resume.get().resumeWith(ResultKt.createFailure(expected));
        assertSame(expected, failure.get());
    }
}
