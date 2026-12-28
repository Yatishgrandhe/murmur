//! Finding and talking to the official `claude` (Claude Pro/Max plan) and `codex`
//! (ChatGPT Plus/Pro plan) command-line tools. Murmur never sees the user's login:
//! it simply runs the CLI the user installed and signed in to.

use serde::Serialize;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

#[cfg(windows)]
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// GUI apps on macOS start with a bare PATH (no Homebrew, no ~/.local/bin), so build
/// one that includes the user's login-shell PATH and the usual install locations.
pub fn path_var() -> &'static OsString {
    static P: OnceLock<OsString> = OnceLock::new();
    P.get_or_init(|| {
        let mut dirs: Vec<PathBuf> = Vec::new();
        if let Some(p) = std::env::var_os("PATH") {
            dirs.extend(std::env::split_paths(&p));
        }
        #[cfg(unix)]
        {
            let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into());
            if let Ok(o) = Command::new(shell).args(["-lc", "printf %s \"$PATH\""]).stdin(Stdio::null()).output() {
                let s = String::from_utf8_lossy(&o.stdout).to_string();
                dirs.extend(std::env::split_paths(&OsString::from(s)));
            }
        }
        dirs.extend(extra_dirs());
        let mut seen = std::collections::HashSet::new();
        dirs.retain(|d| !d.as_os_str().is_empty() && seen.insert(d.clone()));
        match std::env::join_paths(&dirs) {
            Ok(p) => p,
            Err(_) => {
                // One bad entry (a quote or ';' in a Windows path) must not wipe out the whole PATH.
                dirs.retain(|d| std::env::join_paths([d]).is_ok());
                std::env::join_paths(dirs).unwrap_or_default()
            }
        }
    })
}

fn extra_dirs() -> Vec<PathBuf> {
    let home = dirs::home_dir().unwrap_or_default();
    let mut v = vec![
        home.join(".local/bin"),
        home.join(".claude/local"),
        home.join(".npm-global/bin"),
        home.join(".bun/bin"),
        home.join(".volta/bin"),
        home.join(".cargo/bin"),
    ];
    if cfg!(target_os = "macos") {
        v.push("/opt/homebrew/bin".into());
        v.push("/usr/local/bin".into());
    }
    #[cfg(windows)]
    {
        if let Some(a) = std::env::var_os("APPDATA") {
            v.push(PathBuf::from(a).join("npm"));
        }
        if let Some(u) = std::env::var_os("USERPROFILE") {
            v.push(PathBuf::from(u).join("scoop").join("shims"));
        }
        if let Some(l) = std::env::var_os("LOCALAPPDATA") {
            v.push(PathBuf::from(&l).join("Yarn").join("bin"));
            v.push(PathBuf::from(&l).join("Programs").join("claude"));
            v.push(PathBuf::from(l).join("pnpm"));
        }
        if let Some(p) = std::env::var_os("ProgramFiles") {
            v.push(PathBuf::from(p).join("nodejs"));
        }
    }
    v
}

pub fn find(name: &str) -> Option<PathBuf> {
    which::which_in(name, Some(path_var()), std::env::temp_dir()).ok().or_else(|| {
        // Cached PATH is stale if the CLI was installed while Murmur runs: re-check the install dirs.
        extra_dirs().iter().find_map(|d| which::which_in(name, Some(d), std::env::temp_dir()).ok())
    })
}

/// Like `find`, but on Windows a native `<name>.exe` wins over an npm `.cmd` shim in the same dirs.
pub fn find_prefer_exe(name: &str) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        let exe = format!("{name}.exe");
        if let Some(p) = std::env::split_paths(path_var()).map(|d| d.join(&exe)).find(|p| p.is_file()) {
            return Some(p);
        }
    }
    find(name)
}

/// Kills a CLI child. On Windows the npm `.cmd` shim runs node.exe as a grandchild that
/// `Child::kill` would leave behind, so the whole tree is killed with taskkill first.
pub fn kill_tree(child: &mut std::process::Child) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = Command::new("taskkill")
            .args(["/PID", &child.id().to_string(), "/T", "/F"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .status();
    }
    // On Unix the child leads its own process group (see `command`): kill the group, or whatever a
    // wrapper (the npm `codex` launcher runs the real program as a child) started would go on after Skip or Stop.
    // Only while the child hasn't been reaped, so a reused pid is never hit.
    #[cfg(unix)]
    if matches!(child.try_wait(), Ok(None)) {
        extern "C" {
            fn killpg(pgrp: i32, sig: i32) -> i32;
        }
        // SAFETY: plain libc call with a pid that is ours and still running
        unsafe { killpg(child.id() as i32, 9) };
    }
    let _ = child.kill();
}

