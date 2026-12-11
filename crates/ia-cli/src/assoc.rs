//! Double-click `.ia` execution (`ia --launch <file.ia>` / `ia <file.ia>`) and
//! OS file-association installer (`ia install-assoc` / `ia uninstall-assoc`) for
//! Windows (HKCU Registry), Linux (XDG MIME + `.desktop`), and macOS (`IA Runner.app`).

use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Open a URL in the user's default web browser (best-effort, cross-platform).
pub fn open_browser(url: &str) {
    #[cfg(windows)]
    {
        let _ = Command::new("cmd").args(["/C", "start", "", url]).spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = Command::new("open").arg(url).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = Command::new("xdg-open").arg(url).spawn();
    }
}

/// Pause the console window after double-click execution so output stays visible.
/// Skips pausing when stdin is not an interactive terminal or `IA_NO_PAUSE` is set.
pub fn pause_before_exit(exit_ok: bool) {
    if std::env::var_os("IA_NO_PAUSE").is_some() || !io::stdin().is_terminal() {
        return;
    }
    let status = if exit_ok { "0 (ok)" } else { "1 (error)" };
    print!("\n[IA finished with exit code {status} — press Enter to close]");
    let _ = io::stdout().flush();
    let mut line = String::new();
    let _ = io::stdin().read_line(&mut line);
}

/// Detect whether a compiled IA program is an MVU web application (`init`/`update`/`view -> Html`).
pub fn is_mvu_web_app(checked: &ia_typeck::CheckedProgram) -> bool {
    let (Some(init), Some(update), Some(view)) = (
        checked.functions.get("init"),
        checked.functions.get("update"),
        checked.functions.get("view"),
    ) else {
        return false;
    };
    init.params.is_empty()
        && update.params.len() == 2
        && view.params.len() == 1
        && view.ret == ia_typeck::Ty::Html
}

fn current_ia_exe() -> Result<PathBuf, String> {
    std::env::current_exe().map_err(|e| format!("cannot locate current `ia` binary: {e}"))
}

/// Register `.ia` double-click file association for the current user (no admin/sudo needed!).
pub fn install_file_association() -> Result<String, String> {
    let exe = current_ia_exe()?;
    install_file_association_for_exe(&exe)
}

