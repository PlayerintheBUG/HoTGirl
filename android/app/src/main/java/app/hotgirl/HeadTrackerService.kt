package app.hotgirl

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.ServiceInfo
import android.hardware.Sensor
import android.hardware.SensorEvent
import android.hardware.SensorEventListener
import android.hardware.SensorManager
import android.net.wifi.WifiManager
import android.os.BatteryManager
import android.os.Handler
import android.os.HandlerThread
import android.os.IBinder
import android.os.PowerManager
import android.os.SystemClock
import android.os.VibrationEffect
import android.os.VibratorManager
import android.widget.Toast
import java.net.DatagramPacket
import java.net.DatagramSocket
import java.net.InetAddress
import java.util.concurrent.Executors
import java.util.concurrent.ScheduledExecutorService
import java.util.concurrent.TimeUnit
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
    private var statusTimer: ScheduledExecutorService? = null

    // Guarded by `this`.
    private var listening = false
    private var sensor: Sensor? = null
    /** Rate in use, in Hz; 0 = fastest. */
    private var rateHz = 0
    private var sensorId = SensorChoice.GAME

    // Touched only on the sensor thread.
    private val sampleBuf = ByteArray(Proto.SAMPLE_PACKET_LEN)
    private val initDeltas = ArrayList<Long>(CLOCK_PROBE_EVENTS)
    private var clockOffsetNs = 0L
    private var clockOffsetReady = false

    // Touched only on the status thread.
    private var lastCount = 0L
    private var lastEventSeq = -1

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
            lastError.set(getString(R.string.err_no_pc))
            stopSelf()
            return START_NOT_STICKY
        }

        // Pressing Start again must not leak wake locks, listeners or threads.
        teardown()
        try {
            setup(host, port)
        } catch (e: Exception) {
            teardown()
            val msg = "${e.javaClass.simpleName}: ${e.message}"
            Toast.makeText(this, "HoTGirl: $msg", Toast.LENGTH_LONG).show()
            lastError.set(msg)
            stopSelf()
            return START_NOT_STICKY
        }
        running.set(true)
        lastError.set(null)
        instance = this
        return START_STICKY
    }

    override fun onDestroy() {
        if (instance === this) instance = null
        teardown()
        super.onDestroy()
    }

    private fun setup(host: String, port: Int) {
        val prefs = getSharedPreferences(PREFS, MODE_PRIVATE)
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
        Thread({ receiveLoop(sock) }, "hotgirl-recv").start()

        initDeltas.clear()
        clockOffsetNs = 0L
        clockOffsetReady = false
        lastPcStatusAt.set(0)
        lastEventSeq = -1
        val thread = HandlerThread("hotgirl-sensor").apply { start() }
        sensorThread = thread
        synchronized(this) {
            rateHz = prefs.getInt(PREF_RATE, 0)
            sensorId = prefs.getInt(PREF_SENSOR, SensorChoice.GAME)
            register()
            listening = true
        }
        lastCount = samplesSent.get()
        statusTimer = Executors.newSingleThreadScheduledExecutor().also {
            it.scheduleWithFixedDelay({ statusTick() }, 1, 1, TimeUnit.SECONDS)
        }
    }

    /**
     * Registers the chosen sensor at [rateHz], delivered at once without
     * batching; 0 asks for the fastest rate the sensor offers. Falls back to
     * the default sensor when the chosen one is missing. Call with `this`
     * locked.
     */
    private fun register() {
        val looper = sensorThread?.looper ?: return
        val s = SensorChoice.find(sensorManager, sensorId)
            ?: SensorChoice.find(sensorManager, SensorChoice.GAME).also { sensorId = SensorChoice.GAME }
            ?: throw IllegalStateException(getString(R.string.err_no_sensor))
        sensor = s
        val periodUs = if (rateHz <= 0) SensorManager.SENSOR_DELAY_FASTEST else 1_000_000 / rateHz
        sensorManager.registerListener(this, s, periodUs, 0, Handler(looper))
        currentRateHz.set(rateHz)
        currentSensor.set(sensorId)
    }

    private fun reRegister() {
        if (!listening) return
        sensorManager.unregisterListener(this)
        register()
    }

    /** Rate asked by the PC: ignored right after a change made on the phone. */
    private fun setRateFromPc(hz: Int) {
        if (SystemClock.elapsedRealtime() - lastLocalRateChange.get() < LOCAL_RATE_GRACE_MS) return
        applyRate(this, hz)
    }

    /** Releases everything [setup] acquired. Safe to call more than once. */
    private fun teardown() {
        running.set(false)
        statusTimer?.shutdownNow()
        statusTimer = null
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
        socket?.close() // also ends the receive thread
        socket = null
        measuredHz.set(0)
    }

    override fun onSensorChanged(event: SensorEvent) {
        val addr = target.get() ?: return
        val sock = socket ?: return
        val q = event.values
        latestQuat = floatArrayOf(q[0], q[1], q[2], q[3])
        val buf = sampleBuf
        Proto.writeHeader(buf, Proto.KIND_SAMPLE, seq.getAndIncrement() and 0xFFFF, SystemClock.elapsedRealtimeNanos())
        Proto.writeI64(buf, 16, event.timestamp + sensorClockOffset(event.timestamp))
        Proto.writeF32(buf, 24, q[0])
        Proto.writeF32(buf, 28, q[1])
        Proto.writeF32(buf, 32, q[2])
        Proto.writeF32(buf, 36, q[3])
        Proto.writeF32(buf, 40, event.accuracy.toFloat())
        try {
            sock.send(DatagramPacket(buf, buf.size, addr, targetPort))
            samplesSent.incrementAndGet()
        } catch (e: Exception) {
            sendErrors.incrementAndGet()
            lastError.set("${e.javaClass.simpleName}: ${e.message}")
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

    /** Pings, rate requests and status from the PC. */
    private fun receiveLoop(sock: DatagramSocket) {
        val buf = ByteArray(256)
        val reply = ByteArray(Proto.PONG_PACKET_LEN)
        while (!sock.isClosed) {
            val packet = DatagramPacket(buf, buf.size)
            try {
                sock.receive(packet)
            } catch (_: Exception) {
                continue
            }
            when (Proto.kindOf(buf, packet.length)) {
                Proto.KIND_PING -> {
                    if (packet.length < Proto.HEADER_LEN + 8) continue
                    val tPc = Proto.readI64(buf, 16)
                    val now = SystemClock.elapsedRealtimeNanos()
                    Proto.writeHeader(reply, Proto.KIND_PONG, 0, now)
                    Proto.writeI64(reply, 16, tPc)
                    Proto.writeI64(reply, 24, now)
                    try {
                        sock.send(DatagramPacket(reply, reply.size, packet.address, packet.port))
                    } catch (_: Exception) {
                    }
                }
                Proto.KIND_SET_RATE -> {
                    if (packet.length >= Proto.SET_RATE_PACKET_LEN) setRateFromPc(Proto.readI32(buf, 16))
                }
                Proto.KIND_PC_STATUS -> {
                    if (packet.length < Proto.PC_STATUS_PACKET_LEN) continue
                    lastPcStatusAt.set(SystemClock.elapsedRealtime())
                    pcRttUs.set(Proto.readI32(buf, 16).toLong() and 0xFFFFFFFFL)
                    val flags = buf[20].toInt()
                    pcMouseOn.set(flags and 1 != 0)
                    pcCalibrated.set(flags and 2 != 0)
                    onPcEvent(buf[21].toInt() and 0xFF, Proto.readU16(buf, 22))
                }
            }
        }
    }

    /** Vibrates once for each new event, if enabled. */
    private fun onPcEvent(kind: Int, eventSeq: Int) {
        val first = lastEventSeq < 0
        if (eventSeq == lastEventSeq) return
        lastEventSeq = eventSeq
        if (first) return
        if (!getSharedPreferences(PREFS, MODE_PRIVATE).getBoolean(PREF_VIBRATE, true)) return
        val effect = when (kind) {
            Proto.EVENT_REANCHORED -> VibrationEffect.createPredefined(VibrationEffect.EFFECT_CLICK)
            Proto.EVENT_STICKER -> VibrationEffect.createPredefined(VibrationEffect.EFFECT_DOUBLE_CLICK)
            Proto.EVENT_MOUSE_ON -> VibrationEffect.createPredefined(VibrationEffect.EFFECT_HEAVY_CLICK)
            Proto.EVENT_MOUSE_OFF -> VibrationEffect.createPredefined(VibrationEffect.EFFECT_TICK)
            else -> return
        }
        try {
            getSystemService(VibratorManager::class.java).defaultVibrator.vibrate(effect)
        } catch (_: Exception) {
        }
    }

    /** Once a second: measured rate, battery report to the PC. */
    private fun statusTick() {
        val n = samplesSent.get()
        measuredHz.set((n - lastCount).toInt().coerceAtLeast(0))
        lastCount = n
        val addr = target.get() ?: return
        val sock = socket ?: return
        val b = readBattery(this)
        lastBattery = b
        val out = ByteArray(Proto.PHONE_STATUS_PACKET_LEN)
        Proto.writeHeader(out, Proto.KIND_PHONE_STATUS, 0, SystemClock.elapsedRealtimeNanos())
        out[16] = b.percent.coerceIn(0, 255).toByte()
        out[17] = (if (b.charging) 1 else 0).toByte()
        Proto.writeU16(out, 18, b.tempDeciC)
        Proto.writeU32(out, 20, b.currentMa)
        Proto.writeU16(out, 24, measuredHz.get().coerceAtMost(0xFFFF))
        out[26] = currentSensor.get().toByte()
        Proto.writeU16(out, 28, rateChoiceSeq.get() and 0xFFFF)
        Proto.writeU16(out, 30, getSharedPreferences(PREFS, MODE_PRIVATE).getInt(PREF_RATE, 0))
        try {
            sock.send(DatagramPacket(out, out.size, addr, targetPort))
        } catch (_: Exception) {
        }
    }

    private fun startForegroundNotification() {
        val channel =
            NotificationChannel(CHANNEL_ID, "Head tracker", NotificationManager.IMPORTANCE_LOW)
        getSystemService(NotificationManager::class.java).createNotificationChannel(channel)
        val open = PendingIntent.getActivity(
            this, 0, Intent(this, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE
        )
        val notification: Notification =
            Notification.Builder(this, CHANNEL_ID)
                .setContentTitle(getString(R.string.notification_title))
                .setSmallIcon(android.R.drawable.ic_menu_compass)
                .setContentIntent(open)
                .build()
        startForeground(
            NOTIFICATION_ID,
            notification,
            ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE
        )
    }

    data class Battery(val percent: Int, val charging: Boolean, val tempDeciC: Int, val currentMa: Int)

    companion object {
        const val ACTION_STOP = "app.hotgirl.STOP"
        const val EXTRA_HOST = "host"
        const val EXTRA_PORT = "port"
        const val DEFAULT_PORT = 5555

        const val CHANNEL_ID = "hotgirl"
        const val NOTIFICATION_ID = 1

        const val PREFS = "hotgirl"
        const val PREF_HOST = "host"
        const val PREF_PORT = "port"
        const val PREF_RATE = "rate_hz"
        const val PREF_SENSOR = "sensor"
        const val PREF_VIBRATE = "vibrate"

        private const val CLOCK_PROBE_EVENTS = 64
        private const val CLOCK_BASE_MISMATCH_NS = 1_000_000_000L
        /** After a rate change on the phone, PC requests still in flight are ignored. */
        private const val LOCAL_RATE_GRACE_MS = 3000L

        @Volatile private var instance: HeadTrackerService? = null

        val running = AtomicBoolean(false)
        val samplesSent = AtomicLong(0)
        /** Median sensor delivery delay measured at start, in ns (-1 = unknown). */
        val deliveryDelayNs = AtomicLong(-1)
        val sendErrors = AtomicLong(0)
        val lastError = AtomicReference<String?>(null)
        /** Sampling rate asked for, in Hz; 0 = fastest. */
        val currentRateHz = AtomicInteger(0)
        val currentSensor = AtomicInteger(SensorChoice.GAME)
        /** Samples sent in the last second. */
        val measuredHz = AtomicInteger(0)
        /** elapsedRealtime of the last PC status, 0 = never. */
        val lastPcStatusAt = AtomicLong(0)
        val pcRttUs = AtomicLong(0)
        val pcMouseOn = AtomicBoolean(false)
        val pcCalibrated = AtomicBoolean(false)
        /** Changes of the rate made on the phone since the app started. */
        val rateChoiceSeq = AtomicInteger(0)
        private val lastLocalRateChange = AtomicLong(-LOCAL_RATE_GRACE_MS)
        @Volatile var latestQuat: FloatArray? = null
        @Volatile var lastBattery: Battery? = null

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

        /** True if the PC answered in the last two seconds. */
        fun pcAlive(): Boolean {
            val t = lastPcStatusAt.get()
            return running.get() && t != 0L && SystemClock.elapsedRealtime() - t < 2000
        }

        /** A rate picked on the phone: saved, applied, and reported to the PC. */
        fun chooseRate(context: Context, hz: Int) {
            lastLocalRateChange.set(SystemClock.elapsedRealtime())
            rateChoiceSeq.incrementAndGet()
            applyRate(context, hz)
        }

        private fun applyRate(context: Context, hz: Int) {
            val clamped = if (hz <= 0) 0 else hz.coerceIn(5, 1000)
            val prefs = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
            if (prefs.getInt(PREF_RATE, 0) != clamped) {
                prefs.edit().putInt(PREF_RATE, clamped).apply()
            }
            val svc = instance ?: return
            synchronized(svc) {
                if (svc.rateHz == clamped) return
                svc.rateHz = clamped
                svc.reRegister()
            }
        }

        fun chooseSensor(context: Context, id: Int) {
            context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit()
                .putInt(PREF_SENSOR, id).apply()
            val svc = instance ?: return
            synchronized(svc) {
                if (svc.sensorId == id) return
                svc.sensorId = id
                svc.reRegister()
            }
        }

        fun readBattery(context: Context): Battery {
            val i = context.registerReceiver(null, IntentFilter(Intent.ACTION_BATTERY_CHANGED))
            val level = i?.getIntExtra(BatteryManager.EXTRA_LEVEL, -1) ?: -1
            val scale = i?.getIntExtra(BatteryManager.EXTRA_SCALE, 100) ?: 100
            val pct = if (level >= 0 && scale > 0) level * 100 / scale else 255
            val plugged = (i?.getIntExtra(BatteryManager.EXTRA_PLUGGED, 0) ?: 0) != 0
            val temp = i?.getIntExtra(BatteryManager.EXTRA_TEMPERATURE, Short.MIN_VALUE.toInt())
                ?: Short.MIN_VALUE.toInt()
            val bm = context.getSystemService(BatteryManager::class.java)
            val ua = bm.getIntProperty(BatteryManager.BATTERY_PROPERTY_CURRENT_NOW)
            val ma = if (ua == Int.MIN_VALUE || ua == 0) Int.MIN_VALUE else ua / 1000
            // The sign convention differs between devices: negative = discharging here.
            val signed = if (ma == Int.MIN_VALUE || plugged) ma else -abs(ma)
            return Battery(pct, plugged, temp, signed)
        }

        /** Hours left at the current drain, or null if not discharging. */
        fun hoursLeft(context: Context, b: Battery): Double? {
            if (b.charging || b.currentMa == Int.MIN_VALUE || b.currentMa >= 0) return null
            val bm = context.getSystemService(BatteryManager::class.java)
            val uah = bm.getIntProperty(BatteryManager.BATTERY_PROPERTY_CHARGE_COUNTER)
            if (uah <= 0) return null
            return uah / 1000.0 / -b.currentMa
        }
    }
}
