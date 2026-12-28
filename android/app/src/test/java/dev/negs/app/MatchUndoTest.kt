package dev.negs.app

import kotlinx.serialization.json.JsonObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Test

/** Undo and redo with Match camera brightness on: each step keeps its Exposure. */
class MatchUndoTest {
    private val unsolved = Editor.Match()

    private fun step(film: String = PORTRA, exposure: Double = 0.35, match: Editor.Match? = unsolved) = EditSnapshot(
        Edit(film, "kodak_portra_endura", JsonObject(emptyMap()).with("prep.exposure_ev", exposure.json())),
        CropSettings.Full, 0, false, BorderSettings(), match,
    )

    private fun EditSnapshot.exposure() = edit.params.at("prep.exposure_ev").number()!!
    /** The Exposure slider: the user's part above the match. */
    private fun EditSnapshot.offset() = exposure() - (match?.ev ?: 0.0)
    private fun EditSnapshot.film(id: String) = copy(edit = edit.copy(film = id))
    /** The solve's answer for this film, as measured on the sample photograph. */
    private fun EditSnapshot.solve() = matched(if (edit.film == PORTRA) -0.31 else if (edit.film == VELVIA) -0.28 else -0.06, false, edit.film)

    @Test
    fun undoAndRedoBringBackEachStepsExposure() {
        val stack = UndoStack()
        val portra = step().solve()
        assertEquals(0.35, portra.offset(), 1e-9)
        stack.record(portra)
        val superia = portra.film(SUPERIA).solve()
        assertEquals(0.35, superia.offset(), 1e-9)
        assertEquals(0.29, superia.exposure(), 1e-9)

        val undone = stack.undo(superia)!!
        assertEquals(portra, undone)
        // The render loop solves nothing new, and a late look changes nothing.
        assertEquals(undone, undone.solve())
        assertEquals(0.35, undone.offset(), 1e-9)

        val redone = stack.redo(undone)!!
        assertEquals(superia, redone)
        assertEquals(0.35, redone.offset(), 1e-9)
    }

    /** A scanner's Auto balance: 0 EV is reached even from within the 0.05 EV a solve leaves alone. */
    @Test
    fun aMatchOfZeroIsAlwaysReached() {
        val near = step().matched(-0.03, false, "paper")
        assertEquals(0.32, near.exposure(), 1e-9)
        val scanned = near.matched(0.0, false, "scanner")
        assertEquals(0.0, scanned.match!!.ev!!, 0.0)
        assertEquals(0.35, scanned.exposure(), 1e-9)
    }

    @Test
    fun aStepTakenWhileItsSolveRanKeepsTheOffset() {
        val stack = UndoStack()
        val portra = step().solve()
        stack.record(portra)
        // Superia, not solved yet: the old match and total still belong together.
        val pending = portra.film(SUPERIA)
        val undone = stack.undo(pending)!!
        assertEquals(portra, undone)
        val redone = stack.redo(undone)!!
        assertEquals(pending, redone)
        assertEquals(0.35, redone.solve().offset(), 1e-9)

        // Another edit before the answer: that step is solved again when restored.
        stack.record(pending)
        val restored = stack.undo(pending.film(GOLD).matched(0.2, false, GOLD))!!
        assertEquals(0.35, restored.offset(), 1e-9)
        assertEquals(0.35, restored.solve().offset(), 1e-9)
        assertEquals(0.29, restored.solve().exposure(), 1e-9)
    }

    @Test
    fun aChangeUnderTheThresholdKeepsTheValuesOfBothSteps() {
        val stack = UndoStack()
        val portra = step().solve()
        stack.record(portra)
        val velvia = portra.film(VELVIA).solve()
        assertEquals(portra.exposure(), velvia.exposure(), 0.0)
        assertEquals(-0.31, velvia.match!!.ev!!, 0.0)
        assertEquals(portra, stack.undo(velvia))
        assertEquals(velvia, stack.redo(portra))
    }

    @Test
    fun switchingTheMatchIsAStepOfItsOwn() {
        val on = step().solve()
        // Off leaves the edit as it is: only the match tells the steps apart.
        val off = on.copy(match = null)
        assertEquals(on.edit, off.edit)
        assertNotEquals(on, off)
        val stack = UndoStack()
        stack.record(on)
        assertEquals(on, stack.undo(off))
        assertNull(stack.redo(on)!!.match)
    }

    @Test
    fun noMatchNothingMoves() {
        val off = step(match = null)
        assertEquals(off, off.solve())
    }

    @Test
    fun stepsFromBeforeTheRawWasKnownMatchToo() {
        val stack = UndoStack()
        // A film picked while the photograph still develops.
        val before = step(match = null)
        stack.record(before)
        stack.startMatch(unsolved)
        val superia = before.film(SUPERIA).copy(match = unsolved).solve()
        val undone = stack.undo(superia)!!
        assertEquals(unsolved, undone.match)
        assertEquals(0.35, undone.solve().offset(), 1e-9)
        assertEquals(superia, stack.redo(undone.solve()))
    }

    @Test
    fun aPresetKeepsTheMatchOfItsStep() {
        val stack = UndoStack()
        val portra = step().solve()
        val answer = JsonObject(
            mapOf("film" to SUPERIA.json(), "paper" to portra.edit.paper.json(), "params" to portra.edit.params),
        )
        val applied = PresetStatus.Valid(SUPERIA, null, false, "{}").applied(portra, answer)
        assertEquals(portra.match, applied.match)
        stack.record(portra)
        val solved = applied.solve()
        assertEquals(0.35, solved.offset(), 1e-9)
        assertEquals(portra, stack.undo(solved))
        assertEquals(solved, stack.redo(portra))
    }

    private companion object {
        const val PORTRA = "kodak_portra_400"
        const val SUPERIA = "fujifilm_superia_200"
        const val GOLD = "kodak_gold_200"
        const val VELVIA = "fujifilm_velvia_100"
    }
}
