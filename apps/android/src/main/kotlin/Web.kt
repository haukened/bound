package us.hauken.bound

import java.io.IOException
import java.io.InputStream
import java.net.ConnectException
import java.net.HttpURLConnection
import java.net.URL
import java.net.UnknownHostException
import java.util.concurrent.ScheduledThreadPoolExecutor
import java.util.concurrent.TimeUnit.MILLISECONDS
import java.util.concurrent.TimeUnit.SECONDS
import java.util.concurrent.atomic.AtomicBoolean
import javax.net.ssl.SSLHandshakeException
import javax.net.ssl.SSLPeerUnverifiedException
import us.hauken.bound.android.Answered
import us.hauken.bound.android.Asked
import us.hauken.bound.android.NoAnswer
import us.hauken.bound.android.Request
import us.hauken.bound.android.Requests

/** Makes requests with what Android has: its TLS, its certificates and its proxy settings. */
object Web : Requests {
    override fun prepare(asked: Asked): Request = try { Asking(asked) } catch (_: Exception) { throw NoAnswer.Broken() }
}

/** Ends whatever takes too long. Android has no limit for writing or for finding an address. */
private val clock = ScheduledThreadPoolExecutor(1) { Thread(it, "patience").apply { isDaemon = true } }.apply {
    setKeepAliveTime(10, SECONDS)
    allowCoreThreadTimeOut(true)
    removeOnCancelPolicy = true
}

private class Asking(private val asked: Asked) : Request {
    private val connection = (URL(asked.url).openConnection() as HttpURLConnection).apply {
        requestMethod = asked.method
        instanceFollowRedirects = false
        useCaches = false
        // Android would say which phone this is, and would unpack answers, whose length is checked.
        setRequestProperty("User-Agent", "Bound")
        setRequestProperty("Accept-Encoding", "identity")
        for (header in asked.headers) setRequestProperty(header.name, header.value)
        if (asked.length > 0uL || asked.method == "POST" || asked.method == "PUT") {
            doOutput = true
            // So it isn't collected in memory first.
            setFixedLengthStreamingMode(asked.length.toLong())
        }
    }
    private var answer: InputStream? = null
    private val piece by lazy { ByteArray(64 * 1024) }

    override fun send(body: ByteArray) = patiently {
        connection.connect()
        if (body.isNotEmpty()) connection.outputStream.write(body)
    }

    override fun write(piece: ByteArray) = patiently { connection.outputStream.write(piece) }

    override fun answer() = patiently {
        if (connection.doOutput) connection.outputStream.close()
        val status = connection.responseCode
        if (status < 100) throw IOException("That's not HTTP")
        answer = if (status < 400) connection.inputStream else connection.errorStream
        Answered(status.toUShort(), connection.contentLengthLong.takeIf { it >= 0 }?.toULong())
    }

    override fun read() = patiently {
        val count = answer?.read(piece) ?: -1
        if (count > 0) piece.copyOf(count) else ByteArray(0)
    }

    override fun end() = try { connection.disconnect() } catch (_: Exception) { }

    private fun <T> patiently(act: () -> T): T {
        val isLate = AtomicBoolean()
        val end = clock.schedule({ isLate.set(true); end() }, asked.patience.toLong(), MILLISECONDS)
        try { return act() } catch (error: Exception) {
            // Ending it from another thread can surface as almost anything.
            throw when {
                isLate.get() -> NoAnswer.TimedOut()
                error is UnknownHostException -> NoAnswer.NotFound()
                error is ConnectException -> NoAnswer.Refused()
                error is SSLHandshakeException || error is SSLPeerUnverifiedException -> NoAnswer.NotTrusted()
                else -> NoAnswer.Broken()
            }
        } finally { end.cancel(false) }
    }
}
