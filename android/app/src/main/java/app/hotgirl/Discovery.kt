package app.hotgirl

import android.content.Context
import android.net.ConnectivityManager
import android.os.SystemClock
import java.net.DatagramPacket
import java.net.DatagramSocket
import java.net.Inet4Address
import java.net.InetAddress

/** Finds HoTGirl PCs on the local network with a UDP broadcast. */
object Discovery {
    /**
     * Broadcasts a discover packet a few times and collects the answers for
     * [timeoutMs]. Blocking: call it off the main thread.
     */
    fun find(context: Context, port: Int = HeadTrackerService.DEFAULT_PORT, timeoutMs: Long = 1500): List<SavedPc> {
        val targets = broadcastAddresses(context)
        val found = LinkedHashMap<String, SavedPc>()
        DatagramSocket().use { sock ->
            sock.broadcast = true
            sock.soTimeout = 200
            val out = ByteArray(Proto.HEADER_LEN)
            val buf = ByteArray(256)
            val end = SystemClock.elapsedRealtime() + timeoutMs
            var sent = 0
            while (SystemClock.elapsedRealtime() < end) {
                // Three rounds: a single UDP packet may be lost.
                if (sent < 3) {
                    Proto.writeHeader(out, Proto.KIND_DISCOVER, sent, SystemClock.elapsedRealtimeNanos())
                    for (t in targets) {
                        try {
                            sock.send(DatagramPacket(out, out.size, t, port))
                        } catch (_: Exception) {
                        }
                    }
                    sent++
                }
                val p = DatagramPacket(buf, buf.size)
                try {
                    sock.receive(p)
                } catch (_: Exception) {
                    continue
                }
                if (Proto.kindOf(buf, p.length) != Proto.KIND_ANNOUNCE) continue
                if (p.length < Proto.ANNOUNCE_PACKET_LEN) continue
                val pcPort = Proto.readU16(buf, 16)
                val n = (buf[18].toInt() and 0xFF).coerceAtMost(61)
                val name = String(buf, 19, n, Charsets.UTF_8)
                val host = p.address.hostAddress ?: continue
                val pc = SavedPc(host, pcPort, name)
                found[pc.key] = pc
            }
        }
        return found.values.toList()
    }

    /** 255.255.255.255 and the broadcast address of the current network. */
    private fun broadcastAddresses(context: Context): List<InetAddress> {
        val list = mutableListOf<InetAddress>(InetAddress.getByName("255.255.255.255"))
        try {
            val cm = context.getSystemService(ConnectivityManager::class.java)
            val lp = cm.getLinkProperties(cm.activeNetwork)
            for (la in lp?.linkAddresses.orEmpty()) {
                val a = la.address as? Inet4Address ?: continue
                val prefix = la.prefixLength
                if (prefix !in 1..31) continue
                val ip = a.address.fold(0) { acc, b -> (acc shl 8) or (b.toInt() and 0xFF) }
                val mask = -1 shl (32 - prefix)
                val bc = ip or mask.inv()
                val bytes = ByteArray(4) { i -> (bc shr (24 - 8 * i)).toByte() }
                list += InetAddress.getByAddress(bytes)
            }
        } catch (_: Exception) {
        }
        return list
    }

    /** Parses `hotgirl://192.168.1.4:5555?name=PC`, the PC app's QR code. */
    fun parseQr(text: String): SavedPc? {
        val uri = try {
            android.net.Uri.parse(text.trim())
        } catch (_: Exception) {
            return null
        }
        if (uri.scheme != "hotgirl") return null
        val host = uri.host ?: return null
        val port = if (uri.port > 0) uri.port else HeadTrackerService.DEFAULT_PORT
        return SavedPc(host, port, uri.getQueryParameter("name") ?: "")
    }
}
