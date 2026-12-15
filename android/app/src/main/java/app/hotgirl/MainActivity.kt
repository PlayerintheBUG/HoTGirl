package app.hotgirl

import android.Manifest
import android.content.pm.PackageManager
import android.content.res.ColorStateList
import android.graphics.drawable.GradientDrawable
import android.hardware.SensorManager
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.text.InputType
import android.view.Gravity
import android.view.View
import android.widget.Button
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.RadioButton
import android.widget.TextView
import androidx.appcompat.app.AlertDialog
import androidx.appcompat.app.AppCompatActivity
import androidx.appcompat.app.AppCompatDelegate
import androidx.appcompat.widget.SwitchCompat
import androidx.core.app.ActivityCompat
import androidx.core.content.ContextCompat
import androidx.core.os.LocaleListCompat
import com.google.mlkit.vision.codescanner.GmsBarcodeScanning

class MainActivity : AppCompatActivity() {

    private lateinit var store: PcStore
    private val handler = Handler(Looper.getMainLooper())

    private lateinit var statusDot: View
    private lateinit var statusTitle: TextView
    private lateinit var statusDetail: TextView
    private lateinit var startStop: Button
    private lateinit var pcList: LinearLayout
    private lateinit var pcEmpty: TextView
    private lateinit var findResult: TextView
    private lateinit var phoneView: PhoneView
    private lateinit var previewHint: TextView
    private lateinit var rateButtons: LinearLayout
    private lateinit var rateDetail: TextView
    private lateinit var batteryDetail: TextView
    private lateinit var sensorList: LinearLayout
    private lateinit var diag: TextView

    private val rates = intArrayOf(50, 100, 200, 0)
    private var lastRateShown = -1
    private var lastSensorShown = -1
    private var tick = 0

