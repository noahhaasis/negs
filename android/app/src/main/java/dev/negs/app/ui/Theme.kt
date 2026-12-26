package dev.negs.app.ui

import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.Font
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.negs.app.R

/**
 * Negs' warm Darkroom palette — aligned with desktop `crates/negs-app/src/theme.rs`
 * (`#0c0b0a` / `#161513` / `#2b2925` / `#f2ebdd` cream paper ink) to eliminate
 * OLED haloing on italic serifs and separate Negs visually from cold-grey editors.
 */
object Palette {
    val bg = Color(0xFF0C0B0A)
    val well = Color(0xFF070605)
    val panel = Color(0xFF161513)
    val line = Color(0xFF2B2925)
    val hairline = Color(0x18F2EBDD)
    val field = Color(0xFF22201C)
    val fg = Color(0xFFF2EBDD)
    val muted = Color(0xFFBEB6A7)
    val faint = Color(0xFF918A7C)
    val accent = Color(0xFFE0A458)
    val halation = Color(0xFFFF5A36)
    val danger = Color(0xFFFF8A66)
}

/** Strict 4 dp spacing rhythm shared across mobile darkroom surfaces. */
object Space {
    val xs = 4.dp
    val sm = 8.dp
    val md = 12.dp
    val lg = 16.dp
    val xl = 24.dp
}

/** Authentic Negs type families bundled from repo fonts (all SIL OFL 1.1). */
object NegsFonts {
    val newsreader = FontFamily(
        Font(R.font.newsreader_medium, weight = FontWeight.Medium, style = FontStyle.Normal),
        Font(R.font.newsreader_italic, weight = FontWeight.Normal, style = FontStyle.Italic),
        Font(R.font.newsreader_italic_bold, weight = FontWeight.Bold, style = FontStyle.Italic),
    )
    /** Bold italic optical cut crafted to stay razor-sharp on dark OLED headers. */
    val newsreaderHeadingItalic = FontFamily(
        Font(R.font.newsreader_italic_bold, weight = FontWeight.Bold, style = FontStyle.Italic),
    )
    /** Thin literary italic reserved for the large `Negs` halation wordmark. */
    val newsreaderWordmark = FontFamily(
        Font(R.font.newsreader_italic, weight = FontWeight.Normal, style = FontStyle.Italic),
    )
    val barlowCondensed = FontFamily(
        Font(R.font.barlow_condensed_semibold, weight = FontWeight.SemiBold, style = FontStyle.Normal),
    )
}

/** Typography helpers pairing bold italic Newsreader headings with film edge-print numerals. */
object NegsType {
    val numeric = TextStyle(
        fontFamily = NegsFonts.barlowCondensed,
        fontFeatureSettings = "tnum",
        fontSize = 13.sp,
        lineHeight = 16.sp,
        letterSpacing = 0.4.sp,
    )
    val edgePrint = TextStyle(
        fontFamily = NegsFonts.barlowCondensed,
        fontWeight = FontWeight.SemiBold,
        fontSize = 10.sp,
        lineHeight = 12.sp,
        letterSpacing = 0.9.sp,
    )
    val sectionTitle = TextStyle(
        fontFamily = NegsFonts.newsreaderHeadingItalic,
        fontStyle = FontStyle.Italic,
        fontWeight = FontWeight.Bold,
        fontSize = 17.sp,
        lineHeight = 22.sp,
        letterSpacing = (-0.15).sp,
    )
    val wordmark = TextStyle(
        fontFamily = NegsFonts.newsreaderWordmark,
        fontStyle = FontStyle.Italic,
        fontSize = 26.sp,
        lineHeight = 28.sp,
        letterSpacing = (-0.25).sp,
    )
}

private val DarkroomTypography = Typography(
    titleLarge = TextStyle(fontFamily = NegsFonts.newsreaderHeadingItalic, fontStyle = FontStyle.Italic, fontSize = 22.sp, lineHeight = 27.sp, fontWeight = FontWeight.Bold, letterSpacing = (-0.2).sp),
    titleMedium = TextStyle(fontFamily = NegsFonts.newsreaderHeadingItalic, fontStyle = FontStyle.Italic, fontSize = 18.sp, lineHeight = 23.sp, fontWeight = FontWeight.Bold, letterSpacing = (-0.15).sp),
    titleSmall = TextStyle(fontSize = 13.sp, lineHeight = 18.sp, fontWeight = FontWeight.SemiBold, letterSpacing = 0.sp),
    bodyMedium = TextStyle(fontSize = 13.sp, lineHeight = 18.sp, fontWeight = FontWeight.Normal, letterSpacing = 0.sp),
    bodySmall = TextStyle(fontSize = 12.sp, lineHeight = 16.sp, fontWeight = FontWeight.Normal, letterSpacing = 0.sp),
    labelMedium = TextStyle(fontSize = 12.sp, lineHeight = 16.sp, fontWeight = FontWeight.Medium, letterSpacing = 0.1.sp),
    labelSmall = TextStyle(fontSize = 10.sp, lineHeight = 12.sp, fontWeight = FontWeight.Medium, letterSpacing = 0.15.sp),
)

@Composable
fun NegsTheme(content: @Composable () -> Unit) {
    MaterialTheme(
        colorScheme = darkColorScheme(
            primary = Palette.accent,
            onPrimary = Palette.bg,
            secondary = Palette.accent,
            background = Palette.bg,
            onBackground = Palette.fg,
            surface = Palette.panel,
            onSurface = Palette.fg,
            surfaceVariant = Palette.field,
            onSurfaceVariant = Palette.muted,
            outline = Palette.line,
            outlineVariant = Palette.line,
            error = Palette.danger,
            surfaceContainer = Palette.panel,
            surfaceContainerHigh = Palette.field,
            surfaceContainerHighest = Palette.field,
        ),
        typography = DarkroomTypography,
        content = content,
    )
}
