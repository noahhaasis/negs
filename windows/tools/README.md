# PC and Mac screenshot tooling

Helpers for driving `Negs.exe` on the PC from the Mac and taking the same views
of the Mac app. They came from the Windows parity project
([docs/windows-parity-coordinator.md](../../docs/windows-parity-coordinator.md)),
when Windows had a Win32 client (since removed); they take any `Negs.exe`.

| Script | Where it runs | What it does |
|---|---|---|
| `pc_install.sh` | Mac | Copies `pc/shot.ps1` and `pc/startup.ps1` to `C:\Users\Noah\.negs` on the PC. Run after changing them. |
| `pc_console.sh '<powershell>' [timeout]` | Mac → PC | Runs a PowerShell command in Noah's console session (a scheduled task; ssh's session 0 has no desktop), waits, prints its output. |
| `pc_shot.sh <job.json> <dir>` | Mac → PC | Launches `Negs.exe` with a scratch profile, sends keys and clicks, captures the window only, closes it, copies the PNGs to `<dir>`. Job format in `pc/shot.ps1`. |
| `pc/startup.ps1` | PC console | Startup medians, one or two builds interleaved ABBA, one warm-up each, windows closed automatically: `pc_console.sh '& C:\Users\Noah\.negs\startup.ps1 -A <exe> -B <exe> -Runs 6'`. |
| `mac_shot.sh <steps> <dir> [photo] [theme]` | Mac | The same views from an isolated copy of `dist/negs-macos-dev/Negs.app` (own bundle id, `HOME`, defaults), keys and clicks through System Events, by PID. Steps format in the script. |

The reference photographs are `C:\Users\Noah\.negs\photos\ref` on the PC and
`~/.negs/windows-parity/photos` on the Mac (the same eight D750 NEFs);
reference screenshots are in `~/.negs/windows-parity/ref/`.

Window coordinates: Windows job clicks are client pixels at 100 % scaling with a
1440×900 window; macOS steps are window points with a 1440-point-wide window.
