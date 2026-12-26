package dev.negs.app

import kotlin.math.abs

/**
 * Immutable snapshot of all user-editable state for undo/redo. The brightness
 * match goes with the edit (desktop's `EditState.brightness_match`):
 * `prep.exposure_ev` is its EV plus the Exposure slider's offset.
 */
data class EditSnapshot(
    val edit: Edit,
    val crop: CropSettings,
    val rotation: Int,
    val flip: Boolean,
    val border: BorderSettings,
    val match: Editor.Match? = null,
    val repairs: List<Repair> = emptyList(),
    val dodgeBurn: List<DodgeBurnAdjustment> = emptyList(),
    val label: String? = null,
)

/**
 * This with the match solved as [ev]: the total moves with the match, keeping
 * the user's Exposure above it; under 0.05 EV the values stay and are only
 * marked current. The match must be on.
 */
fun EditSnapshot.matched(ev: Double, limited: Boolean, inputs: String): EditSnapshot {
    val m = match ?: return this
    val solved = m.copy(inputs = inputs, limited = limited)
    if (m.ev != null && abs(ev - m.ev) < 0.05) return copy(match = solved)
    val offset = (edit.params.at("prep.exposure_ev").number() ?: 0.0) - (m.ev ?: 0.0)
    val total = (if (abs(offset) < 1e-9) ev else ev + offset).coerceIn(-3.0, 3.0)
    return copy(edit = edit.copy(params = edit.params.with("prep.exposure_ev", total.json())), match = solved.copy(ev = ev))
}

/**
 * Bounded undo/redo stack for [EditSnapshot]s.
 *
 * Call [record] with the snapshot *before* applying a user edit (so the
 * current state lives outside the stack, and [undo]/[redo] exchange it with
 * the top of the past/future stacks).
 */
class UndoStack(private val maxSize: Int = 50) {
    private val past = ArrayDeque<EditSnapshot>()
    private val future = ArrayDeque<EditSnapshot>()

    val canUndo: Boolean get() = past.isNotEmpty()
    val canRedo: Boolean get() = future.isNotEmpty()
    val undoLabel: String? get() = past.lastOrNull()?.label
    val redoLabel: String? get() = future.lastOrNull()?.label
    val undoSize: Int get() = past.size
    val redoSize: Int get() = future.size

    fun reset(@Suppress("UNUSED_PARAMETER") initial: EditSnapshot) {
        past.clear()
        future.clear()
    }

    /**
     * The photograph turned out to be a RAW with a match to solve: the steps
     * taken before that was known have it too, so undoing them keeps it on.
     */
    fun startMatch(match: Editor.Match) {
        for (steps in listOf(past, future)) for (i in steps.indices) steps[i] = steps[i].copy(match = match)
    }

    /** Pushes [snapshot] if it differs from the current top, clearing redo. */
    fun record(snapshot: EditSnapshot) {
        if (maxSize <= 0) return
        if (past.lastOrNull() == snapshot) return
        future.clear()
        past.addLast(snapshot)
        while (past.size > maxSize) past.removeFirst()
    }

    /** Pops the most recent past snapshot and pushes [current] to redo. */
    fun undo(current: EditSnapshot): EditSnapshot? {
        if (past.isEmpty()) return null
        val previous = past.removeLast()
        future.addLast(current.copy(label = previous.label))
        while (future.size > maxSize) future.removeFirst()
        return previous
    }

    /** Pops the most recent undone snapshot and pushes [current] to undo. */
    fun redo(current: EditSnapshot): EditSnapshot? {
        if (future.isEmpty()) return null
        val next = future.removeLast()
        past.addLast(current.copy(label = next.label))
        while (past.size > maxSize) past.removeFirst()
        return next
    }
}
