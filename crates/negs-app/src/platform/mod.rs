//! Small OS helpers shared by `negs-app` across Windows, macOS, and Linux.

use std::path::PathBuf;
use std::time::SystemTime;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use self::windows::*;
#[cfg(windows)]
pub(crate) use self::windows::move_no_replace as rename_exclusive;

#[cfg(not(windows))]
mod unix;
#[cfg(not(windows))]
pub use self::unix::*;

/// Display profile › Automatic on X11 (`display_profile`).
#[cfg(target_os = "linux")]
pub mod x11_icc;

/// Error returned by [`move_no_replace`].
#[derive(Debug)]
pub enum MoveError {
    Exists,
    InUse,
    /// It would have to be copied there.
    OtherVolume,
    Other(String),
}

impl std::fmt::Display for MoveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Exists => f.write_str("file already exists"),
            Self::InUse => f.write_str("file is in use"),
            Self::OtherVolume => f.write_str("it is on another drive"),
            Self::Other(msg) => f.write_str(msg),
        }
    }
}

impl std::error::Error for MoveError {}

/// Aliases matching the original Windows naming so callers need minimal churn.
pub fn qpc() -> i64 {
    monotonic_ticks()
}

pub fn qpc_frequency() -> i64 {
    ticks_per_second()
}

pub fn qpc_ms(from: i64, to: i64) -> f64 {
    ticks_ms(from, to)
}

/// `NEGS_PROFILE_DIR`, or in test builds (this crate's, and the app's through
/// `scratch-profile`) a scratch folder, so no test can ever write the user's
/// real profile.
pub(crate) fn profile_override() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("NEGS_PROFILE_DIR") {
        return Some(PathBuf::from(dir));
    }
    if cfg!(any(test, feature = "scratch-profile")) {
        return Some(std::env::temp_dir().join(format!("negs-test-profile-{}", std::process::id())));
    }
    None
}

/// ISO 8601 UTC, as the Windows event log's XPath compares `SystemTime`.
pub fn iso_utc(time: SystemTime) -> String {
    let secs = time.duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Civil from days (Howard Hinnant).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.000Z", rem / 3600, rem / 60 % 60, rem % 60)
}

/// Normalizes UTF-16 code units of a Windows path for Shell APIs
/// (`ILCreateFromPathW`, `ShellExecuteW`): converts `/` to `\` and strips
/// verbatim `\\?\` drive and `\\?\UNC\` prefixes that Explorer / Shell32 reject.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn clean_windows_shell_wide(units: &[u16]) -> Vec<u16> {
    const SLASH: u16 = b'/' as u16;
    const BACK: u16 = b'\\' as u16;
    const Q: u16 = b'?' as u16;
    const COLON: u16 = b':' as u16;
    let eq_ascii = |u: u16, ch: u8| u8::try_from(u).is_ok_and(|b| b.eq_ignore_ascii_case(&ch));

    let mut out: Vec<u16> = units
        .iter()
        .take_while(|&&c| c != 0)
        .map(|&c| if c == SLASH { BACK } else { c })
        .collect();

    if out.starts_with(&[BACK, BACK, Q, BACK]) {
        let rest = &out[4..];
        let is_unc = rest.len() >= 4
            && eq_ascii(rest[0], b'U')
            && eq_ascii(rest[1], b'N')
            && eq_ascii(rest[2], b'C')
            && rest[3] == BACK;
        let is_drive = rest.len() >= 3
            && u8::try_from(rest[0]).is_ok_and(|b| b.is_ascii_alphabetic())
            && rest[1] == COLON
            && rest[2] == BACK;
        if is_unc {
            let mut unc = Vec::with_capacity(rest.len() - 2);
            unc.extend_from_slice(&[BACK, BACK]);
            unc.extend_from_slice(&rest[4..]);
            out = unc;
        } else if is_drive {
            out = rest.to_vec();
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn clean(s: &str) -> String {
        let units: Vec<u16> = s.encode_utf16().collect();
        String::from_utf16_lossy(&clean_windows_shell_wide(&units))
    }

    #[test]
    fn windows_shell_path_cleaning() {
        assert_eq!(clean(r"C:\Users\John Doe\Pictures\IMG_0001.JPG"), r"C:\Users\John Doe\Pictures\IMG_0001.JPG");
        assert_eq!(clean(r"C:\Photos\Rome, 2024\IMG (1) & 2.JPG"), r"C:\Photos\Rome, 2024\IMG (1) & 2.JPG");
        assert_eq!(clean("C:/Users/John Doe/Pictures/IMG_0001.JPG"), r"C:\Users\John Doe\Pictures\IMG_0001.JPG");
        assert_eq!(clean(r"\\?\C:\Users\John Doe\Pictures\IMG_0001.JPG"), r"C:\Users\John Doe\Pictures\IMG_0001.JPG");
        assert_eq!(clean(r"\\?\c:/Users/John Doe/IMG_0001.JPG"), r"c:\Users\John Doe\IMG_0001.JPG");
        assert_eq!(clean(r"\\?\UNC\nas\Film Scans\roll 1\01.dng"), r"\\nas\Film Scans\roll 1\01.dng");
        assert_eq!(clean(r"\\?\unc\nas\photos\01.dng"), r"\\nas\photos\01.dng");
        assert_eq!(clean(r"\\nas\Film Scans\01.dng"), r"\\nas\Film Scans\01.dng");
        assert_eq!(clean(r"\\?\Volume{1234}\foo.jpg"), r"\\?\Volume{1234}\foo.jpg");
        assert_eq!(clean(""), "");
    }

    #[test]
    fn iso_dates() {
        assert_eq!(iso_utc(SystemTime::UNIX_EPOCH), "1970-01-01T00:00:00.000Z");
        assert_eq!(iso_utc(SystemTime::UNIX_EPOCH + Duration::from_secs(1_792_713_600 + 3661)), "2026-10-23T01:01:01.000Z");
    }

    #[test]
    fn no_reset_in_the_future() {
        assert!(!display_reset_since(SystemTime::now() + Duration::from_secs(3600)));
    }

    #[test]
    fn local_and_missing_files_are_not_cloud_placeholders() {
        let dir = std::env::temp_dir().join(format!("negs-cloud-check-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let local = dir.join("local.dng");
        std::fs::write(&local, b"hello").unwrap();
        assert!(!is_cloud_placeholder(&local));
        assert!(!is_cloud_placeholder(&dir.join("missing.dng")));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
