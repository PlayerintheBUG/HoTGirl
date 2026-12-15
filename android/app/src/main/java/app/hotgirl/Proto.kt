package app.hotgirl

/**
 * Wire format shared with the PC (pc/crates/hotgirl-protocol): a 16-byte
 * little-endian header (magic, version, kind, seq, send time) and a payload.
 */
object Proto {
    const val MAGIC = 0x48544752
    const val VERSION = 1
    const val HEADER_LEN = 16

    const val KIND_SAMPLE = 1
    const val KIND_PING = 2
    const val KIND_PONG = 3
    const val KIND_SET_RATE = 4
    const val KIND_DISCOVER = 5
    const val KIND_ANNOUNCE = 6
    const val KIND_PC_STATUS = 7
    const val KIND_PHONE_STATUS = 8

    const val SAMPLE_PACKET_LEN = HEADER_LEN + 28
    const val PONG_PACKET_LEN = HEADER_LEN + 16
    const val SET_RATE_PACKET_LEN = HEADER_LEN + 8
    const val ANNOUNCE_PACKET_LEN = HEADER_LEN + 64
    const val PC_STATUS_PACKET_LEN = HEADER_LEN + 8
    const val PHONE_STATUS_PACKET_LEN = HEADER_LEN + 16

    const val EVENT_REANCHORED = 1
    const val EVENT_STICKER = 2
    const val EVENT_MOUSE_ON = 3
    const val EVENT_MOUSE_OFF = 4

    /** Kind of a datagram, or -1 if it is not ours. */
    fun kindOf(buf: ByteArray, len: Int): Int {
        if (len < HEADER_LEN) return -1
        if (readI32(buf, 0) != MAGIC || buf[4].toInt() != VERSION) return -1
        return buf[5].toInt() and 0xFF
    }

    fun writeHeader(buf: ByteArray, kind: Int, seq: Int, sentTsNs: Long) {
        writeU32(buf, 0, MAGIC)
        buf[4] = VERSION.toByte()
        buf[5] = kind.toByte()
        writeU16(buf, 6, seq)
        writeI64(buf, 8, sentTsNs)
    }

    fun readI32(buf: ByteArray, off: Int): Int {
        var v = 0
        for (i in 3 downTo 0) v = (v shl 8) or (buf[off + i].toInt() and 0xFF)
        return v
    }

    fun readU16(buf: ByteArray, off: Int): Int =
        (buf[off].toInt() and 0xFF) or ((buf[off + 1].toInt() and 0xFF) shl 8)

    fun writeU16(buf: ByteArray, off: Int, v: Int) {
        buf[off] = (v and 0xFF).toByte()
        buf[off + 1] = ((v shr 8) and 0xFF).toByte()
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
