package tv.getvelvet

import org.json.JSONArray
import org.json.JSONObject

/** Folds `/api/v1/anime/discovery` into the main discovery catalog. */
object AnimeDiscovery {
    private const val SECTION = "anime"
    private const val ADDON_FEED_PREFIX = "addoncat:"

    /**
     * [catalog] with its anime categories replaced by [anime]. The catalog's own Stremio addon
     * shelves stay, after the native ones, unless [anime] already lists them.
     */
    fun mergeDiscovery(catalog: JSONObject, anime: JSONArray): JSONObject {
        val base = catalog.optJSONArray("categories") ?: JSONArray()
        val merged = JSONArray()
        val addonShelves = mutableListOf<JSONObject>()
        for (i in 0 until base.length()) {
            val obj = base.optJSONObject(i) ?: continue
            when {
                obj.optString("section") != SECTION -> merged.put(obj)
                obj.optString("id").startsWith(ADDON_FEED_PREFIX) -> addonShelves.add(obj)
            }
        }
        val listed = mutableSetOf<String>()
        for (i in 0 until anime.length()) {
            val obj = anime.optJSONObject(i) ?: continue
            listed.add(obj.optString("id"))
            merged.put(obj)
        }
        addonShelves.filter { it.optString("id") !in listed }.forEach { merged.put(it) }
        return JSONObject(catalog.toString()).put("categories", merged)
    }
}