pub fn install_file_association_for_exe(exe: &Path) -> Result<String, String> {
    let exe_str = exe.display().to_string();

    #[cfg(windows)]
    {
        let reg_add = |key: &str, value_name: Option<&str>, data: &str| -> Result<(), String> {
            let mut cmd = Command::new("reg");
            cmd.args(["add", key]);
            match value_name {
                Some(n) => {
                    cmd.args(["/v", n]);
                }
                None => {
                    cmd.arg("/ve");
                }
            }
            cmd.args(["/t", "REG_SZ", "/d", data, "/f"]);
            let out = cmd
                .output()
                .map_err(|e| format!("failed to run `reg.exe`: {e}"))?;
            if !out.status.success() {
                return Err(format!(
                    "reg add `{key}` failed: {}",
                    String::from_utf8_lossy(&out.stderr)
                ));
            }
            Ok(())
        };

        reg_add(r"HKCU\Software\Classes\.ia", None, "IA.SourceFile")?;
        reg_add(r"HKCU\Software\Classes\.ia", Some("PerceivedType"), "text")?;
        reg_add(r"HKCU\Software\Classes\.ia", Some("Content Type"), "text/x-ia")?;
        reg_add(r"HKCU\Software\Classes\IA.SourceFile", None, "IA Program (.ia)")?;
        reg_add(
            r"HKCU\Software\Classes\IA.SourceFile\DefaultIcon",
            None,
            &format!("\"{exe_str}\",0"),
        )?;
        reg_add(
            r"HKCU\Software\Classes\IA.SourceFile\shell\open",
            None,
            "Run IA Program",
        )?;
        reg_add(
            r"HKCU\Software\Classes\IA.SourceFile\shell\open\command",
            None,
            &format!("\"{exe_str}\" --launch \"%1\" %*"),
        )?;
        reg_add(
            r"HKCU\Software\Classes\IA.SourceFile\shell\IATest",
            None,
            "Run IA Tests (WASM + Native)",
        )?;
        reg_add(
            r"HKCU\Software\Classes\IA.SourceFile\shell\IATest\command",
            None,
            &format!("cmd /K \"\"{exe_str}\" test \"%1\"\""),
        )?;
        reg_add(
            r"HKCU\Software\Classes\IA.SourceFile\shell\IABuildNative",
            None,
            "Build Native Executable (.exe)",
        )?;
        reg_add(
            r"HKCU\Software\Classes\IA.SourceFile\shell\IABuildNative\command",
            None,
            &format!("cmd /K \"\"{exe_str}\" build --target native \"%1\"\""),
        )?;

        // Notify Windows Explorer of association change (best effort)
        let _ = Command::new("ie4uinit.exe").arg("-show").output();

        Ok(format!(
            "Registered Windows `.ia` double-click association (HKCU) -> \"{exe_str}\" --launch \"%1\"\nDouble-clicking any `.ia` file will now run it directly (and auto-open browser for MVU web apps)."
        ))
    }

    #[cfg(target_os = "macos")]
    {
        let home = std::env::var("HOME").map_err(|_| "HOME not set".to_string())?;
        let apps_root = PathBuf::from(&home).join("Applications");
        std::fs::create_dir_all(&apps_root).map_err(|e| e.to_string())?;
        let app_dir = apps_root.join("IA Runner.app");
        let _ = std::fs::remove_dir_all(&app_dir);

        // Compile a real macOS AppleScript droplet via `osacompile` so Finder double-click
        // `odoc` AppleEvents deliver the clicked `.ia` file path safely (plain shell scripts
        // do not receive Finder document-open events via `$@`).
        let exe_escaped = exe_str.replace('\\', "\\\\").replace('"', "\\\"");
        let applescript = format!(
            "on open theFiles\n\
             \trepeat with f in theFiles\n\
             \t\tset p to quoted form of POSIX path of f\n\
             \t\tset cmd to \"'{exe_escaped}' --launch \" & p\n\
             \t\ttell application \"Terminal\"\n\
             \t\t\tactivate\n\
             \t\t\tdo script cmd\n\
             \t\tend tell\n\
             \tend repeat\n\
             end open\n"
        );
        let tmp_scpt = std::env::temp_dir().join(format!("ia_runner_{}.applescript", std::process::id()));
        let compiled_droplet = std::fs::write(&tmp_scpt, &applescript).is_ok()
            && Command::new("osacompile")
                .args(["-o"])
                .arg(&app_dir)
                .arg(&tmp_scpt)
                .status()
                .is_ok_and(|s| s.success());
        let _ = std::fs::remove_file(&tmp_scpt);

        if compiled_droplet {
            // Register `.ia` document extension inside the compiled droplet's Info.plist
            let plist_path = app_dir.join("Contents").join("Info.plist");
            if let Ok(existing) = std::fs::read_to_string(&plist_path)
                && !existing.contains("CFBundleDocumentTypes")
                && let Some(idx) = existing.rfind("</dict>")
            {
                let doc_types = "\t<key>CFBundleIdentifier</key><string>org.ia-lang.runner</string>\n\
                    \t<key>CFBundleDocumentTypes</key>\n\
                    \t<array><dict>\n\
                    \t\t<key>CFBundleTypeExtensions</key><array><string>ia</string></array>\n\
                    \t\t<key>CFBundleTypeName</key><string>IA Source Program</string>\n\
                    \t\t<key>CFBundleTypeRole</key><string>Editor</string>\n\
                    \t</dict></array>\n";
                let mut updated = String::with_capacity(existing.len() + doc_types.len());
                updated.push_str(&existing[..idx]);
                updated.push_str(doc_types);
                updated.push_str(&existing[idx..]);
                let _ = std::fs::write(&plist_path, updated);
            }
        } else {
            let macos_dir = app_dir.join("Contents").join("MacOS");
            std::fs::create_dir_all(&macos_dir).map_err(|e| e.to_string())?;
            let plist = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleName</key><string>IA Runner</string>
  <key>CFBundleIdentifier</key><string>org.ia-lang.runner</string>
  <key>CFBundleVersion</key><string>0.4.0</string>
  <key>CFBundleExecutable</key><string>ia-runner</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleDocumentTypes</key>
  <array><dict>
    <key>CFBundleTypeExtensions</key><array><string>ia</string></array>
    <key>CFBundleTypeName</key><string>IA Source Program</string>
    <key>CFBundleTypeRole</key><string>Editor</string>
  </dict></array>
</dict></plist>
"#;
            std::fs::write(app_dir.join("Contents").join("Info.plist"), plist)
                .map_err(|e| e.to_string())?;
            let script = format!(
                "#!/bin/sh\nfor f in \"$@\"; do\n  osascript -e 'on run argv' -e 'tell application \"Terminal\" to do script (item 1 of argv)' -e 'end run' -- \"'{exe_str}' --launch '$f'\"\ndone\n"
            );
            let script_path = macos_dir.join("ia-runner");
            std::fs::write(&script_path, script).map_err(|e| e.to_string())?;
            let _ = Command::new("chmod").args(["+x"]).arg(&script_path).status();
        }
        let _ = Command::new("/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister")
            .args(["-f"])
            .arg(&app_dir)
            .status();
        Ok(format!(
            "Installed macOS `.ia` runner bundle at `{}`",
            app_dir.display()
        ))
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let home = std::env::var("HOME").map_err(|_| "HOME not set".to_string())?;
        let mime_dir = PathBuf::from(&home).join(".local/share/mime/packages");
        let apps_dir = PathBuf::from(&home).join(".local/share/applications");
        std::fs::create_dir_all(&mime_dir).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(&apps_dir).map_err(|e| e.to_string())?;

        let mime_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<mime-info xmlns="http://www.freedesktop.org/standards/shared-mime-info">
  <mime-type type="text/x-ia">
    <comment>IA Source Program</comment>
    <glob pattern="*.ia"/>
  </mime-type>
</mime-info>
"#;
        std::fs::write(mime_dir.join("ia-lang.xml"), mime_xml).map_err(|e| e.to_string())?;

        let desktop = format!(
            "[Desktop Entry]\nType=Application\nName=IA Runner\nComment=Run IA (.ia) programs on double-click\nExec=\"{exe_str}\" --launch %f\nTerminal=true\nMimeType=text/x-ia;\nCategories=Development;\n"
        );
        std::fs::write(apps_dir.join("ia-runner.desktop"), desktop).map_err(|e| e.to_string())?;

        let _ = Command::new("update-mime-database")
            .arg(PathBuf::from(&home).join(".local/share/mime"))
            .status();
        let _ = Command::new("update-desktop-database").arg(&apps_dir).status();
        let _ = Command::new("xdg-mime")
            .args(["default", "ia-runner.desktop", "text/x-ia"])
            .status();

        Ok(format!(
            "Registered Linux XDG `.ia` double-click association (`~/.local/share/applications/ia-runner.desktop` -> \"{exe_str}\" --launch %f)"
        ))
    }
}

