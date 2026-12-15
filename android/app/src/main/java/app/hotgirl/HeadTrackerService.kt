package app.hotgirl

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.hardware.Sensor
import android.hardware.SensorEvent
import android.hardware.SensorEventListener
import android.hardware.SensorManager
import android.net.wifi.WifiManager
import android.os.Handler
import android.os.HandlerThread
import android.os.IBinder
import android.os.PowerManager
import android.os.SystemClock
import android.widget.Toast
import java.net.DatagramPacket
import java.net.DatagramSocket
import java.net.InetAddress
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong
import java.util.concurrent.atomic.AtomicReference
import kotlin.math.abs

class HeadTrackerService : Service(), SensorEventListener {

    private lateinit var sensorManager: SensorManager
    @Volatile private var socket: DatagramSocket? = null
    private val target: AtomicReference<InetAddress?> = AtomicReference(null)
    @Volatile private var targetPort: Int = DEFAULT_PORT
    private val seq = AtomicInteger(0)
    private var wakeLock: PowerManager.WakeLock? = null
    private var wifiLock: WifiManager.WifiLock? = null
    private var sensorThread: HandlerThread? = null
    private var listening = false
    private var sensor: Sensor? = null
    /** Rate asked by the PC, in Hz; 0 = fastest. Guarded by `this`. */
    private var rateHz = 0

