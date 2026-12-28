package dev.negs.app.ui

import androidx.compose.foundation.Image
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.negs.app.R
import dev.negs.app.tr

/** About & credits dialog, condensed from web/credits.html. */
@Composable
fun AboutDialog(onDismiss: () -> Unit) {
    val context = LocalContext.current
    val version = remember(context) {
        runCatching {
            context.packageManager.getPackageInfo(context.packageName, 0).versionName
        }.getOrNull().orEmpty()
    }

    AlertDialog(
        onDismissRequest = onDismiss,
        title = {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Image(
                    painter = painterResource(R.mipmap.ic_launcher),
                    contentDescription = null,
                    modifier = Modifier.size(34.dp).clip(RoundedCornerShape(9.dp)),
                )
                Spacer(Modifier.width(10.dp))
                Text(
                    "Negs",
                    style = NegsType.wordmark.copy(
                        color = Color(0xFFFFF6EA),
                        shadow = androidx.compose.ui.graphics.Shadow(
                            color = Palette.halation.copy(alpha = 0.55f),
                            offset = androidx.compose.ui.geometry.Offset.Zero,
                            blurRadius = 14f,
                        ),
                    ),
                )
                if (version.isNotEmpty()) {
                    Spacer(Modifier.width(8.dp))
                    Text("v$version", color = Palette.faint, fontSize = 13.sp, modifier = Modifier.padding(top = 4.dp))
                }
            }
        },
        text = {
            Column(
                Modifier.verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                CreditBody(
                    tr("Free software by Noah Haasis, distributed under GPL-3.0. Based on spektrafilm by Andrea Volpato and spektrafilm-rs by turbasvin."),
                )
                HorizontalDivider(color = Palette.line)
                CreditHeading(tr("Film & paper profiles"))
                CreditBody(
                    tr("spektrafilm profiles and spectral tables by Andrea Volpato (CC BY-SA 4.0). Additional profiles adapted from Fotufilm by MUAStudio Inc. (CC BY-SA 4.0) and prepared for Negs from manufacturers’ datasheets (CC BY-SA 4.0)."),
                )
                CreditHeading(tr("Spectral tables & RAW"))
                CreditBody(
                    tr("Default spectral upsampling by Johannes Hanatos (vkdt); Mallett 2019 by Ian Mallett and Cem Yuksel. RAW decoding via rawler (LGPL-2.1)."),
                )
                CreditBody(
                    tr("Lens corrections for cameras that record none come from the Lensfun database by its contributors (CC BY-SA 3.0)."),
                )
                CreditHeading(tr("Borders & fonts"))
                CreditBody(
                    tr("35mm strips from Dmitry Makeev’s Konica VX 10 scan (CC BY-SA 4.0). Edge print in Barlow Condensed, editorial headings in Newsreader, and wordmark in Instrument Serif (SIL OFL 1.1)."),
                )
                HorizontalDivider(color = Palette.line)
                CreditBody(
                    tr("All photo processing happens locally on your device."),
                    color = Palette.faint,
                )
            }
        },
        confirmButton = {
            TextButton(onClick = onDismiss) { Text(tr("Close"), color = Palette.accent) }
        },
        containerColor = Palette.panel,
    )
}

@Composable
private fun CreditHeading(text: String) {
    Text(text, color = Palette.fg, fontSize = 13.sp, fontWeight = FontWeight.SemiBold)
}

@Composable
private fun CreditBody(text: String, color: Color = Palette.muted) {
    Text(text, color = color, fontSize = 12.sp, lineHeight = 18.sp)
}