/// Reads a pipe to its end on its own thread, so a child that prints more than the pipe holds can't
/// block on write until the deadline (Windows pipes hold 4 KB).
fn drain(r: Option<impl std::io::Read + Send + 'static>) -> std::sync::mpsc::Receiver<Vec<u8>> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut r) = r {
            let _ = r.read_to_end(&mut buf);
        }
        let _ = tx.send(buf);
    });
    rx
}

/// `output()` with a deadline: a hung CLI is killed (with its process tree) instead of blocking.
fn output_within(c: &mut Command, limit: Duration) -> std::io::Result<std::process::Output> {
    let mut child = c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    let (stdout, stderr) = (drain(child.stdout.take()), drain(child.stderr.take()));
    let deadline = Instant::now() + limit;
    let status = loop {
        if let Some(st) = child.try_wait()? {
            break st;
        }
        if Instant::now() >= deadline {
            kill_tree(&mut child);
            let _ = child.wait();
            return Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "Timed out checking sign-in"));
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    // a grandchild that outlives the CLI can hold the pipes open: take what has arrived
    let rest = |rx: std::sync::mpsc::Receiver<Vec<u8>>| rx.recv_timeout(Duration::from_secs(2)).unwrap_or_default();
    Ok(std::process::Output { status, stdout: rest(stdout), stderr: rest(stderr) })
}

/// Runs a CLI to completion within `limit`; Err unless it exits successfully.
pub fn run_within(c: &mut Command, limit: Duration) -> std::io::Result<std::process::Output> {
    let out = output_within(c, limit)?;
    if out.status.success() {
        Ok(out)
    } else {
        Err(std::io::Error::other(String::from_utf8_lossy(&out.stderr).trim().to_string()))
    }
}

/// A `Command` for a CLI with the augmented PATH and no console window on Windows.
pub fn command(bin: &Path) -> Command {
    let mut c = Command::new(bin);
    // An empty folder of our own: Claude Code indexes its working directory at startup, and the
    // shared temp folder can hold thousands of files.
    let dir = std::env::temp_dir().join("murmur-cli");
    let _ = std::fs::create_dir_all(&dir);
    let dir = if dir.is_dir() { dir } else { std::env::temp_dir() };
    c.env("PATH", path_var()).current_dir(dir);
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut c, 0);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(CREATE_NO_WINDOW);
    }
    c
}

#[derive(Serialize, Clone, Default)]
pub struct CliStatus {
    pub installed: bool,
    pub logged_in: bool,
    pub account: Option<String>,
    pub detail: String,
}

pub fn status(provider: &str) -> CliStatus {
    let name = match provider {
        "claude" => "claude",
        "codex" => "codex",
        _ => return CliStatus::default(),
    };
    let Some(bin) = find(name) else {
        return CliStatus { detail: "Not installed".into(), ..Default::default() };
    };
    let mut st = CliStatus { installed: true, ..Default::default() };
    let out = match provider {
        "claude" => output_within(command(&bin).args(["auth", "status"]), Duration::from_secs(6)),
        _ => output_within(command(&bin).args(["login", "status"]), Duration::from_secs(6)),
    };
    match out {
        Ok(o) => {
            let text = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
            if provider == "claude" {
                if let Ok(v) = serde_json::from_slice::<serde_json::Value>(&o.stdout) {
                    st.logged_in = v["loggedIn"].as_bool().unwrap_or(false);
                    let method = v["authMethod"].as_str().unwrap_or("");
                    st.account = v["email"].as_str().map(String::from);
                    st.detail = if !st.logged_in {
                        "Not signed in".into()
                    } else if method == "claude.ai" {
                        "Signed in with your Claude plan".into()
                    } else {
                        "Signed in (API billing)".into()
                    };
                } else {
                    st.detail = text.lines().next().unwrap_or("").to_string();
                }
            } else {
                st.logged_in = o.status.success() && !text.to_lowercase().contains("not logged in");
                st.detail = if st.logged_in {
                    if text.to_lowercase().contains("chatgpt") { "Signed in with ChatGPT".into() } else { text.lines().next().unwrap_or("Signed in").trim().to_string() }
                } else {
                    "Not signed in".into()
                };
            }
        }
        Err(e) => st.detail = e.to_string(),
    }
    st
}

/// A path as a PowerShell single-quoted string. PowerShell reads the curly single quotes (‘ ’ ‚ ‛) as
/// a plain ', so a profile folder like "O’Brien" would end the string early; each is doubled.
fn ps_quote(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('\'');
    for c in s.chars() {
        o.push(c);
        if matches!(c, '\'' | '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}') {
            o.push(c);
        }
    }
    o.push('\'');
    o
}

