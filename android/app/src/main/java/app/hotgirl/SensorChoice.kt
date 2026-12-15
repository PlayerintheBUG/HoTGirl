package app.hotgirl

import android.hardware.Sensor
import android.hardware.SensorManager

/**
 * The orientation sensors the user can pick. The id is sent to the PC, so
 * keep the numbers: 0 game rotation (default), 1 rotation with compass,
 * 2 AOSP game rotation (computed on the main processor, high rate).
 */
object SensorChoice {
    const val GAME = 0
    const val COMPASS = 1
    const val AOSP = 2
    val ALL = intArrayOf(GAME, COMPASS, AOSP)

    fun find(sm: SensorManager, id: Int): Sensor? = when (id) {
        GAME -> sm.getDefaultSensor(Sensor.TYPE_GAME_ROTATION_VECTOR)
        COMPASS -> sm.getDefaultSensor(Sensor.TYPE_ROTATION_VECTOR)
        AOSP -> {
            val default = sm.getDefaultSensor(Sensor.TYPE_GAME_ROTATION_VECTOR)
            sm.getSensorList(Sensor.TYPE_GAME_ROTATION_VECTOR).firstOrNull {
                it != default && it.vendor.contains("AOSP", ignoreCase = true)
            }
        }
        else -> null
    }

    /** Highest rate the sensor offers, in Hz, or 0 if unknown. */
    fun maxRateHz(s: Sensor): Int = if (s.minDelay > 0) 1_000_000 / s.minDelay else 0
}
