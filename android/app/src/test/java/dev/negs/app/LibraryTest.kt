package dev.negs.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File

class LibraryTest {
    @Test
    fun naturalSortOrdersNumbersNumerically() {
        val names = listOf("IMG_10.JPG", "IMG_2.JPG", "IMG_1.JPG", "IMG_20.JPG")
        val sorted = names.sortedWith { a, b -> Library.naturalCompare(a, b) }
        assertEquals(listOf("IMG_1.JPG", "IMG_2.JPG", "IMG_10.JPG", "IMG_20.JPG"), sorted)
    }

    @Test
    fun filterAndBatchNamingWork() {
        val a = LibraryEntry(File("/a/IMG_1.JPG"), "IMG_1.JPG", 1000L, rating = 4, flag = PhotoFlag.Pick, edited = true, film = "kodak_gold_200")
        val b = LibraryEntry(File("/a/IMG_2.JPG"), "IMG_2.JPG", 2000L, rating = 0, flag = PhotoFlag.Reject, edited = false)
        val picks = Library.sortAndFilter(listOf(a, b), LibrarySort.Name, LibraryFilter(picks = true))
        assertEquals(listOf(a), picks)

        val newest = Library.sortAndFilter(listOf(a, b), LibrarySort.Newest, LibraryFilter())
        assertEquals(listOf(b, a), newest)

        val out = Library.formatBatchName("DSC_0001.NEF", "kodak_portra_400", "{name}_{film}", "jpg")
        assertEquals("DSC_0001_kodak_portra_400.jpg", out)
        assertEquals("DSC_0001 2.jpg", Library.uniqueName("DSC_0001.jpg", setOf("DSC_0001.jpg")))
        assertTrue(Library.SUPPORTED_EXTS.contains("raf"))
        assertTrue(Library.isSupportedName("photo.NEF"))
        assertTrue(!Library.isSupportedName(".hidden.jpg"))
        assertTrue(!Library.isSupportedName("notes.txt"))

        val existing = setOf("a.jpg", "b.jpg")
        assertEquals(ExportResolution.Write("a 2.jpg"), Library.resolveExportName("a.jpg", existing, ExportConflict.Number))
        assertEquals(ExportResolution.Skip, Library.resolveExportName("a.jpg", existing, ExportConflict.Skip))
        assertEquals(ExportResolution.Write("c.jpg"), Library.resolveExportName("c.jpg", existing, ExportConflict.Skip))
        assertEquals(ExportResolution.Write("a.jpg", replaceExisting = true), Library.resolveExportName("a.jpg", existing, ExportConflict.Replace, ownedByUs = { true }))
        assertEquals(ExportResolution.ConflictUnowned("b.jpg"), Library.resolveExportName("b.jpg", existing, ExportConflict.Replace, ownedByUs = { false }))
    }

    @Test
    fun undoStackPreservesActionLabelsAcrossUndoAndRedo() {
        val stack = UndoStack()
        val empty = Edit("a", "b", kotlinx.serialization.json.JsonObject(emptyMap()))
        val s0 = EditSnapshot(empty, CropSettings.Full, 0, false, BorderSettings())
        val s1 = EditSnapshot(empty.copy(film = "c"), CropSettings.Full, 0, false, BorderSettings())
        stack.record(s0.copy(label = "Film stock"))
        assertEquals("Film stock", stack.undoLabel)
        val undone = stack.undo(s1)!!
        assertEquals("a", undone.edit.film)
        assertEquals("Film stock", stack.redoLabel)
        val redone = stack.redo(undone)!!
        assertEquals("c", redone.edit.film)
        assertEquals("Film stock", stack.undoLabel)
    }
}
