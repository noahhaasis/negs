package dev.negs.app.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.negs.app.Editor
import dev.negs.app.tr

/**
 * Google Photos import dialog offering both sanctioned integration paths:
 * 1. Android's built-in Cloud Photo Picker (zero setup, multi-select).
 * 2. Official Google Photos Picker API v1 (`photospicker.googleapis.com`) using
 *    a user-supplied OAuth access token with `photospicker.mediaitems.readonly`.
 */
@Composable
fun GooglePhotosDialog(
    editor: Editor,
    onSystemCloudPicker: () -> Unit,
    onDismiss: () -> Unit,
) {
    val context = LocalContext.current
    var accessToken by remember { mutableStateOf("") }
    val active = editor.googlePhotosActive
    val statusText = editor.googlePhotosStatus
    AlertDialog(
        onDismissRequest = { if (!active) onDismiss() },
        containerColor = Palette.panel,
        title = { Text(tr("Google Photos"), color = Palette.fg, fontSize = 17.sp, fontWeight = FontWeight.SemiBold) },
        text = {
            Column(
                Modifier.verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                if (statusText != null) {
                    Text(
                        statusText,
                        color = if (editor.googlePhotosError) Palette.danger else Palette.accent,
                        fontSize = 12.sp,
                        lineHeight = 16.sp,
                    )
                }
                Text(
                    tr("Quick import (no setup)"),
                    color = Palette.fg, fontSize = 13.sp, fontWeight = FontWeight.Medium,
                )
                Text(
                    tr("Multi-select via Android Photo Picker."),
                    color = Palette.muted, fontSize = 12.sp, lineHeight = 16.sp,
                )
                Button(
                    onClick = { onDismiss(); onSystemCloudPicker() },
                    enabled = !active,
                    colors = ButtonDefaults.buttonColors(containerColor = Palette.accent, contentColor = Palette.bg),
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Text(tr("Pick from Google Photos"))
                }
                HorizontalDivider(color = Palette.line)
                Text(
                    tr("Photos Picker API (original quality)"),
                    color = Palette.fg, fontSize = 13.sp, fontWeight = FontWeight.Medium,
                )
                Text(
                    tr("Temporary photospicker.mediaitems.readonly token (memory only)."),
                    color = Palette.faint, fontSize = 11.sp, lineHeight = 15.sp,
                )
                OutlinedTextField(
                    value = accessToken,
                    onValueChange = { accessToken = it.trim() },
                    label = { Text(tr("OAuth access token"), fontSize = 12.sp) },
                    enabled = !active,
                    singleLine = true,
                    visualTransformation = PasswordVisualTransformation(),
                    modifier = Modifier.fillMaxWidth(),
                )
                if (active) {
                    OutlinedButton(
                        onClick = editor::cancelGooglePhotosSession,
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Text(tr("Cancel"), color = Palette.danger)
                    }
                } else {
                    OutlinedButton(
                        onClick = {
                            val token = accessToken
                            accessToken = ""
                            editor.startGooglePhotosPickerSession(context, token)
                        },
                        enabled = accessToken.length >= 20,
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Text(tr("Start Picker session"), color = Palette.fg)
                    }
                }
                Text(
                    tr("Interactive pick required (API limit since Mar 2025)."),
                    color = Palette.faint, fontSize = 11.sp, lineHeight = 15.sp,
                )
            }
        },
        confirmButton = {
            TextButton(onClick = onDismiss) { Text(tr("Close"), color = Palette.muted) }
        },
    )
}
