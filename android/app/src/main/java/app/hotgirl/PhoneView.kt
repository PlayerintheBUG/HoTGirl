package app.hotgirl

import android.content.Context
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.Path
import android.util.AttributeSet
import android.view.View
import kotlin.math.sqrt

/**
 * The phone drawn as a 3D box, turned like the real one relative to the
 * moment [center] was called: to check the mount is straight.
 */
class PhoneView @JvmOverloads constructor(
    context: Context,
    attrs: AttributeSet? = null,
) : View(context, attrs) {

    private var ref: FloatArray? = null
    private var quat: FloatArray? = null

    private val fill = Paint(Paint.ANTI_ALIAS_FLAG).apply { style = Paint.Style.FILL }
    private val edge = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeWidth = 2f * resources.displayMetrics.density
        strokeJoin = Paint.Join.ROUND
    }
    private val path = Path()

    var screenColor = 0xFF00C8E6.toInt()
    var bodyColor = 0xFF2A303C.toInt()
    var edgeColor = 0xFF8B92A3.toInt()

    /** Next orientation, x/y/z/w as the sensor gives it. */
    fun setQuaternion(q: FloatArray?) {
        if (q == null) return
        if (ref == null) ref = q.copyOf()
        quat = q
        invalidate()
    }

    /** The current orientation becomes the straight one. */
    fun center() {
        ref = quat?.copyOf()
        invalidate()
    }

    override fun onDraw(canvas: Canvas) {
        val q = quat ?: return
        val r = ref ?: return
        // Rotation relative to the reference, in the reference phone frame:
        // rel = conj(r) * q.
        val rel = mul(conj(r), q)
        val m = toMatrix(rel)

        // Box in phone coordinates (x right, y up, z out of the screen), mm.
        val hx = 36f; val hy = 75f; val hz = 5f
        val corners = Array(8) { i ->
            floatArrayOf(
                if (i and 1 != 0) hx else -hx,
                if (i and 2 != 0) hy else -hy,
                if (i and 4 != 0) hz else -hz,
            )
        }
        // Seen from the front: the screen faces the viewer at rest.
        val cx = width / 2f
        val cy = height / 2f
        val scale = minOf(width, height) / 190f
        val p = Array(8) { i ->
            val v = corners[i]
            val x = m[0] * v[0] + m[1] * v[1] + m[2] * v[2]
            val y = m[3] * v[0] + m[4] * v[1] + m[5] * v[2]
            val z = m[6] * v[0] + m[7] * v[1] + m[8] * v[2]
            val persp = 420f / (420f - z)
            floatArrayOf(cx + x * scale * persp, cy - y * scale * persp, z)
        }
        // Faces: corner indices, and which one is the screen.
        val faces = listOf(
            intArrayOf(4, 5, 7, 6) to 0, // front (screen)
            intArrayOf(0, 2, 3, 1) to 1, // back
            intArrayOf(0, 1, 5, 4) to 2, // bottom
            intArrayOf(2, 6, 7, 3) to 3, // top
            intArrayOf(0, 4, 6, 2) to 2, // left
            intArrayOf(1, 3, 7, 5) to 2, // right
        ).sortedBy { (idx, _) -> idx.sumOf { p[it][2].toDouble() } }

        edge.color = edgeColor
        for ((idx, kind) in faces) {
            path.reset()
            path.moveTo(p[idx[0]][0], p[idx[0]][1])
            for (k in 1 until 4) path.lineTo(p[idx[k]][0], p[idx[k]][1])
            path.close()
            fill.color = when (kind) {
                0 -> screenColor
                3 -> edgeColor
                else -> bodyColor
            }
            canvas.drawPath(path, fill)
            canvas.drawPath(path, edge)
        }
    }

    private fun conj(q: FloatArray) = floatArrayOf(-q[0], -q[1], -q[2], q[3])

    private fun mul(a: FloatArray, b: FloatArray): FloatArray {
        val (ax, ay, az, aw) = a
        val (bx, by, bz, bw) = b
        return floatArrayOf(
            aw * bx + ax * bw + ay * bz - az * by,
            aw * by - ax * bz + ay * bw + az * bx,
            aw * bz + ax * by - ay * bx + az * bw,
            aw * bw - ax * bx - ay * by - az * bz,
        )
    }

    private fun toMatrix(q0: FloatArray): FloatArray {
        val n = sqrt(q0[0] * q0[0] + q0[1] * q0[1] + q0[2] * q0[2] + q0[3] * q0[3]).takeIf { it > 0f } ?: 1f
        val x = q0[0] / n; val y = q0[1] / n; val z = q0[2] / n; val w = q0[3] / n
        return floatArrayOf(
            1 - 2 * (y * y + z * z), 2 * (x * y - z * w), 2 * (x * z + y * w),
            2 * (x * y + z * w), 1 - 2 * (x * x + z * z), 2 * (y * z - x * w),
            2 * (x * z - y * w), 2 * (y * z + x * w), 1 - 2 * (x * x + y * y),
        )
    }
}
