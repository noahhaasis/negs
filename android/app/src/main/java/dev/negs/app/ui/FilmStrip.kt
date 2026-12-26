package dev.negs.app.ui

import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Star
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.negs.app.Editor
import dev.negs.app.PhotoFlag

/** Compact horizontal film strip under the stage for quick switching across the library folder. */
@Composable
fun FilmStrip(editor: Editor, modifier: Modifier = Modifier) {
    val entries = editor.visibleLibraryEntries()
    if (entries.isEmpty()) return
    LazyRow(
        modifier
            .fillMaxWidth()
            .height(62.dp)
            .background(Palette.bg.copy(alpha = 0.92f)),
        contentPadding = PaddingValues(horizontal = 10.dp, vertical = 6.dp),
        horizontalArrangement = Arrangement.spacedBy(6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        items(entries, key = { it.key }) { entry ->
            val active = editor.photo?.file?.absolutePath == entry.key
            val thumb = editor.libraryThumbnails[entry.key]
            val shape = RoundedCornerShape(4.dp)
            Box(
                Modifier
                    .size(width = 66.dp, height = 48.dp)
                    .clip(shape)
                    .background(Palette.field)
                    .border(
                        width = if (active) 2.dp else 1.dp,
                        color = if (active) Palette.accent else Palette.line,
                        shape = shape,
                    )
                    .alpha(if (entry.flag == PhotoFlag.Reject) 0.45f else 1f)
                    .clickable { editor.openLibraryPhoto(entry) },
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
                        entry.name.take(6),
                        fontSize = 8.sp, color = Palette.faint,
                        modifier = Modifier.align(Alignment.Center),
                    )
                }
                if (entry.rating > 0) {
                    Row(
                        Modifier
                            .align(Alignment.BottomEnd)
                            .padding(2.dp)
                            .clip(RoundedCornerShape(3.dp))
                            .background(Palette.bg.copy(alpha = 0.72f))
                            .padding(horizontal = 3.dp, vertical = 1.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Icon(Icons.Default.Star, null, tint = Palette.accent, modifier = Modifier.size(8.dp))
                        Text("${entry.rating}", color = Palette.accent, fontSize = 8.sp, fontWeight = FontWeight.Medium)
                    }
                }
            }
        }
    }
}
