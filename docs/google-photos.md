# Google Photos Integration (Desktop + Android)

## API reality (March 31, 2025 deprecation)

Google removed the legacy broad **`photoslibrary.readonly`** scope on March 31, 2025. Third-party
apps can no longer silently list or sync a user's entire Google Photos library in the background
(those calls now return `403 PERMISSION_DENIED`).

Negs supports both **official, sanctioned Google Photos workflows** with zero hardcoded OAuth
client secrets:

1. **Android built-in Cloud Photo Picker (zero setup, recommended):**
   Android's native `PickMultipleVisualMedia` / `PickVisualMedia` surfaces Google Photos directly
   when enabled as the device's cloud media provider. Users select photos/albums and Negs copies
   the selected image into app storage and opens it in the editor.
2. **Google Photos Picker API v1 (`photospicker.googleapis.com/v1`):**
   Scope: `https://www.googleapis.com/auth/photospicker.mediaitems.readonly`
   - `POST /v1/sessions` creates an interactive picking session.
   - Launches `pickerUri` (`/autoclose`) so the user picks photos/albums in Google's UI.
   - Polls `GET /v1/sessions/{id}` until `mediaItemsSet == true`.
   - Lists selected items via `GET /v1/mediaItems?sessionId=...` (videos filtered out).
   - Downloads original un-recompressed bytes (`baseUrl + "=d"`) into app storage
     (`filesDir/google_photos/`) with `.part` atomic rename and a 512 MiB per-file safety limit,
     opens the first downloaded image in the editor, then deletes the session
     (`DELETE /v1/sessions/{id}`).

## Implementation map

- **Android:** `android/app/src/main/java/dev/negs/app/GooglePhotos.kt` and
  `android/app/src/main/java/dev/negs/app/ui/GooglePhotosDialog.kt` (no extra Gradle dependencies;
  tokens stay in memory only and are never written to prefs or logs).
- **Desktop:** `crates/negs-app/src/google_photos.rs` (pure-Rust protocol types, strict JSON
  parsers, URL builders, filename sanitization, and unit tests; zero new crates or `unsafe`).

## Privacy & security notes

- No OAuth client ID, secret, or token is embedded in this repository.
- All downloaded photos stay on the user's device inside app storage.
