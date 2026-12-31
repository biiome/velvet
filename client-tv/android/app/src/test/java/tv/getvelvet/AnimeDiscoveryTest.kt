package tv.getvelvet

import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Test

class AnimeDiscoveryTest {
    private fun shelf(id: String, section: String) = JSONObject().put("id", id).put("section", section)

    private fun ids(catalog: JSONObject): List<String> {
        val categories = catalog.getJSONArray("categories")
        return (0 until categories.length()).map { categories.getJSONObject(it).getString("id") }
    }

    private val catalog = JSONObject()
        .put("library_only", false)
        .put(
            "categories",
            JSONArray()
                .put(shelf("trending", "movies"))
                .put(shelf("addoncat:lists:anime:season", "anime"))
                .put(shelf("anime_popular", "anime"))
                .put(shelf("addoncat:lists:movie:top", "movies")),
        )

    @Test
    fun nativeAnimeShelvesReplaceTheCatalogsButKeepAddonShelves() {
        val merged = AnimeDiscovery.mergeDiscovery(catalog, JSONArray().put(shelf("anime_season", "anime")))
        assertEquals(
            listOf("trending", "addoncat:lists:movie:top", "anime_season", "addoncat:lists:anime:season"),
            ids(merged),
        )
        assertEquals(false, merged.getBoolean("library_only"))
        assertEquals("the base catalog is left alone", 4, catalog.getJSONArray("categories").length())
    }

    @Test
    fun anAddonShelfInBothCatalogsIsListedOnce() {
        val anime = JSONArray().put(shelf("anime_season", "anime")).put(shelf("addoncat:lists:anime:season", "anime"))
        assertEquals(
            listOf("trending", "addoncat:lists:movie:top", "anime_season", "addoncat:lists:anime:season"),
            ids(AnimeDiscovery.mergeDiscovery(catalog, anime)),
        )
    }
}
