package dev.negs.app

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.jsonObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class GooglePhotosTest {
    @Test
    fun parsesSessionAndFiltersVideos() {
        val sessionJson = Json.parseToJsonElement(
            """{"id":"abc","pickerUri":"https://photospicker.google.com/p/1","mediaItemsSet":true,"pollingConfig":{"pollInterval":"2s"}}""",
        ).jsonObject
        val session = GooglePhotos.parseSession(sessionJson)
        assertNotNull(session)
        assertEquals("abc", session!!.id)
        assertTrue(session.mediaItemsSet)
        assertEquals(2000L, session.pollIntervalMs)

        val itemsJson = Json.parseToJsonElement(
            """{"mediaItems":[
                {"id":"1","mediaFile":{"baseUrl":"https://lh3.example/1","mimeType":"image/jpeg","filename":"a.jpg"}},
                {"id":"2","mediaFile":{"baseUrl":"https://lh3.example/2","mimeType":"video/mp4","filename":"b.mp4"}}
            ],"nextPageToken":"tok"}""",
        ).jsonObject
        val (items, next) = GooglePhotos.parseMediaItems(itemsJson)
        assertEquals(1, items.size)
        assertEquals("a.jpg", items[0].filename)
        assertEquals("tok", next)

        assertNull(GooglePhotos.parseDurationMs("-1s"))
        assertNull(GooglePhotos.parseDurationMs("NaNs"))
        assertEquals(2500L, GooglePhotos.parseDurationMs("2.5s"))
        assertEquals("_CON.JPG", GooglePhotos.safeFilename("CON.JPG", "1"))
        assertEquals("a_b_gpj.png", GooglePhotos.safeFilename("a\u0000b\u202Egpj.png", "1"))
        assertEquals("gphotos_99.jpg", GooglePhotos.safeFilename("...", "99"))
        assertTrue(GooglePhotos.safeFilename("a".repeat(300) + ".RAF", "1").length <= 180)
    }
}
