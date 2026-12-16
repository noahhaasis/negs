package dev.negs.app

import kotlinx.serialization.json.JsonObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class UndoStackTest {
    private fun snapshot(
        film: String = "kodak_portra_400",
        exposure: Double = 0.0,
        rotation: Int = 0,
        flip: Boolean = false,
        borderEnabled: Boolean = false,
    ): EditSnapshot = EditSnapshot(
        edit = Edit(
            film = film,
            paper = "kodak_portra_endura",
            params = JsonObject(emptyMap()).with("prep.exposure_ev", exposure.json()),
        ),
        crop = CropSettings.Full,
        rotation = rotation,
        flip = flip,
        border = BorderSettings(enabled = borderEnabled),
    )

    @Test
    fun emptyStackCannotUndoOrRedo() {
        val stack = UndoStack()
        val s0 = snapshot()
        assertFalse(stack.canUndo)
        assertFalse(stack.canRedo)
        assertNull(stack.undo(s0))
        assertNull(stack.redo(s0))
    }

    @Test
    fun recordUndoRedoRoundTrip() {
        val stack = UndoStack()
        val s0 = snapshot(exposure = 0.0)
        val s1 = snapshot(exposure = 0.5)
        val s2 = snapshot(exposure = 1.0, flip = true, rotation = 1)

        stack.reset(s0)
        stack.record(s0) // current is now s1
        stack.record(s1) // current is now s2

        assertTrue(stack.canUndo)
        assertFalse(stack.canRedo)
        assertEquals(2, stack.undoSize)

        val afterUndo1 = stack.undo(s2)
        assertEquals(s1, afterUndo1)
        assertTrue(stack.canUndo)
        assertTrue(stack.canRedo)

        val afterUndo2 = stack.undo(s1)
        assertEquals(s0, afterUndo2)
        assertFalse(stack.canUndo)
        assertTrue(stack.canRedo)

        assertNull(stack.undo(s0))

        val afterRedo1 = stack.redo(s0)
        assertEquals(s1, afterRedo1)
        val afterRedo2 = stack.redo(s1)
        assertEquals(s2, afterRedo2)
        assertFalse(stack.canRedo)
        assertNull(stack.redo(s2))
    }

    @Test
    fun recordAfterUndoClearsRedoStack() {
        val stack = UndoStack()
        val s0 = snapshot(exposure = 0.0)
        val s1 = snapshot(exposure = 0.5)
        val s2 = snapshot(exposure = 1.0)

        stack.record(s0)
        assertEquals(s0, stack.undo(s1))
        assertTrue(stack.canRedo)

        stack.record(s0) // branching to s2
        assertFalse(stack.canRedo)
        assertNull(stack.redo(s2))
        assertEquals(s0, stack.undo(s2))
    }

    @Test
    fun duplicateConsecutiveRecordIsIgnored() {
        val stack = UndoStack()
        val s0 = snapshot(exposure = 0.0)
        stack.record(s0)
        stack.record(s0)
        assertEquals(1, stack.undoSize)
    }

    @Test
    fun boundedCapacityTrimsOldest() {
        val stack = UndoStack(maxSize = 3)
        val states = (0..5).map { snapshot(exposure = it * 0.25) }
        for (i in 0 until 5) {
            stack.record(states[i])
        }
        assertEquals(3, stack.undoSize)

        // Most recent 3 past states should remain: states[4], states[3], states[2]
        assertEquals(states[4], stack.undo(states[5]))
        assertEquals(states[3], stack.undo(states[4]))
        assertEquals(states[2], stack.undo(states[3]))
        assertFalse(stack.canUndo)
        assertNull(stack.undo(states[2]))
    }

    @Test
    fun resetClearsPastAndFuture() {
        val stack = UndoStack()
        val s0 = snapshot(exposure = 0.0)
        val s1 = snapshot(exposure = 1.0)
        stack.record(s0)
        stack.undo(s1)
        assertTrue(stack.canRedo)

        stack.reset(s1)
        assertFalse(stack.canUndo)
        assertFalse(stack.canRedo)
        assertEquals(0, stack.undoSize)
        assertEquals(0, stack.redoSize)
    }
}