    private val refresh = object : Runnable {
        override fun run() {
            phoneView.setQuaternion(HeadTrackerService.latestQuat)
            // The rest twice a second is enough.
            if (tick++ % 15 == 0) updateStatus()
            handler.postDelayed(this, 33)
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        setContentView(R.layout.activity_main)
        store = PcStore(this)

        statusDot = findViewById(R.id.status_dot)
        statusTitle = findViewById(R.id.status_title)
        statusDetail = findViewById(R.id.status_detail)
        startStop = findViewById(R.id.start_stop)
        pcList = findViewById(R.id.pc_list)
        pcEmpty = findViewById(R.id.pc_empty)
        findResult = findViewById(R.id.find_result)
        phoneView = findViewById(R.id.phone_view)
        previewHint = findViewById(R.id.preview_hint)
        rateButtons = findViewById(R.id.rate_buttons)
        rateDetail = findViewById(R.id.rate_detail)
        batteryDetail = findViewById(R.id.battery_detail)
        sensorList = findViewById(R.id.sensor_list)
        diag = findViewById(R.id.diag)

        phoneView.screenColor = color(R.color.accent)
        phoneView.bodyColor = color(R.color.widget)
        phoneView.edgeColor = color(R.color.muted)

        startStop.setOnClickListener { onStartStop() }
        findViewById<Button>(R.id.find_pc).setOnClickListener { findPcs() }
        findViewById<Button>(R.id.scan_qr).setOnClickListener { scanQr() }
        findViewById<Button>(R.id.add_pc).setOnClickListener { addPcDialog() }
        findViewById<Button>(R.id.preview_center).setOnClickListener { phoneView.center() }

        val prefs = getSharedPreferences(HeadTrackerService.PREFS, MODE_PRIVATE)
        val vibrate = findViewById<SwitchCompat>(R.id.vibrate)
        vibrate.isChecked = prefs.getBoolean(HeadTrackerService.PREF_VIBRATE, true)
        vibrate.setOnCheckedChangeListener { _, on ->
            prefs.edit().putBoolean(HeadTrackerService.PREF_VIBRATE, on).apply()
        }

        buildRateButtons()
        buildLanguageButtons()
        buildSensorList()
        buildPcList()
    }

    override fun onResume() {
        super.onResume()
        handler.post(refresh)
    }

    override fun onPause() {
        super.onPause()
        handler.removeCallbacks(refresh)
    }

    private fun color(id: Int) = ContextCompat.getColor(this, id)

    // ---- Start / stop and status ----

    private fun onStartStop() {
        if (HeadTrackerService.running.get()) {
            HeadTrackerService.stop(this)
            handler.postDelayed({ updateStatus() }, 300)
            return
        }
        val pc = store.selected()
        if (pc == null) {
            findResult.text = getString(R.string.no_pc_selected)
            return
        }
        if (ContextCompat.checkSelfPermission(this, Manifest.permission.POST_NOTIFICATIONS)
            != PackageManager.PERMISSION_GRANTED
        ) {
            ActivityCompat.requestPermissions(this, arrayOf(Manifest.permission.POST_NOTIFICATIONS), 1)
        }
        try {
            HeadTrackerService.start(this, pc.host, pc.port)
        } catch (e: Exception) {
            HeadTrackerService.lastError.set(e.toString())
        }
        handler.postDelayed({ updateStatus() }, 300)
    }

    private fun updateStatus() {
        val running = HeadTrackerService.running.get()
        val pc = store.selected()
        val name = pc?.displayName ?: "—"
        val dotColor: Int
        if (!running) {
            dotColor = color(R.color.muted)
            statusTitle.text = getString(R.string.status_stopped)
            statusDetail.text = getString(R.string.status_stopped_detail)
            startStop.text = getString(R.string.start)
            startStop.setBackgroundResource(R.drawable.button_primary)
            startStop.setTextColor(color(R.color.bg))
        } else {
            startStop.text = getString(R.string.stop)
            startStop.setBackgroundResource(R.drawable.button_stop)
            startStop.setTextColor(color(R.color.bad))
            if (HeadTrackerService.pcAlive()) {
                dotColor = color(R.color.good)
                statusTitle.text = getString(R.string.status_connected, name)
                val rtt = HeadTrackerService.pcRttUs.get()
                val rttText = if (rtt > 0) "%.1f ms".format(rtt / 1000.0) else getString(R.string.unknown)
                var detail = getString(
                    R.string.status_connected_detail,
                    HeadTrackerService.measuredHz.get(),
                    rttText,
                    getString(if (HeadTrackerService.pcMouseOn.get()) R.string.mouse_on else R.string.mouse_off),
                )
                if (!HeadTrackerService.pcCalibrated.get()) detail += " " + getString(R.string.not_calibrated)
                statusDetail.text = detail
            } else {
                dotColor = color(R.color.warn)
                statusTitle.text = getString(R.string.status_waiting)
                statusDetail.text = getString(R.string.status_waiting_detail, name)
            }
        }
        (statusDot.background.mutate() as? GradientDrawable)?.setColor(dotColor)
        previewHint.text = getString(if (running) R.string.preview_hint else R.string.preview_off)

        val rate = getSharedPreferences(HeadTrackerService.PREFS, MODE_PRIVATE)
            .getInt(HeadTrackerService.PREF_RATE, 0)
        if (rate != lastRateShown) {
            lastRateShown = rate
            showRate(rate)
        }
        val sensor = getSharedPreferences(HeadTrackerService.PREFS, MODE_PRIVATE)
            .getInt(HeadTrackerService.PREF_SENSOR, SensorChoice.GAME)
        if (sensor != lastSensorShown) {
            lastSensorShown = sensor
            buildSensorList()
        }

        val b = HeadTrackerService.readBattery(this)
        val drain = if (b.currentMa == Int.MIN_VALUE) getString(R.string.unknown) else "${-b.currentMa} mA"
        var line = getString(
            R.string.battery_line,
            b.percent.coerceAtMost(100),
            if (b.charging) getString(R.string.battery_charging) else "%.0f °C".format(b.tempDeciC / 10.0),
            drain,
        )
        HeadTrackerService.hoursLeft(this, b)?.let { line += getString(R.string.battery_left, it) }
        batteryDetail.text = line
        if (running) {
            rateDetail.text = describeRate(rate) + "\n" +
                getString(R.string.rate_measured, HeadTrackerService.measuredHz.get())
        }

        val delay = HeadTrackerService.deliveryDelayNs.get()
        diag.text = getString(
            R.string.diag_text,
            HeadTrackerService.samplesSent.get(),
            HeadTrackerService.sendErrors.get(),
            if (delay >= 0) "%.1f ms".format(delay / 1e6) else "—",
            HeadTrackerService.lastError.get() ?: "—",
        )
    }

    // ---- PCs ----

    private fun buildPcList() {
        pcList.removeAllViews()
        val all = store.all()
        val sel = store.selected()?.key
        pcEmpty.visibility = if (all.isEmpty()) View.VISIBLE else View.GONE
        for (pc in all) {
            val row = LinearLayout(this).apply {
                orientation = LinearLayout.HORIZONTAL
                gravity = Gravity.CENTER_VERTICAL
                setPadding(0, dp(6), 0, dp(6))
            }
            val texts = LinearLayout(this).apply {
                orientation = LinearLayout.VERTICAL
                layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
            }
            val isSel = pc.key == sel
            texts.addView(TextView(this).apply {
                text = pc.displayName
                textSize = 16f
                setTextColor(color(if (isSel) R.color.accent else R.color.text))
                paint.isFakeBoldText = true
            })
            texts.addView(TextView(this).apply {
                val extra = if (isSel) " · " + getString(R.string.selected) else ""
                text = "${pc.host}:${pc.port}$extra"
                textSize = 12.5f
                setTextColor(color(R.color.muted))
            })
            row.addView(texts)
            if (!isSel) {
                row.addView(smallButton(getString(R.string.use)) {
                    store.select(pc)
                    if (HeadTrackerService.running.get()) HeadTrackerService.start(this, pc.host, pc.port)
                    buildPcList()
                    updateStatus()
                })
            }
            row.addView(smallButton(getString(R.string.rename)) { renameDialog(pc) })
            row.addView(smallButton("✕") { deleteDialog(pc) })
            row.setOnClickListener {
                store.select(pc)
                buildPcList()
            }
            pcList.addView(row)
        }
    }

    private fun smallButton(label: String, onClick: () -> Unit): Button =
        Button(this, null, 0, R.style.SecondaryButton).apply {
            text = label
            minWidth = 0
            minimumWidth = 0
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, dp(40)
            ).apply { marginStart = dp(6) }
            setOnClickListener { onClick() }
        }