/// Permanently install `ia` (and adjacent `ia_rt_native` staticlib when available)
/// into `%LOCALAPPDATA%\ia\bin` (Windows) or `~/.local/bin` (Unix), update user `PATH`,
/// and register `.ia` double-click file association against the installed binary.
pub fn self_install() -> Result<String, String> {
    let src_exe = current_ia_exe()?;

    #[cfg(windows)]
    let bin_dir = {
        let local_app = std::env::var("LOCALAPPDATA")
            .map_err(|_| "LOCALAPPDATA environment variable not set".to_string())?;
        PathBuf::from(local_app).join("ia").join("bin")
    };
    #[cfg(not(windows))]
    let bin_dir = {
        let home = std::env::var("HOME")
            .map_err(|_| "HOME environment variable not set".to_string())?;
        PathBuf::from(home).join(".local").join("bin")
    };

    std::fs::create_dir_all(&bin_dir)
        .map_err(|e| format!("failed to create `{}`: {e}", bin_dir.display()))?;

    let exe_name = if cfg!(windows) { "ia.exe" } else { "ia" };
    let dest_exe = bin_dir.join(exe_name);
    let same_exe = std::fs::canonicalize(&src_exe).ok() == std::fs::canonicalize(&dest_exe).ok();
    if !same_exe {
        std::fs::copy(&src_exe, &dest_exe)
            .map_err(|e| format!("failed to copy `{}` to `{}`: {e}", src_exe.display(), dest_exe.display()))?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = std::fs::metadata(&dest_exe) {
            let mut perms = meta.permissions();
            perms.set_mode(0o755);
            let _ = std::fs::set_permissions(&dest_exe, perms);
        }
    }

    let mut installed_rt = false;
    if let Some(rt_src) = ia_codegen_cranelift::find_ia_rt_native_lib()
        && let Some(rt_name) = rt_src.file_name()
    {
        let rt_dest = bin_dir.join(rt_name);
        let same_rt = std::fs::canonicalize(&rt_src).ok() == std::fs::canonicalize(&rt_dest).ok();
        if !same_rt {
            let _ = std::fs::copy(&rt_src, &rt_dest);
        }
        installed_rt = rt_dest.is_file();
    }

    #[cfg(windows)]
    {
        let bin_str = bin_dir.display().to_string();
        let ps = format!(
            "$cur = [Environment]::GetEnvironmentVariable('Path', 'User'); \
             $parts = @(); if ($cur) {{ $parts = $cur -split ';' | Where-Object {{ $_ -ne '' }} }}; \
             if (-not ($parts | Where-Object {{ $_.TrimEnd('\\') -ieq '{}' }})) {{ \
               $newPath = (@($parts) + '{}') -join ';'; \
               [Environment]::SetEnvironmentVariable('Path', $newPath, 'User') \
             }}",
            bin_str.trim_end_matches('\\').replace('\'', "''"),
            bin_str.replace('\'', "''")
        );
        let _ = Command::new("powershell")
            .args(["-NoProfile", "-Command", &ps])
            .output();
    }

    let assoc_msg = install_file_association_for_exe(&dest_exe)?;
    let rt_note = if installed_rt {
        " + native staticlib"
    } else {
        ""
    };
    Ok(format!(
        "Installed `ia`{rt_note} to `{}`\n{assoc_msg}",
        dest_exe.display()
    ))
}