/// A path as a POSIX single-quoted string ("/Users/O'Brien/…" must not end the quote early).
fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Command line the user should run to install / sign in, shown in a terminal window.
pub fn setup_command(provider: &str, action: &str) -> Option<String> {
    let win = cfg!(windows);
    // PowerShell needs `&` to run a quoted path; POSIX shells take the quoted path as-is.
    let run = |bin: PathBuf, args: &str| {
        let p = bin.display().to_string();
        if win {
            format!("& {} {args}", ps_quote(&p))
        } else {
            format!("{} {args}", sh_quote(&p))
        }
    };
    Some(match (provider, action) {
        ("claude", "install") if win => "irm https://claude.ai/install.ps1 | iex".into(),
        ("claude", "install") => "curl -fsSL https://claude.ai/install.sh | bash".into(),
        ("claude", "login") => run(find("claude")?, "auth login"),
        ("codex", "install") if !win && find("brew").is_some() => "brew install codex".into(),
        ("codex", "install") => "npm install -g @openai/codex".into(),
        ("codex", "login") => run(find("codex")?, "login"),
        _ => return None,
    })
}

/// Opens a visible terminal running `cmd` (Terminal.app on macOS, PowerShell on Windows).
pub fn open_terminal(cmd: &str) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        let script = format!(
            "tell application \"Terminal\"\nactivate\ndo script \"{}\"\nend tell",
            cmd.replace('\\', "\\\\").replace('"', "\\\"")
        );
        Command::new("osascript").args(["-e", &script]).spawn().map_err(|e| e.to_string())?;
        Ok(())
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NEW_CONSOLE: u32 = 0x10;
        Command::new("powershell")
            .args(["-NoExit", "-ExecutionPolicy", "Bypass", "-Command", cmd])
            .env("PATH", path_var())
            .creation_flags(CREATE_NEW_CONSOLE)
            .spawn()
            .map_err(|e| e.to_string())?;
        Ok(())
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        for term in ["x-terminal-emulator", "gnome-terminal", "konsole", "xterm"] {
            if Command::new(term).args(["-e", "sh", "-c", &format!("{cmd}; exec $SHELL")]).spawn().is_ok() {
                return Ok(());
            }
        }
        Err(format!("Run this in a terminal: {cmd}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A wrapper that starts the real program as a child (the npm `codex` launcher does): stopping
    /// the wrapper must stop that too, or the search would carry on after Skip.
    #[cfg(unix)]
    #[test]
    fn killing_a_cli_kills_what_it_started() {
        use std::io::{BufRead, BufReader};
        let alive = |pid: &str| Command::new("kill").args(["-0", pid]).stderr(Stdio::null()).status().is_ok_and(|s| s.success());
        let mut child = command(Path::new("sh")).args(["-c", "sleep 600 & echo $!; wait"]).stdout(Stdio::piped()).spawn().unwrap();
        let mut pid = String::new();
        BufReader::new(child.stdout.take().unwrap()).read_line(&mut pid).unwrap();
        let pid = pid.trim().to_string();
        assert!(alive(&pid));
        kill_tree(&mut child);
        let _ = child.wait();
        let t = Instant::now();
        while alive(&pid) && t.elapsed() < Duration::from_secs(3) {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(!alive(&pid), "the wrapper's child is still running");
    }

    #[test]
    fn quotes_paths_for_the_shell() {
        assert_eq!(ps_quote(r"C:\Users\Jo Doe\claude.exe"), r"'C:\Users\Jo Doe\claude.exe'");
        assert_eq!(ps_quote("C:\\Users\\O'Brien\\a"), "'C:\\Users\\O''Brien\\a'");
        // PowerShell ends a string at any of the curly single quotes too
        assert_eq!(ps_quote("C:\\Users\\O\u{2019}Brien\\a"), "'C:\\Users\\O\u{2019}\u{2019}Brien\\a'");
        assert_eq!(ps_quote("\u{2018}\u{201A}\u{201B}"), "'\u{2018}\u{2018}\u{201A}\u{201A}\u{201B}\u{201B}'");
        assert_eq!(sh_quote("/Users/Jo Doe/bin/claude"), "'/Users/Jo Doe/bin/claude'");
        assert_eq!(sh_quote("/Users/O'Brien/claude"), r"'/Users/O'\''Brien/claude'");
    }

    /// 200 KB on stdout and 100 KB on stderr: more than any pipe holds, so a child whose output
    /// isn't read blocks on write and only the deadline ends it.
    #[test]
    fn a_chatty_cli_is_not_mistaken_for_a_hung_one() {
        let mut c = if cfg!(windows) {
            let mut c = Command::new("powershell");
            c.args(["-NoProfile", "-Command", "[Console]::Out.Write('x' * 200000); [Console]::Error.Write('y' * 100000)"]);
            c
        } else {
            let mut c = Command::new("sh");
            c.args(["-c", "head -c 200000 /dev/zero | tr '\\0' x; head -c 100000 /dev/zero | tr '\\0' y >&2"]);
            c
        };
        let out = output_within(&mut c, Duration::from_secs(20)).expect("finishes in time");
        assert!(out.status.success());
        // at least: Windows PowerShell may add a few bytes of its own to stderr
        assert!(out.stdout.len() >= 200_000 && out.stderr.len() >= 100_000, "{} {}", out.stdout.len(), out.stderr.len());
    }

    #[test]
    fn a_hung_cli_is_stopped_at_the_deadline() {
        let mut c = if cfg!(windows) {
            let mut c = Command::new("powershell");
            c.args(["-NoProfile", "-Command", "Start-Sleep -Seconds 60"]);
            c
        } else {
            let mut c = Command::new("sleep");
            c.arg("60");
            c
        };
        let t = Instant::now();
        let e = output_within(&mut c, Duration::from_millis(600)).unwrap_err();
        assert_eq!(e.kind(), std::io::ErrorKind::TimedOut);
        assert!(t.elapsed() < Duration::from_secs(20));
    }

    /// The runner has cmd.exe on its PATH and a console-less way to run it.
    #[cfg(windows)]
    #[test]
    fn finds_and_runs_a_windows_program() {
        let cmd = find("cmd").expect("cmd.exe is on PATH");
        assert!(cmd.to_string_lossy().to_lowercase().ends_with("cmd.exe"), "{cmd:?}");
        assert!(find_prefer_exe("cmd").is_some_and(|p| p.is_file()));
        assert!(find("murmur-no-such-program-9f3a").is_none());
        let out = run_within(command(&cmd).args(["/C", "echo", "murmur"]), Duration::from_secs(20)).unwrap();
        assert!(String::from_utf8_lossy(&out.stdout).contains("murmur"));
        // a failing CLI gives its error text back
        let e = run_within(command(&cmd).args(["/C", "echo boom 1>&2 & exit 3"]), Duration::from_secs(20)).unwrap_err();
        assert!(e.to_string().contains("boom"), "{e}");
    }

    #[cfg(windows)]
    #[test]
    fn path_has_no_empty_or_duplicate_entries_and_keeps_the_system_folder() {
        let dirs: Vec<PathBuf> = std::env::split_paths(path_var()).collect();
        assert!(dirs.iter().all(|d| !d.as_os_str().is_empty()));
        let unique: std::collections::HashSet<_> = dirs.iter().collect();
        assert_eq!(unique.len(), dirs.len());
        assert!(dirs.iter().any(|d| d.join("cmd.exe").is_file()), "System32 is on the PATH");
    }

    /// An npm `.cmd` shim runs node.exe as a grandchild; killing only the shim leaves it running.
    #[cfg(windows)]
    #[test]
    fn kill_tree_takes_the_grandchild_with_it() {
        use std::io::{BufRead, BufReader};
        // cmd.exe starts powershell.exe as its own child and waits for it; powershell prints its own pid
        // (full path: by name, cmd.exe didn't find programs on the CI machine, perhaps because its PATH is very long)
        let powershell = format!(r"{}\System32\WindowsPowerShell\v1.0\powershell.exe", std::env::var("SystemRoot").unwrap());
        let mut shim = Command::new("cmd").args(["/C", &powershell, "-NoProfile", "-Command", "[Console]::Out.WriteLine($PID); [Threading.Thread]::Sleep(120000)"]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        // kept alive to the end of the test so the shim's stdout pipe stays open
        let mut reader = BufReader::new(shim.stdout.take().unwrap());
        let mut first = String::new();
        reader.read_line(&mut first).unwrap();
        let grandchild = first.trim().to_string();
        if grandchild.parse::<u32>().is_err() {
            kill_tree(&mut shim);
            let out = shim.wait_with_output().unwrap();
            panic!("the shim didn't print its child's pid: {first:?}, {}, PATH is {} long, stderr: {}", out.status, std::env::var("PATH").map_or(0, |p| p.len()), String::from_utf8_lossy(&out.stderr));
        }
        let alive = || {
            let o = Command::new("tasklist").args(["/FI", &format!("PID eq {grandchild}"), "/NH", "/FO", "CSV"]).output().unwrap();
            String::from_utf8_lossy(&o.stdout).contains(&format!("\"{grandchild}\""))
        };
        assert!(alive(), "powershell.exe (pid {grandchild}) should be running before kill_tree");
        kill_tree(&mut shim);
        let _ = shim.wait();
        let t = Instant::now();
        let mut still = alive();
        while still && t.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(250));
            still = alive();
        }
        if still {
            let _ = Command::new("taskkill").args(["/PID", &grandchild, "/F"]).status();
        }
        assert!(!still, "powershell.exe (pid {grandchild}) outlived kill_tree");
    }
}