    private fun findPcs() {
        findResult.text = getString(R.string.searching)
        Thread {
            val found = try {
                Discovery.find(this)
            } catch (_: Exception) {
                emptyList()
            }
            runOnUiThread {
                var first: SavedPc? = null
                for (pc in found) {
                    val stored = store.upsert(pc)
                    if (first == null) first = stored
                }
                if (store.selected() == null && first != null) store.select(first!!)
                findResult.text = if (found.isEmpty()) getString(R.string.found_none)
                else getString(R.string.found_n, found.size)
                buildPcList()
            }
        }.start()
    }

    private fun scanQr() {
        try {
            GmsBarcodeScanning.getClient(this).startScan()
                .addOnSuccessListener { code ->
                    val pc = code.rawValue?.let { Discovery.parseQr(it) }
                    if (pc == null) {
                        findResult.text = getString(R.string.qr_invalid)
                    } else {
                        val stored = store.upsert(pc)
                        store.select(stored)
                        findResult.text = getString(R.string.qr_added, stored.displayName)
                        buildPcList()
                    }
                }
                .addOnFailureListener { e -> findResult.text = getString(R.string.qr_error, e.message ?: "") }
        } catch (e: Exception) {
            findResult.text = getString(R.string.qr_error, e.message ?: "")
        }
    }