/// Remove `.ia` double-click file association for the current user.
pub fn uninstall_file_association() -> Result<String, String> {
    #[cfg(windows)]
    {
        let _ = Command::new("reg")
            .args(["delete", r"HKCU\Software\Classes\.ia", "/f"])
            .output();
        let _ = Command::new("reg")
            .args(["delete", r"HKCU\Software\Classes\IA.SourceFile", "/f"])
            .output();
        let _ = Command::new("ie4uinit.exe").arg("-show").output();
        Ok("Removed Windows `.ia` file association (HKCU).".to_string())
    }
    #[cfg(target_os = "macos")]
    {
        let home = std::env::var("HOME").map_err(|_| "HOME not set".to_string())?;
        let app_dir = PathBuf::from(&home).join("Applications").join("IA Runner.app");
        let _ = std::fs::remove_dir_all(&app_dir);
        Ok(format!("Removed `{}`.", app_dir.display()))
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let home = std::env::var("HOME").map_err(|_| "HOME not set".to_string())?;
        let _ = std::fs::remove_file(PathBuf::from(&home).join(".local/share/mime/packages/ia-lang.xml"));
        let _ = std::fs::remove_file(PathBuf::from(&home).join(".local/share/applications/ia-runner.desktop"));
        Ok("Removed Linux XDG `.ia` file association.".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_mvu_vs_cli_programs() {
        let mvu = r#"
@hot_reload
pub struct State { n: i64 }
pub fn init() -> State [pure] { State { n: 0 } }
pub fn update(s: State, ev: str) -> State [pure] { s }
pub fn view(s: State) -> Html [pure] { text("ok") }
"#;
        let parsed_mvu = ia_parser::parse(mvu, "mvu.ia");
        let checked_mvu = ia_typeck::check(&parsed_mvu.program, mvu, "mvu.ia");
        assert!(is_mvu_web_app(&checked_mvu));

        let cli = "pub fn main() [io] { println(42) }\n";
        let parsed_cli = ia_parser::parse(cli, "cli.ia");
        let checked_cli = ia_typeck::check(&parsed_cli.program, cli, "cli.ia");
        assert!(!is_mvu_web_app(&checked_cli));
    }
}