    // Touched only on the sensor thread.
    private val sampleBuf = ByteArray(SAMPLE_PACKET_LEN)
    private val initDeltas = ArrayList<Long>(CLOCK_PROBE_EVENTS)
    private var clockOffsetNs = 0L
    private var clockOffsetReady = false

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        sensorManager = getSystemService(SENSOR_SERVICE) as SensorManager
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == ACTION_STOP) {
            stopSelf()
            return START_NOT_STICKY
        }
        // Must come first: the service may have been started with
        // startForegroundService, also by a sticky restart with a null intent.
        startForegroundNotification()

        // A sticky restart delivers a null intent: fall back to the last
        // address saved by MainActivity.
        val prefs = getSharedPreferences(PREFS, MODE_PRIVATE)
        val host = intent?.getStringExtra(EXTRA_HOST) ?: prefs.getString(PREF_HOST, null)
        val port = intent?.getIntExtra(EXTRA_PORT, -1)?.takeIf { it > 0 }
            ?: prefs.getInt(PREF_PORT, DEFAULT_PORT)
        if (host.isNullOrBlank()) {
            lastError.set("start: nessun indirizzo del PC")
            stopSelf()
            return START_NOT_STICKY
        }

        // Pressing Start again must not leak wake locks, listeners or threads.
        teardown()
        try {
            setup(host, port)
        } catch (e: Exception) {
            teardown()
            Toast.makeText(this, "HoTGirl: ${e.javaClass.simpleName}: ${e.message}", Toast.LENGTH_LONG)
                .show()
            lastError.set("start: ${e.javaClass.simpleName}: ${e.message}")
            stopSelf()
            return START_NOT_STICKY
        }
        running.set(true)
        lastError.set(null)
        Toast.makeText(this, "Invio a $host:$port", Toast.LENGTH_SHORT).show()
        return START_STICKY
    }

    override fun onDestroy() {
        teardown()
        super.onDestroy()
    }

    private fun setup(host: String, port: Int) {
        val sensor = sensorManager.getDefaultSensor(Sensor.TYPE_GAME_ROTATION_VECTOR)
            ?: throw IllegalStateException("GAME_ROTATION_VECTOR non disponibile")
        this.sensor = sensor
        rateHz = getSharedPreferences(PREFS, MODE_PRIVATE).getInt(PREF_RATE, 0)
        // Network lookup off the main thread would be better; for a literal IP
        // address this does not touch the network.
        targetPort = port
        target.set(InetAddress.getByName(host))

        val pm = getSystemService(POWER_SERVICE) as PowerManager
        wakeLock = pm.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "hotgirl:tracker").apply {
            setReferenceCounted(false)
            acquire()
        }
        // Note: low-latency mode is only active with the screen on and the app
        // in the foreground; with the screen off this behaves like a plain lock.
        val wm = applicationContext.getSystemService(WIFI_SERVICE) as WifiManager
        wifiLock =
            wm.createWifiLock(WifiManager.WIFI_MODE_FULL_LOW_LATENCY, "hotgirl:wifi").apply {
                setReferenceCounted(false)
                acquire()
            }

        val sock = DatagramSocket()
        socket = sock
        Thread({ pingLoop(sock) }, "hotgirl-ping").start()

        initDeltas.clear()
        clockOffsetNs = 0L
        clockOffsetReady = false
        val thread = HandlerThread("hotgirl-sensor").apply { start() }
        sensorThread = thread
        synchronized(this) {
            register()
            listening = true
        }
    }

    /**
     * Registers for the current [rateHz], delivered at once without
     * batching. 0 asks for the fastest rate the sensor offers (200 Hz for
     * the Pixel 9a fused sensor). Call with `this` locked.
     */
    private fun register() {
        val s = sensor ?: return
        val looper = sensorThread?.looper ?: return
        val periodUs = if (rateHz <= 0) SensorManager.SENSOR_DELAY_FASTEST else 1_000_000 / rateHz
        sensorManager.registerListener(this, s, periodUs, 0, Handler(looper))
        currentRateHz.set(rateHz)
    }

    /** Called from the receive thread when the PC asks for another rate. */
    private fun setRate(hz: Int) {
        val clamped = if (hz <= 0) 0 else hz.coerceIn(5, 1000)
        synchronized(this) {
            if (clamped == rateHz) return
            rateHz = clamped
            getSharedPreferences(PREFS, MODE_PRIVATE).edit().putInt(PREF_RATE, clamped).apply()
            if (!listening) return
            sensorManager.unregisterListener(this)
            register()
        }
    }

    /** Releases everything [setup] acquired. Safe to call more than once. */
    private fun teardown() {
        running.set(false)
        synchronized(this) {
            if (listening) {
                sensorManager.unregisterListener(this)
                listening = false
            }
        }
        sensorThread?.quitSafely()
        sensorThread = null
        wakeLock?.takeIf { it.isHeld }?.release()
        wakeLock = null
        wifiLock?.takeIf { it.isHeld }?.release()
        wifiLock = null
        socket?.close() // also ends the ping thread
        socket = null
    }

    override fun onSensorChanged(event: SensorEvent) {
        val addr = target.get() ?: return
        val sock = socket ?: return
        val quaternion = event.values
        val buf = sampleBuf
        writeHeader(buf, KIND_SAMPLE, seq.getAndIncrement() and 0xFFFF, SystemClock.elapsedRealtimeNanos())
        writeI64(buf, 16, event.timestamp + sensorClockOffset(event.timestamp))
        writeF32(buf, 24, quaternion[0])
        writeF32(buf, 28, quaternion[1])
        writeF32(buf, 32, quaternion[2])
        writeF32(buf, 36, quaternion[3])
        writeF32(buf, 40, event.accuracy.toFloat())
        try {
            sock.send(DatagramPacket(buf, buf.size, addr, targetPort))
            samplesSent.incrementAndGet()
        } catch (e: Exception) {
            sendErrors.incrementAndGet()
            lastError.set("send: ${e.javaClass.simpleName}: ${e.message}")
        }
    }

    override fun onAccuracyChanged(sensor: Sensor?, accuracy: Int) = Unit

    /**
     * Sensor timestamps should share the elapsedRealtimeNanos base, but some
     * devices use a clock without suspend time. The median of the first
     * delivery delays (now - event time) tells them apart: a few ms means
     * the same base, and then no correction is applied, otherwise the
     * delivery delay itself would be added to every sample. Only a large
     * difference (over [CLOCK_BASE_MISMATCH_NS]) is treated as a different
     * base and corrected.
     */
    private fun sensorClockOffset(eventTs: Long): Long {
        if (clockOffsetReady) return clockOffsetNs
        initDeltas.add(SystemClock.elapsedRealtimeNanos() - eventTs)
        if (initDeltas.size >= CLOCK_PROBE_EVENTS) {
            val sorted = initDeltas.toLongArray().also { it.sort() }
            val median = sorted[sorted.size / 2]
            clockOffsetNs = if (abs(median) > CLOCK_BASE_MISMATCH_NS) median else 0L
            deliveryDelayNs.set(median)
            clockOffsetReady = true
        }
        return 0L
    }

    private fun pingLoop(sock: DatagramSocket) {
        val buf = ByteArray(64)
        val reply = ByteArray(PONG_PACKET_LEN)
        while (!sock.isClosed) {
            val packet = DatagramPacket(buf, buf.size)
            try {
                sock.receive(packet)
            } catch (_: Exception) {
                continue
            }
            if (packet.length < HEADER_LEN + 8) continue
            if (readI32(buf, 0) != MAGIC || buf[4].toInt() != VERSION) continue
            val kind = buf[5].toInt() and 0xFF
            if (kind == KIND_SET_RATE) {
                if (packet.length >= HEADER_LEN + 8) setRate(readI32(buf, 16))
                continue
            }
            if (kind != KIND_PING) continue
            val tPc = readI64(buf, 16)
            val now = SystemClock.elapsedRealtimeNanos()
            writeHeader(reply, KIND_PONG, 0, now)
            writeI64(reply, 16, tPc)
            writeI64(reply, 24, now)
            try {
                sock.send(DatagramPacket(reply, reply.size, packet.address, packet.port))
            } catch (_: Exception) {
            }
        }
    }

    private fun startForegroundNotification() {
        val channel =
            NotificationChannel(CHANNEL_ID, "Head tracker", NotificationManager.IMPORTANCE_LOW)
        getSystemService(NotificationManager::class.java).createNotificationChannel(channel)
        val notification: Notification =
            Notification.Builder(this, CHANNEL_ID)
                .setContentTitle(getString(R.string.notification_title))
                .setSmallIcon(android.R.drawable.ic_menu_compass)
                .build()
        startForeground(
            NOTIFICATION_ID,
            notification,
            ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE
        )
    }

    companion object {
        const val ACTION_STOP = "app.hotgirl.STOP"
        const val EXTRA_HOST = "host"
        const val EXTRA_PORT = "port"
        const val DEFAULT_PORT = 5555

        const val CHANNEL_ID = "hotgirl"
        const val NOTIFICATION_ID = 1

        val running = AtomicBoolean(false)
        val samplesSent = AtomicLong(0)
        /** Median sensor delivery delay measured at start, in ns (-1 = unknown). */
        val deliveryDelayNs = AtomicLong(-1)
        val sendErrors = AtomicLong(0)
        val lastError = AtomicReference<String?>(null)

        const val PREFS = "hotgirl"
        const val PREF_HOST = "host"
        const val PREF_PORT = "port"
        const val PREF_RATE = "rate_hz"

        /** Sampling rate in use, in Hz; 0 = fastest. */
        val currentRateHz = AtomicInteger(0)

        private const val CLOCK_PROBE_EVENTS = 64
        private const val CLOCK_BASE_MISMATCH_NS = 1_000_000_000L

        const val MAGIC = 0x48544752
        const val VERSION = 1
        const val KIND_SAMPLE = 1
        const val KIND_PING = 2
        const val KIND_PONG = 3
        const val KIND_SET_RATE = 4
        const val HEADER_LEN = 16
        const val SAMPLE_PACKET_LEN = 44
        const val PONG_PACKET_LEN = 32

        fun start(context: Context, host: String, port: Int) {
            val intent = Intent(context, HeadTrackerService::class.java)
                .putExtra(EXTRA_HOST, host)
                .putExtra(EXTRA_PORT, port)
            context.startForegroundService(intent)
        }

        fun stop(context: Context) {
            context.startService(
                Intent(context, HeadTrackerService::class.java).setAction(ACTION_STOP)
            )
        }

        fun writeHeader(buf: ByteArray, kind: Int, seq: Int, sentTsNs: Long) {
            writeU32(buf, 0, MAGIC)
            buf[4] = VERSION.toByte()
            buf[5] = kind.toByte()
            buf[6] = (seq and 0xFF).toByte()
            buf[7] = ((seq shr 8) and 0xFF).toByte()
            writeI64(buf, 8, sentTsNs)
        }

        fun readI32(buf: ByteArray, off: Int): Int {
            var v = 0
            for (i in 3 downTo 0) v = (v shl 8) or (buf[off + i].toInt() and 0xFF)
            return v
        }

        fun writeU32(buf: ByteArray, off: Int, v: Int) {
            buf[off] = (v and 0xFF).toByte()
            buf[off + 1] = ((v shr 8) and 0xFF).toByte()
            buf[off + 2] = ((v shr 16) and 0xFF).toByte()
            buf[off + 3] = ((v shr 24) and 0xFF).toByte()
        }

        fun writeI64(buf: ByteArray, off: Int, v: Long) {
            for (i in 0 until 8) buf[off + i] = ((v shr (8 * i)) and 0xFF).toByte()
        }

        fun readI64(buf: ByteArray, off: Int): Long {
            var v = 0L
            for (i in 7 downTo 0) v = (v shl 8) or (buf[off + i].toLong() and 0xFF)
            return v
        }

        fun writeF32(buf: ByteArray, off: Int, v: Float) {
            writeU32(buf, off, java.lang.Float.floatToIntBits(v))
        }
    }
}