    private fun addPcDialog() {
        val box = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(20), dp(8), dp(20), 0)
        }
        val host = EditText(this).apply { hint = getString(R.string.add_host); inputType = InputType.TYPE_CLASS_TEXT }
        val port = EditText(this).apply {
            hint = getString(R.string.add_port)
            inputType = InputType.TYPE_CLASS_NUMBER
            setText(HeadTrackerService.DEFAULT_PORT.toString())
        }
        val name = EditText(this).apply { hint = getString(R.string.add_name); inputType = InputType.TYPE_CLASS_TEXT }
        box.addView(host); box.addView(port); box.addView(name)
        AlertDialog.Builder(this)
            .setTitle(R.string.add_title)
            .setView(box)
            .setPositiveButton(R.string.ok) { _, _ ->
                val h = host.text.toString().trim()
                if (h.isEmpty()) return@setPositiveButton
                val p = port.text.toString().toIntOrNull() ?: HeadTrackerService.DEFAULT_PORT
                val stored = store.upsert(SavedPc(h, p, "", name.text.toString().trim().ifBlank { null }))
                store.select(stored)
                buildPcList()
            }
            .setNegativeButton(R.string.cancel, null)
            .show()
    }

    private fun renameDialog(pc: SavedPc) {
        val edit = EditText(this).apply {
            setText(pc.customName ?: "")
            hint = getString(R.string.rename_hint, pc.name.ifBlank { pc.host })
            inputType = InputType.TYPE_CLASS_TEXT
        }
        val box = LinearLayout(this).apply {
            setPadding(dp(20), dp(8), dp(20), 0)
            addView(edit, LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT))
        }
        AlertDialog.Builder(this)
            .setTitle(R.string.rename_title)
            .setView(box)
            .setPositiveButton(R.string.ok) { _, _ ->
                store.rename(pc, edit.text.toString())
                buildPcList()
            }
            .setNegativeButton(R.string.cancel, null)
            .show()
    }

    private fun deleteDialog(pc: SavedPc) {
        AlertDialog.Builder(this)
            .setMessage(getString(R.string.delete_confirm, pc.displayName))
            .setPositiveButton(R.string.delete) { _, _ ->
                store.remove(pc)
                buildPcList()
            }
            .setNegativeButton(R.string.cancel, null)
            .show()
    }

    // ---- Rate ----

    private fun buildRateButtons() {
        rateButtons.removeAllViews()
        val labels = intArrayOf(R.string.rate_saver, R.string.rate_balanced, R.string.rate_smooth, R.string.rate_max)
        for ((i, hz) in rates.withIndex()) {
            val b = Button(this, null, 0, R.style.SecondaryButton).apply {
                text = getString(labels[i])
                textSize = 13f
                tag = hz
                layoutParams = LinearLayout.LayoutParams(0, dp(56), 1f).apply {
                    if (i > 0) marginStart = dp(6)
                }
                setOnClickListener {
                    HeadTrackerService.chooseRate(this@MainActivity, hz)
                    lastRateShown = -1
                    updateStatus()
                }
            }
            rateButtons.addView(b)
        }
    }

    private fun showRate(rate: Int) {
        for (i in 0 until rateButtons.childCount) {
            val b = rateButtons.getChildAt(i) as Button
            val sel = b.tag == rate
            b.isSelected = sel
            b.setTextColor(color(if (sel) R.color.bg else R.color.text))
        }
        rateDetail.text = describeRate(rate)
    }

    private fun describeRate(rate: Int): String = when (rate) {
        50 -> getString(R.string.rate_saver_desc)
        100 -> getString(R.string.rate_balanced_desc)
        200 -> getString(R.string.rate_smooth_desc)
        0 -> getString(R.string.rate_max_desc)
        else -> getString(R.string.rate_custom_desc, rate)
    }

    // ---- Sensor ----

    private fun buildSensorList() {
        sensorList.removeAllViews()
        val sm = getSystemService(SENSOR_SERVICE) as SensorManager
        val current = getSharedPreferences(HeadTrackerService.PREFS, MODE_PRIVATE)
            .getInt(HeadTrackerService.PREF_SENSOR, SensorChoice.GAME)
        val names = mapOf(
            SensorChoice.GAME to (R.string.sensor_game to R.string.sensor_game_desc),
            SensorChoice.COMPASS to (R.string.sensor_compass to R.string.sensor_compass_desc),
            SensorChoice.AOSP to (R.string.sensor_aosp to R.string.sensor_aosp_desc),
        )
        for (id in SensorChoice.ALL) {
            val (title, desc) = names.getValue(id)
            val sensor = SensorChoice.find(sm, id)
            val box = LinearLayout(this).apply {
                orientation = LinearLayout.VERTICAL
                setPadding(dp(10), dp(8), dp(10), dp(10))
                layoutParams = LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT
                ).apply { topMargin = dp(8) }
                background = GradientDrawable().apply {
                    cornerRadius = dp(10).toFloat()
                    setColor(color(if (id == current) R.color.accent_dim else R.color.widget))
                }
            }
            val radio = RadioButton(this).apply {
                text = getString(title)
                textSize = 16f
                isChecked = id == current
                isEnabled = sensor != null
                setTextColor(color(R.color.text))
                buttonTintList = ColorStateList.valueOf(color(R.color.accent))
                setOnClickListener {
                    HeadTrackerService.chooseSensor(this@MainActivity, id)
                    lastSensorShown = -1
                    updateStatus()
                }
            }
            box.addView(radio)
            box.addView(TextView(this).apply {
                text = getString(desc)
                textSize = 13f
                setTextColor(color(R.color.muted))
                setPadding(dp(6), 0, 0, 0)
            })
            box.addView(TextView(this).apply {
                text = if (sensor == null) getString(R.string.sensor_missing)
                else getString(R.string.sensor_specs, SensorChoice.maxRateHz(sensor), sensor.power)
                textSize = 12.5f
                setTextColor(color(if (sensor == null) R.color.warn else R.color.text))
                setPadding(dp(6), dp(4), 0, 0)
            })
            box.setOnClickListener { if (sensor != null) radio.performClick() }
            sensorList.addView(box)
        }
    }

    // ---- Language ----

    private fun buildLanguageButtons() {
        val box = findViewById<LinearLayout>(R.id.language_buttons)
        val current = AppCompatDelegate.getApplicationLocales().toLanguageTags()
        val options = listOf(
            "" to getString(R.string.lang_system),
            "it" to getString(R.string.lang_it),
            "en" to getString(R.string.lang_en),
        )
        for ((i, opt) in options.withIndex()) {
            val (tag, label) = opt
            val sel = current.startsWith(tag) && (tag.isNotEmpty() || current.isEmpty())
            box.addView(Button(this, null, 0, R.style.SecondaryButton).apply {
                text = label
                isSelected = sel
                setTextColor(color(if (sel) R.color.bg else R.color.text))
                layoutParams = LinearLayout.LayoutParams(0, dp(44), 1f).apply {
                    if (i > 0) marginStart = dp(6)
                }
                setOnClickListener {
                    AppCompatDelegate.setApplicationLocales(
                        if (tag.isEmpty()) LocaleListCompat.getEmptyLocaleList()
                        else LocaleListCompat.forLanguageTags(tag)
                    )
                }
            })
        }
    }

    private fun dp(v: Int) = (v * resources.displayMetrics.density).toInt()
}
