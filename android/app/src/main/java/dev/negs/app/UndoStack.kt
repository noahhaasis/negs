package dev.negs.app

/** Immutable snapshot of all user-editable state for undo/redo. */
data class EditSnapshot(
    val edit: Edit,
    val crop: CropSettings,
    val rotation: Int,
    val flip: Boolean,
    val border: BorderSettings,
)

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
    val undoSize: Int get() = past.size
    val redoSize: Int get() = future.size

    fun reset(@Suppress("UNUSED_PARAMETER") initial: EditSnapshot) {
        past.clear()
        future.clear()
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
        future.addLast(current)
        while (future.size > maxSize) future.removeFirst()
        return previous
    }

    /** Pops the most recent undone snapshot and pushes [current] to undo. */
    fun redo(current: EditSnapshot): EditSnapshot? {
        if (future.isEmpty()) return null
        val next = future.removeLast()
        past.addLast(current)
        while (past.size > maxSize) past.removeFirst()
        return next
    }
}
