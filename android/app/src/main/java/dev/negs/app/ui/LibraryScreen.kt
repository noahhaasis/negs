package dev.negs.app.ui

import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.automirrored.filled.Sort
import androidx.compose.material.icons.filled.AddPhotoAlternate
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.ContentCopy
import androidx.compose.material.icons.filled.ContentPaste
import androidx.compose.material.icons.filled.CreateNewFolder
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material.icons.filled.Flag
import androidx.compose.material.icons.filled.IosShare
import androidx.compose.material.icons.filled.Star
import androidx.compose.material.icons.filled.Tune
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.negs.app.Editor
import dev.negs.app.LibraryEntry
import dev.negs.app.LibrarySort
import dev.negs.app.PhotoFlag
import dev.negs.app.tr

/**
 * Folder Library / Grid View with responsive columns (2 phone portrait /
 * rules (2 cols phone portrait / 3 cols landscape / 4 cols tablet), outlined
 * filter chips, and independent star/flag metadata with `.negs` sidecars.
 */
@OptIn(androidx.compose.foundation.ExperimentalFoundationApi::class)
@Composable
fun LibraryScreen(
    editor: Editor,
    onImportPhotos: () -> Unit,
    onImportFolder: () -> Unit,
    onBackToEditor: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val entries = editor.visibleLibraryEntries()
    val selecting = editor.selectedLibraryKeys.isNotEmpty()
    var sortMenu by remember { mutableStateOf(false) }
    var batchDialog by remember { mutableStateOf(false) }

    Column(modifier.fillMaxSize().background(Palette.bg).statusBarsPadding().navigationBarsPadding()) {
        // Header bar
        Row(
            Modifier.fillMaxWidth().padding(horizontal = 8.dp, vertical = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            if (selecting) {
                IconButton(onClick = editor::clearLibrarySelection) {
                    Icon(Icons.Default.Close, tr("Cancel selection"), tint = Palette.fg)
                }
                Text(
                    tr("{n} selected", "n" to editor.selectedLibraryKeys.size),
                    fontSize = 15.sp, fontWeight = FontWeight.SemiBold, color = Palette.fg,
                    modifier = Modifier.weight(1f),
                )
                if (editor.copiedEdits != null) {
                    IconButton(onClick = editor::pasteEditsToSelection) {
                        Icon(Icons.Default.ContentPaste, tr("Paste edits"), tint = Palette.accent, modifier = Modifier.size(20.dp))
                    }
                }
                IconButton(onClick = editor::copyEditsFromSelection) {
                    Icon(Icons.Default.ContentCopy, tr("Copy edits"), tint = Palette.fg, modifier = Modifier.size(20.dp))
                }
                IconButton(onClick = { batchDialog = true }) {
                    Icon(Icons.Default.IosShare, tr("Batch export"), tint = Palette.accent, modifier = Modifier.size(20.dp))
                }
                IconButton(onClick = editor::deleteSelectedLibraryPhotos) {
                    Icon(Icons.Default.Delete, tr("Delete selected"), tint = Palette.danger, modifier = Modifier.size(20.dp))
                }
            } else {
                if (editor.photo != null) {
                    IconButton(onClick = onBackToEditor) {
                        Icon(Icons.AutoMirrored.Filled.ArrowBack, tr("Back to editor"), tint = Palette.fg)
                    }
                }
                Column(Modifier.weight(1f).padding(start = if (editor.photo == null) 8.dp else 0.dp)) {
                    Text(
                        tr("Library"),
                        style = NegsType.sectionTitle.copy(fontSize = 20.sp, lineHeight = 24.sp), color = Palette.fg,
                    )
                    Text(
                        tr("{n} photos", "n" to entries.size),
                        style = NegsType.edgePrint, color = Palette.faint,
                    )
                }
                IconButton(onClick = onImportFolder) {
                    Icon(Icons.Default.CreateNewFolder, tr("Add folder"), tint = Palette.fg, modifier = Modifier.size(20.dp))
                }
                IconButton(onClick = onImportPhotos) {
                    Icon(Icons.Default.AddPhotoAlternate, tr("Import photos"), tint = Palette.accent, modifier = Modifier.size(20.dp))
                }
                Box {
                    IconButton(onClick = { sortMenu = true }) {
                        Icon(Icons.AutoMirrored.Filled.Sort, tr("Sort"), tint = Palette.muted, modifier = Modifier.size(20.dp))
                    }
                    DropdownMenu(sortMenu, onDismissRequest = { sortMenu = false }) {
                        LibrarySort.entries.forEach { s ->
                            DropdownMenuItem(
                                text = {
                                    Text(
                                        tr(s.label),
                                        color = if (editor.librarySort == s) Palette.accent else Palette.fg,
                                    )
                                },
                                onClick = { editor.librarySort = s; sortMenu = false },
                            )
                        }
                    }
                }
            }
        }

        // Single-row compact outlined filter chips
        Row(
            Modifier
                .fillMaxWidth()
                .horizontalScroll(rememberScrollState())
                .padding(horizontal = 12.dp, vertical = 6.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            val f = editor.libraryFilter
            OutlinedChoiceChip(tr("All"), !f.active) { editor.libraryFilter = f.copy(minRating = 0, unratedOnly = false, picks = false, unflagged = false, rejects = false, editedOnly = false) }
            OutlinedChoiceChip(tr("Picks"), f.picks) { editor.libraryFilter = f.copy(picks = !f.picks) }
            OutlinedChoiceChip(tr("Rejects"), f.rejects) { editor.libraryFilter = f.copy(rejects = !f.rejects) }
            OutlinedChoiceChip(tr("Edited"), f.editedOnly) { editor.libraryFilter = f.copy(editedOnly = !f.editedOnly) }
            OutlinedChoiceChip(tr("1+ stars"), f.minRating == 1) { editor.libraryFilter = f.copy(minRating = if (f.minRating == 1) 0 else 1, unratedOnly = false) }
            OutlinedChoiceChip(tr("3+ stars"), f.minRating == 3) { editor.libraryFilter = f.copy(minRating = if (f.minRating == 3) 0 else 3, unratedOnly = false) }
            OutlinedChoiceChip(tr("Unrated"), f.unratedOnly) { editor.libraryFilter = f.copy(unratedOnly = !f.unratedOnly, minRating = 0) }
        }

        if (selecting) {
            Row(
                Modifier
                    .fillMaxWidth()
                    .background(Palette.panel)
                    .padding(horizontal = 12.dp, vertical = 4.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(tr("Flag:"), color = Palette.faint, fontSize = 11.sp)
                OutlinedChoiceChip(tr("Pick"), false) { editor.setSelectionFlag(PhotoFlag.Pick) }
                OutlinedChoiceChip(tr("Reject"), false) { editor.setSelectionFlag(PhotoFlag.Reject) }
                OutlinedChoiceChip(tr("Clear"), false) { editor.setSelectionFlag(PhotoFlag.None) }
                Spacer(Modifier.weight(1f))
                (1..5).forEach { stars ->
                    Icon(
                        Icons.Default.Star,
                        contentDescription = tr("Rate {n} stars", "n" to stars),
                        tint = Palette.accent,
                        modifier = Modifier.size(20.dp).clickable { editor.setSelectionRating(stars) },
                    )
                }
            }
        }

        HorizontalDivider(color = Palette.line)

        if (entries.isEmpty()) {
            Box(Modifier.fillMaxSize().padding(32.dp), contentAlignment = Alignment.Center) {
                Column(horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    Text(
                        tr(if (editor.libraryEntries.isEmpty()) "No photos in your library yet" else "No photos match this filter"),
                        color = Palette.fg, fontSize = 15.sp, fontWeight = FontWeight.Medium,
                    )
                    Text(
                        tr(if (editor.libraryEntries.isEmpty()) "Import from your phone to browse, rate and batch export." else "Clear a filter to see the rest of the folder."),
                        color = Palette.faint, fontSize = 12.sp,
                    )
                    if (editor.libraryEntries.isEmpty()) {
                        Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                            TextButton(onClick = onImportPhotos) { Text(tr("Import photos"), color = Palette.accent) }
                        }
                    }
                }
            }
        } else {
            BoxWithConstraints(Modifier.fillMaxSize()) {
                // Responsive grid: 2 phone / 3 landscape / 4 tablet.
                val cols = when {
                    maxWidth >= 900.dp -> 4
                    maxWidth >= 600.dp -> 3
                    else -> 2
                }
                LazyVerticalGrid(
                    columns = GridCells.Fixed(cols),
                    contentPadding = PaddingValues(12.dp),
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                    verticalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    items(entries, key = { it.key }) { entry ->
                        val isSelected = entry.key in editor.selectedLibraryKeys
                        val isActive = editor.photo?.file?.absolutePath == entry.key
                        LibraryTile(
                            editor = editor,
                            entry = entry,
                            selected = isSelected,
                            active = isActive,
                            selecting = selecting,
                            onClick = {
                                if (selecting) editor.toggleLibrarySelection(entry.key)
                                else editor.openLibraryPhoto(entry)
                            },
                            onLongClick = { editor.toggleLibrarySelection(entry.key) },
                        )
                    }
                }
            }
        }
    }

    if (batchDialog) {
        BatchExportDialog(
            count = editor.selectedLibraryKeys.size,
            onDismiss = { batchDialog = false },
            onStart = { naming, conflict ->
                batchDialog = false
                editor.batchExportSelected(naming, conflict)
            },
        )
    }
}

@OptIn(androidx.compose.foundation.ExperimentalFoundationApi::class)
@Composable
private fun LibraryTile(
    editor: Editor,
    entry: LibraryEntry,
    selected: Boolean,
    active: Boolean,
    selecting: Boolean,
    onClick: () -> Unit,
    onLongClick: () -> Unit,
) {
    val thumb = editor.libraryThumbnails[entry.key]
    val shape = RoundedCornerShape(8.dp)
    Box(
        Modifier
            .fillMaxWidth()
            .aspectRatio(1.1f)
            .clip(shape)
            .background(Palette.field)
            .border(
                width = if (selected || active) 1.5.dp else 0.6.dp,
                color = when {
                    selected -> Palette.accent
                    active -> Palette.fg.copy(alpha = 0.72f)
                    else -> Palette.hairline
                },
                shape = shape,
            )
            .alpha(if (entry.flag == PhotoFlag.Reject) 0.45f else 1f)
            .combinedClickable(onClick = onClick, onLongClick = onLongClick),
    ) {
        if (thumb != null) {
            Image(
                bitmap = thumb.asImageBitmap(),
                contentDescription = entry.name,
                contentScale = ContentScale.Crop,
                modifier = Modifier.fillMaxSize(),
            )
        } else {
            Text(
                entry.name.substringAfterLast('.').uppercase(),
                color = Palette.faint, fontSize = 11.sp,
                modifier = Modifier.align(Alignment.Center),
            )
        }

        // Top-left flag badge
        if (entry.flag != PhotoFlag.None) {
            Box(
                Modifier
                    .align(Alignment.TopStart)
                    .padding(6.dp)
                    .clip(CircleShape)
                    .background(Palette.bg.copy(alpha = 0.72f))
                    .padding(4.dp),
            ) {
                if (entry.flag == PhotoFlag.Pick) {
                    Icon(Icons.Default.Flag, tr("Pick"), tint = Color(0xFF62C370), modifier = Modifier.size(12.dp))
                } else {
                    Icon(Icons.Default.Close, tr("Reject"), tint = Palette.danger, modifier = Modifier.size(12.dp))
                }
            }
        }

        // Top-right edited mark or selection tick
        if (selecting) {
            Box(
                Modifier
                    .align(Alignment.TopEnd)
                    .padding(6.dp)
                    .size(20.dp)
                    .clip(CircleShape)
                    .background(if (selected) Palette.accent else Palette.bg.copy(alpha = 0.65f))
                    .border(1.5.dp, if (selected) Palette.accent else Palette.fg.copy(alpha = 0.8f), CircleShape),
                contentAlignment = Alignment.Center,
            ) {
                if (selected) Icon(Icons.Default.Check, null, tint = Palette.bg, modifier = Modifier.size(13.dp))
            }
        } else if (entry.edited) {
            Box(
                Modifier
                    .align(Alignment.TopEnd)
                    .padding(6.dp)
                    .clip(CircleShape)
                    .background(Palette.bg.copy(alpha = 0.72f))
                    .padding(4.dp),
            ) {
                Icon(Icons.Default.Tune, tr("Edited"), tint = Palette.accent, modifier = Modifier.size(12.dp))
            }
        }

        // Bottom strip: name + star rating
        Row(
            Modifier
                .align(Alignment.BottomCenter)
                .fillMaxWidth()
                .background(Palette.bg.copy(alpha = 0.68f))
                .padding(horizontal = 7.dp, vertical = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                entry.name,
                color = Palette.fg, fontSize = 10.sp, maxLines = 1, overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
            if (entry.rating > 0) {
                Spacer(Modifier.width(4.dp))
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Icon(Icons.Default.Star, null, tint = Palette.accent, modifier = Modifier.size(10.dp))
                    Text("${entry.rating}", color = Palette.accent, fontSize = 10.sp, fontWeight = FontWeight.Medium)
                }
            }
        }
    }
}
