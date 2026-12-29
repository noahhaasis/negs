package dev.negs.app

import kotlinx.serialization.json.JsonObject
import java.io.File

/** Sort order for the Library grid and Film Strip (docs/library.md). */
enum class LibrarySort(val id: String, val label: String) {
    Name("name", "By name"),
    Newest("newest", "Newest first"),
    Oldest("oldest", "Oldest first"),
}

/** Library filter criteria (stars and flags are independent). */
data class LibraryFilter(
    val minRating: Int = 0,
    val unratedOnly: Boolean = false,
    val picks: Boolean = false,
    val unflagged: Boolean = false,
    val rejects: Boolean = false,
    val editedOnly: Boolean = false,
) {
    val active: Boolean
        get() = minRating > 0 || unratedOnly || picks || unflagged || rejects || editedOnly

    fun matches(entry: LibraryEntry): Boolean {
        if (unratedOnly && entry.rating > 0) return false
        if (minRating > 0 && entry.rating < minRating) return false
        val anyFlag = picks || unflagged || rejects
        if (anyFlag) {
            val ok = (picks && entry.flag == PhotoFlag.Pick) ||
                (unflagged && entry.flag == PhotoFlag.None) ||
                (rejects && entry.flag == PhotoFlag.Reject)
            if (!ok) return false
        }
        if (editedOnly && !entry.edited) return false
        return true
    }
}

/** Collision policy for batch export (docs/library.md). */
enum class ExportConflict(val id: String, val label: String) {
    Number("number", "Add a number"),
    Replace("replace", "Replace"),
    Skip("skip", "Skip"),
}

/** Filename pattern for batch export (docs/library.md). */
enum class BatchNaming(val id: String, val label: String, val template: String) {
    NameFilm("name_film", "Name_Film", "{name}_{film}"),
    NameOnly("name", "Name", "{name}"),
}

/** Deterministic outcome of resolving an export filename against existing outputs. */
sealed interface ExportResolution {
    data class Write(val filename: String, val replaceExisting: Boolean = false) : ExportResolution
    data object Skip : ExportResolution
    data class ConflictUnowned(val filename: String) : ExportResolution
}

/** One photograph inside the folder library. */
data class LibraryEntry(
    val file: File,
    val name: String,
    val modifiedMs: Long,
    val rating: Int = 0,
    val flag: PhotoFlag = PhotoFlag.None,
    val edited: Boolean = false,
    val film: String? = null,
    val paper: String? = null,
    val sidecarError: String? = null,
) {
    val key: String get() = file.absolutePath
}

/** Copied edits held in memory for Paste Edits across library photos. */
data class CopiedEdits(
    val edit: Edit,
    val border: BorderSettings,
    val includeDodgeBurn: Boolean = false,
    val dodgeBurn: List<DodgeBurnAdjustment> = emptyList(),
)

/** Pure sorting, filtering, naming, and folder-scanning helpers for the library. */
object Library {
    val SUPPORTED_EXTS = setOf(
        "jpg", "jpeg", "png", "tif", "tiff",
        "dng", "cr2", "cr3", "nef", "nrw", "arw", "srf", "sr2", "raf", "orf", "rw2",
        "pef", "ptx", "srw", "x3f", "iiq", "3fr", "ari", "bay", "crw", "dcr", "drf",
        "erf", "fff", "k25", "kdc", "mef", "mos", "mrw", "rwl",
    )

    fun isSupportedName(name: String): Boolean {
        if (name.startsWith(".")) return false
        val dot = name.lastIndexOf('.')
        if (dot <= 0 || dot == name.lastIndex) return false
        return name.substring(dot + 1).lowercase() in SUPPORTED_EXTS
    }

    fun isSupported(file: File): Boolean =
        file.isFile && isSupportedName(file.name)

    /** Natural sort (`IMG_2` before `IMG_10`), matching Finder / Explorer. */
    fun naturalCompare(a: String, b: String): Int {
        var ia = 0
        var ib = 0
        while (ia < a.length && ib < b.length) {
            val ca = a[ia]
            val cb = b[ib]
            if (ca.isDigit() && cb.isDigit()) {
                var ea = ia
                var eb = ib
                while (ea < a.length && a[ea].isDigit()) ea++
                while (eb < b.length && b[eb].isDigit()) eb++
                val na = a.substring(ia, ea).trimStart('0').ifEmpty { "0" }
                val nb = b.substring(ib, eb).trimStart('0').ifEmpty { "0" }
                if (na.length != nb.length) return na.length.compareTo(nb.length)
                val cmp = na.compareTo(nb)
                if (cmp != 0) return cmp
                ia = ea
                ib = eb
            } else {
                val cmp = ca.lowercaseChar().compareTo(cb.lowercaseChar())
                if (cmp != 0) return cmp
                ia++
                ib++
            }
        }
        return a.length.compareTo(b.length)
    }

