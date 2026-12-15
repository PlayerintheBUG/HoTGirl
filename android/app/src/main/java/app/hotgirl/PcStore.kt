package app.hotgirl

import android.content.Context
import org.json.JSONArray
import org.json.JSONObject

/** A PC the phone knows: found on the network, scanned or typed in. */
data class SavedPc(
    val host: String,
    val port: Int,
    /** Name the PC announces (its host name). */
    val name: String,
    /** Name given on the phone; wins over [name] when set. */
    val customName: String? = null,
) {
    val displayName: String get() = customName?.takeIf { it.isNotBlank() } ?: name.ifBlank { host }
    val key: String get() = "$host:$port"
}

/** Saved PCs and the selected one, in shared preferences. */
class PcStore(context: Context) {
    private val prefs = context.getSharedPreferences(HeadTrackerService.PREFS, Context.MODE_PRIVATE)

    fun all(): List<SavedPc> {
        val text = prefs.getString(KEY_LIST, null)
        val list = mutableListOf<SavedPc>()
        if (text != null) {
            try {
                val arr = JSONArray(text)
                for (i in 0 until arr.length()) {
                    val o = arr.getJSONObject(i)
                    list += SavedPc(
                        o.getString("host"),
                        o.getInt("port"),
                        o.optString("name", ""),
                        o.optString("custom", "").ifBlank { null },
                    )
                }
            } catch (_: Exception) {
            }
        }
        // The address of the first app versions.
        val oldHost = prefs.getString(HeadTrackerService.PREF_HOST, null)
        if (list.isEmpty() && !oldHost.isNullOrBlank()) {
            val pc = SavedPc(oldHost, prefs.getInt(HeadTrackerService.PREF_PORT, HeadTrackerService.DEFAULT_PORT), "")
            list += pc
            save(list)
            select(pc)
        }
        return list
    }

    private fun save(list: List<SavedPc>) {
        val arr = JSONArray()
        for (pc in list) {
            arr.put(
                JSONObject()
                    .put("host", pc.host)
                    .put("port", pc.port)
                    .put("name", pc.name)
                    .put("custom", pc.customName ?: "")
            )
        }
        prefs.edit().putString(KEY_LIST, arr.toString()).apply()
    }

    /**
     * Adds a PC or updates the one at the same address; a PC already known
     * by name but at a new address (DHCP) is moved there. Keeps its custom
     * name. Returns the stored entry.
     */
    fun upsert(pc: SavedPc): SavedPc {
        val list = all().toMutableList()
        var i = list.indexOfFirst { it.key == pc.key }
        if (i < 0 && pc.name.isNotBlank()) i = list.indexOfFirst { it.name == pc.name }
        val oldKey = if (i >= 0) list[i].key else null
        val stored = if (i >= 0) {
            val old = list[i]
            pc.copy(
                name = pc.name.ifBlank { old.name },
                customName = pc.customName ?: old.customName,
            ).also { list[i] = it }
        } else {
            pc.also { list += it }
        }
        save(list)
        if (oldKey != null && selected()?.key == oldKey) select(stored)
        return stored
    }

    fun rename(pc: SavedPc, custom: String?) {
        val list = all().map { if (it.key == pc.key) it.copy(customName = custom?.trim()?.ifBlank { null }) else it }
        save(list)
    }

    fun remove(pc: SavedPc) {
        save(all().filter { it.key != pc.key })
        if (selected()?.key == pc.key) prefs.edit().remove(HeadTrackerService.PREF_HOST).apply()
    }

    fun select(pc: SavedPc) {
        prefs.edit()
            .putString(HeadTrackerService.PREF_HOST, pc.host)
            .putInt(HeadTrackerService.PREF_PORT, pc.port)
            .apply()
    }

    fun selected(): SavedPc? {
        val host = prefs.getString(HeadTrackerService.PREF_HOST, null) ?: return null
        val port = prefs.getInt(HeadTrackerService.PREF_PORT, HeadTrackerService.DEFAULT_PORT)
        return all().firstOrNull { it.host == host && it.port == port } ?: SavedPc(host, port, "")
    }

    companion object {
        private const val KEY_LIST = "saved_pcs"
    }
}
