package co.mp.sdk.media.nativecompressor

import android.content.Context
import android.net.Uri
import android.os.Handler
import android.os.HandlerThread
import androidx.annotation.OptIn
import androidx.media3.common.MediaItem
import androidx.media3.common.C
import androidx.media3.common.MimeTypes
import androidx.media3.common.util.UnstableApi
import androidx.media3.effect.GlEffect
import androidx.media3.effect.ScaleAndRotateTransformation
import androidx.media3.transformer.Composition
import androidx.media3.transformer.DefaultEncoderFactory
import androidx.media3.transformer.DefaultMuxer
import androidx.media3.transformer.EditedMediaItem
import androidx.media3.transformer.EditedMediaItemSequence
import androidx.media3.transformer.Effects
import androidx.media3.transformer.ExportException
import androidx.media3.transformer.ExportResult
import androidx.media3.transformer.Transformer
import java.io.Closeable
import java.io.File
import java.util.concurrent.CancellationException
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.TimeoutException

/** Runs one explicit export on its own Media3 application looper. */
@OptIn(UnstableApi::class)
internal class AndroidVideoExport(private val context: Context) : Closeable {
    private val thread = HandlerThread("mp-video-transcode").apply { start() }
    private val handler = Handler(thread.looper)
    private val completed = CountDownLatch(1)
    private var transformer: Transformer? = null
    private var failure: Exception? = null

    /** Starts an exact-format export and waits on the SDK's native callback worker. */
    fun transcode(input: File, output: File, videoMime: String, encodeAudio: Boolean, timeoutSeconds: Long) {
        val item = EditedMediaItem.Builder(MediaItem.fromUri(Uri.fromFile(input)))
            .setEffects(Effects(emptyList(), listOf(forceVideoEncoding)))
            .build()
        val composition = Composition.Builder(EditedMediaItemSequence(item)).build()
        export(composition, output, videoMime, encodeAudio, timeoutSeconds)
    }

    /** Runs a prepared timeline through the same encoder and cancellation lifecycle as a transcode. */
    fun export(
        composition: Composition,
        output: File,
        videoMime: String,
        encodeAudio: Boolean,
        timeoutSeconds: Long,
        videoDurationMs: Long = C.TIME_UNSET,
        alignAudio: Boolean = false,
        fps: Int? = null,
    ) {
        handler.post {
            if (completed.count == 0L) return@post
            try {
                val listener = object : Transformer.Listener {
                    override fun onCompleted(composition: Composition, exportResult: ExportResult) {
                        val error = if (exportResult.videoEncoderName == null ||
                            (encodeAudio && exportResult.audioEncoderName == null)
                        ) UnsupportedOperationException("Android export did not encode the requested streams") else null
                        finish(error)
                    }

                    override fun onError(composition: Composition, exportResult: ExportResult, exportException: ExportException) {
                        finish(exportException)
                    }
                }
                val encoderFactory = DefaultEncoderFactory.Builder(context).setEnableFallback(false).build()
                // Let the muxer write the final video sample with the requested clip end time.
                val muxerFactory = if (fps == null) DefaultMuxer.Factory(videoDurationMs)
                    else AndroidCadenceMuxer.Factory(fps, videoDurationMs)
                val audioTimeline = if (alignAudio) AndroidAacTimeline(videoDurationMs) else null
                val export = Transformer.Builder(context)
                    .setLooper(thread.looper)
                    .setEncoderFactory(audioTimeline?.observe(encoderFactory) ?: encoderFactory)
                    .setMuxerFactory(audioTimeline?.align(muxerFactory) ?: muxerFactory)
                    .setVideoMimeType(videoMime)
                    .setAudioMimeType(MimeTypes.AUDIO_AAC)
                    .addListener(listener)
                    .build()
                transformer = export
                export.start(composition, output.absolutePath)
            } catch (error: Exception) {
                try {
                    transformer?.cancel()
                } catch (cleanup: Exception) {
                    error.addSuppressed(cleanup)
                }
                finish(error)
            }
        }
        if (!completed.await(timeoutSeconds, TimeUnit.SECONDS)) {
            throw TimeoutException("Android video transcode timed out")
        }
        failure?.let { throw it }
    }

    /** Schedules idempotent cancellation on the same looper that owns the exporter. */
    fun cancel() {
        handler.post {
            if (completed.count != 0L) {
                try {
                    transformer?.cancel()
                    finish(CancellationException("Android video transcode cancelled"))
                } catch (error: Exception) {
                    finish(error)
                }
            }
        }
    }

    /** Waits for cancellation to release output resources before the SDK removes its directory. */
    override fun close() {
        if (completed.count != 0L) cancel()
        var interrupted = false
        while (completed.count != 0L) {
            try {
                completed.await()
            } catch (_: InterruptedException) {
                interrupted = true
            }
        }
        thread.quitSafely()
        if (interrupted) Thread.currentThread().interrupt()
    }

    /** Publishes one terminal outcome from the exporter looper before waking the callback worker. */
    private fun finish(error: Exception?) {
        if (completed.count == 0L) return
        failure = error
        completed.countDown()
    }

    companion object {
        /** Requests video encoding even when the source codec and frame dimensions already match. */
        val forceVideoEncoding = GlEffect { glContext, useHdr ->
            ScaleAndRotateTransformation.Builder().build().toGlShaderProgram(glContext, useHdr)
        }
    }
}