    fun sortAndFilter(
        entries: List<LibraryEntry>,
        sort: LibrarySort,
        filter: LibraryFilter,
    ): List<LibraryEntry> {
        val filtered = if (filter.active) entries.filter(filter::matches) else entries
        return when (sort) {
            LibrarySort.Name -> filtered.sortedWith { a, b -> naturalCompare(a.name, b.name) }
            LibrarySort.Newest -> filtered.sortedWith { a, b ->
                val c = b.modifiedMs.compareTo(a.modifiedMs)
                if (c != 0) c else naturalCompare(a.name, b.name)
            }
            LibrarySort.Oldest -> filtered.sortedWith { a, b ->
                val c = a.modifiedMs.compareTo(b.modifiedMs)
                if (c != 0) c else naturalCompare(a.name, b.name)
            }
        }
    }

    /** Scan a POSIX folder for supported photos and load any `.negs` sidecar state. */
    fun scan(folder: File): List<LibraryEntry> {
        if (!folder.isDirectory) return emptyList()
        val files = folder.listFiles()?.filter(::isSupported).orEmpty()
        return files.map { f ->
            var rating = 0
            var flag = PhotoFlag.None
            var edited = false
            var film: String? = null
            var paper: String? = null
            var err: String? = null
            try {
                val sidecar = Sidecar.read(f)
                if (sidecar != null) {
                    val v = sidecar.primary
                    rating = v.rating
                    flag = v.flag
                    val ed = v.edits
                    if (ed != null) {
                        edited = true
                        film = ed["film"].text()
                        paper = ed["paper"].text()
                    }
                }
            } catch (e: Exception) {
                err = e.message ?: "Unreadable sidecar"
            }
            LibraryEntry(f, f.name, f.lastModified(), rating, flag, edited, film, paper, err)
        }.sortedWith { a, b -> naturalCompare(a.name, b.name) }
    }

    /** Format a batch export base name from template `{name}` and `{film}`. */
    fun formatBatchName(
        photoName: String,
        filmId: String,
        template: String,
        ext: String,
    ): String {
        val base = photoName.substringBeforeLast('.')
        val safeFilm = filmId.replace(Regex("[^a-zA-Z0-9_-]"), "_")
        val rendered = template
            .replace("{name}", base)
            .replace("{film}", safeFilm)
            .trim()
            .ifEmpty { base }
        return "$rendered.$ext"
    }

    /** Pick a non-colliding filename when [conflict] is [ExportConflict.Number]. */
    fun uniqueName(desired: String, existing: Set<String>): String {
        if (desired !in existing) return desired
        val dot = desired.lastIndexOf('.')
        val stem = if (dot > 0) desired.substring(0, dot) else desired
        val ext = if (dot > 0) desired.substring(dot) else ""
        var n = 2
        while ("$stem $n$ext" in existing) n++
        return "$stem $n$ext"
    }

    /** Resolve an export target name against existing MediaStore + intra-batch names. */
    fun resolveExportName(
        desired: String,
        existing: Set<String>,
        conflict: ExportConflict,
        ownedByUs: (String) -> Boolean = { true },
    ): ExportResolution = when (conflict) {
        ExportConflict.Number -> ExportResolution.Write(uniqueName(desired, existing))
        ExportConflict.Skip -> if (desired in existing) ExportResolution.Skip else ExportResolution.Write(desired)
        ExportConflict.Replace -> when {
            desired !in existing -> ExportResolution.Write(desired)
            ownedByUs(desired) -> ExportResolution.Write(desired, replaceExisting = true)
            else -> ExportResolution.ConflictUnowned(desired)
        }
    }

    /** Build an edited JSON sidecar variant with updated rating/flag preserving existing edits. */
    fun updateSidecar(
        photoFile: File,
        rating: Int? = null,
        flag: PhotoFlag? = null,
        edits: JsonObject? = null,
        clearEdits: Boolean = false,
    ): Sidecar {
        val current = runCatching { Sidecar.read(photoFile) }.getOrNull()
            ?: Sidecar(variants = listOf(SidecarVariant(id = Sidecar.newVariantId())))
        val primary = current.primary
        val updated = primary.copy(
            rating = rating?.coerceIn(0, 5) ?: primary.rating,
            flag = flag ?: primary.flag,
            edits = when {
                clearEdits -> null
                edits != null -> edits
                else -> primary.edits
            },
        )
        val rest = if (current.variants.size > 1) current.variants.drop(1) else emptyList()
        val next = current.copy(variants = listOf(updated) + rest)
        Sidecar.write(photoFile, next)
        return next
    }
}
