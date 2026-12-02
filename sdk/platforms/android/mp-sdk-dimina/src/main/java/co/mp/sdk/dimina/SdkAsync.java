package co.mp.sdk.dimina;

import kotlin.ResultKt;
import kotlin.coroutines.Continuation;
import kotlin.coroutines.CoroutineContext;
import kotlin.coroutines.EmptyCoroutineContext;
import kotlin.coroutines.intrinsics.IntrinsicsKt;

/** Calls the SDK's Kotlin suspend ABI without waiting for its native future. */
final class SdkAsync {
    interface Call<T> {
        Object invoke(Continuation<? super T> continuation) throws Exception;
    }

    interface Completion<T> {
        void finish(T result, Throwable failure);
    }

    private SdkAsync() {}

    /** Delivers exactly the immediate result or the resumed result of the suspend call. */
    static <T> void start(Call<T> call, Completion<T> result) {
        Continuation<T> continuation = new Continuation<T>() {
            @Override public CoroutineContext getContext() {
                return EmptyCoroutineContext.INSTANCE;
            }

            @Override public void resumeWith(Object raw) {
                deliver(raw, result);
            }
        };
        Object immediate;
        try {
            immediate = call.invoke(continuation);
        } catch (Exception | LinkageError failure) {
            result.finish(null, failure);
            return;
        }
        if (immediate != IntrinsicsKt.getCOROUTINE_SUSPENDED()) deliver(immediate, result);
    }

    /** Unwraps Kotlin's failure marker before handing off to the platform callback. */
    @SuppressWarnings("unchecked")
    private static <T> void deliver(Object raw, Completion<T> result) {
        try {
            ResultKt.throwOnFailure(raw);
        } catch (Exception | LinkageError failure) {
            result.finish(null, failure);
            return;
        }
        result.finish((T) raw, null);
    }
}
