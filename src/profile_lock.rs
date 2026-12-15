//! Recovering from a WebView2 profile that is still in use.
//!
//! WebView2 keeps the profile folder (cookies, cache) locked while its
//! helper processes (`msedgewebview2.exe`) run. If TuneForge was killed hard
//! (Task Manager, a crash), those helpers can linger, and the next start
//! fails with `0x800700AA` ("The requested resource is in use"). main.rs
//! first retries for a few seconds; if that is not enough it asks whether
//! to close the leftover helpers and try again.
//!
//! Only helpers started for **TuneForge's own profile** are closed: WebView2
//! passes the profile to each helper as `--user-data-dir=<folder>`, so other
//! apps' WebView2 processes (Edge, Teams, widgets, ...) are never touched.

use std::path::Path;
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, RefreshKind, System, UpdateKind};

/// `HRESULT_FROM_WIN32(ERROR_BUSY)`: the profile is in use.
const PROFILE_IN_USE: u32 = 0x8007_00AA;

/// WebView2's helper program.
const HELPER_EXE: &str = "msedgewebview2.exe";

/// Whether an HRESULT means "the profile is in use".
pub fn is_profile_in_use(hresult: i32) -> bool {
    // HRESULTs are printed (and documented) as unsigned hex.
    hresult as u32 == PROFILE_IN_USE
}

/// Lower-case, `/` as `\`, no trailing separator: Windows paths compare
/// case-insensitively.
fn normalize(path: &str) -> String {
    path.trim_matches('"')
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_lowercase()
}

/// Whether a helper's command line points into `profile` (the folder
/// itself or below it; `...\webview-other` is not inside `...\webview`).
fn uses_profile(args: &[String], profile: &str) -> bool {
    args.iter().any(|arg| {
        arg.strip_prefix("--user-data-dir=").is_some_and(|dir| {
            let dir = normalize(dir);
            dir.strip_prefix(profile)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('\\'))
        })
    })
}

/// The process ids of WebView2 helpers using `profile`, from a list of
/// `(pid, program name, arguments)`. Pure, so it can be tested.
pub fn stale_helpers<I>(processes: I, profile: &Path) -> Vec<u32>
where
    I: IntoIterator<Item = (u32, String, Vec<String>)>,
{
    let profile = normalize(&profile.to_string_lossy());
    processes
        .into_iter()
        .filter(|(_, name, args)| {
            name.eq_ignore_ascii_case(HELPER_EXE) && uses_profile(args, &profile)
        })
        .map(|(pid, _, _)| pid)
        .collect()
}

/// Close the WebView2 helpers still using `profile`.
///
/// # Returns
///
/// How many were closed.
pub fn close_stale_helpers(profile: &Path) -> usize {
    let Ok(mut system) = System::new_with_specifics(RefreshKind::nothing()) else {
        return 0;
    };
    system.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing().with_cmd(UpdateKind::Always),
    );
    let listed = system.processes().iter().map(|(pid, process)| {
        let args = process
            .cmd()
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        (
            pid.as_u32(),
            process.name().to_string_lossy().into_owned(),
            args,
        )
    });
    stale_helpers(listed, profile)
        .into_iter()
        .filter(|pid| {
            system
                .process(sysinfo::Pid::from_u32(*pid))
                .is_some_and(sysinfo::Process::kill)
        })
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn helper(pid: u32, dir: &str) -> (u32, String, Vec<String>) {
        (
            pid,
            "msedgewebview2.exe".into(),
            vec!["--type=renderer".into(), format!("--user-data-dir={dir}")],
        )
    }

    #[test]
    fn recognises_the_busy_hresult() {
        assert!(is_profile_in_use(0x8007_00AA_u32 as i32));
        assert!(!is_profile_in_use(0x8007_0005_u32 as i32)); // access denied
    }

    #[test]
    fn picks_only_helpers_of_tuneforges_profile() {
        let profile = Path::new(r"C:\Users\Me\AppData\Local\tuneforge\webview");
        let processes = vec![
            helper(1, r"C:\Users\Me\AppData\Local\tuneforge\webview\EBWebView"),
            helper(
                2,
                r#""c:\users\me\appdata\local\TUNEFORGE\webview\EBWebView""#,
            ),
            helper(3, r"C:\Users\Me\AppData\Local\Microsoft\Teams\EBWebView"),
            helper(
                4,
                r"C:\Users\Me\AppData\Local\tuneforge\webview-other\EBWebView",
            ),
            (
                5,
                "notepad.exe".into(),
                vec![r"--user-data-dir=C:\Users\Me\AppData\Local\tuneforge\webview".into()],
            ),
            (
                6,
                "MSEDGEWEBVIEW2.EXE".into(),
                vec!["--user-data-dir=C:/Users/Me/AppData/Local/tuneforge/webview/x".into()],
            ),
        ];
        assert_eq!(stale_helpers(processes, profile), [1, 2, 6]);
    }

    #[test]
    fn closing_finds_nothing_for_an_unused_profile() {
        let nowhere =
            std::env::temp_dir().join(format!("tuneforge-no-profile-{}", std::process::id()));
        assert_eq!(close_stale_helpers(&nowhere), 0);
    }
}
