//! Cross-platform native distributable packager (`ia package`):
//! - macOS `.app` bundle & `.dmg` disk image (native `hdiutil` on macOS; pure-Rust ISO-9660 `.dmg` on Windows/Linux)
//! - Linux `.deb` (pure-Rust `ar` + `control.tar.gz` + `data.tar.gz`), `.tar.gz`, & `.AppImage`
//! - Windows `.zip` bundle (pure-Rust PKZip + Deflate + CRC32) with double-click installer

use flate2::write::{DeflateEncoder, GzEncoder};
use flate2::Compression;
use ia_codegen_cranelift::{compile_object_for_target, link_native_executable, NATIVE_RUNTIME_SHIM_C};
use ia_ir::IrModule;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::process::Command;

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum PackageFormat {
    MacosDmg,
    MacosApp,
    LinuxAppImage,
    LinuxDeb,
    LinuxTar,
    WindowsZip,
}

#[derive(Debug, Clone)]
pub struct PackageOptions {
    pub format: PackageFormat,
    pub app_name: String,
    pub version: String,
    pub target_triple: Option<String>,
    pub out_path: PathBuf,
    pub source_file: String,
    pub source_text: String,
    pub debug_info: bool,
}

#[derive(Debug, Clone)]
pub struct PackageArtifact {
    pub output_path: PathBuf,
    pub format_label: &'static str,
    pub cross_compiled_note: Option<String>,
}

/// Package a compiled IA `IrModule` into a platform distributable artifact.
pub fn build_package(ir: &IrModule, opts: &PackageOptions) -> Result<PackageArtifact, String> {
    let safe_name: String = opts
        .app_name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let bin_name = if safe_name.is_empty() {
        "ia-app".to_string()
    } else {
        safe_name.to_ascii_lowercase()
    };

    if let Some(parent) = opts.out_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|e| format!("cannot create output dir: {e}"))?;
    }

    match opts.format {
        PackageFormat::MacosApp => build_macos_app(ir, opts, &bin_name),
        PackageFormat::MacosDmg => build_macos_dmg(ir, opts, &bin_name),
        PackageFormat::LinuxDeb => build_linux_deb(ir, opts, &bin_name),
        PackageFormat::LinuxTar => build_linux_tar(ir, opts, &bin_name),
        PackageFormat::LinuxAppImage => build_linux_appimage(ir, opts, &bin_name),
        PackageFormat::WindowsZip => build_windows_zip(ir, opts, &bin_name),
    }
}

/// (binary bytes, cross-compiled object when not linkable here, note for the user)
type TargetPayload = (Vec<u8>, Option<Vec<u8>>, Option<String>);

fn resolve_output_base(out_path: &Path, bin_name: &str) -> PathBuf {
    if out_path.is_dir() {
        out_path.join(bin_name)
    } else {
        out_path.to_path_buf()
    }
}

fn is_host_triple(triple: &str) -> bool {
    let arch_ok = if cfg!(target_arch = "x86_64") {
        triple.starts_with("x86_64-")
    } else if cfg!(target_arch = "aarch64") {
        triple.starts_with("aarch64-") || triple.starts_with("arm64-")
    } else {
        false
    };
    let os_ok = if cfg!(target_os = "windows") {
        triple.contains("windows")
    } else if cfg!(target_os = "macos") {
        triple.contains("apple-darwin")
    } else if cfg!(target_os = "linux") {
        triple.contains("linux")
    } else {
        false
    };
    arch_ok && os_ok
}

fn debian_package_name(raw: &str) -> String {
    let mut s: String = raw
        .chars()
        .map(|c| {
            let lc = c.to_ascii_lowercase();
            if lc.is_ascii_lowercase() || lc.is_ascii_digit() || lc == '-' || lc == '+' || lc == '.' {
                lc
            } else {
                '-'
            }
        })
        .collect();
    while s.contains("--") {
        s = s.replace("--", "-");
    }
    let s = s.trim_matches(|c| c == '-' || c == '.' || c == '+').to_string();
    let mut out = if s.chars().next().is_some_and(|c| c.is_ascii_alphanumeric()) {
        s
    } else if s.is_empty() {
        "ia-app".to_string()
    } else {
        format!("ia-{s}")
    };
    if out.len() < 2 {
        out.push_str("-app");
    }
    out
}

fn debian_version(raw: &str) -> String {
    let stripped = raw.trim().trim_start_matches(['v', 'V']);
    let cleaned: String = stripped
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '+' | '~' | '-' | ':'))
        .collect();
    if cleaned.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        cleaned
    } else if cleaned.is_empty() {
        "0.1.0".to_string()
    } else {
        format!("0.{cleaned}")
    }
}

fn compile_target_payload(
    ir: &IrModule,
    opts: &PackageOptions,
    default_triple: &str,
    native_os_matches: bool,
    bin_name: &str,
) -> Result<TargetPayload, String> {
    let triple = opts
        .target_triple
        .as_deref()
        .unwrap_or(default_triple);
    let can_link_natively = match opts.target_triple.as_deref() {
        None => native_os_matches,
        Some(t) => native_os_matches && is_host_triple(t),
    };
    if can_link_natively {
        let obj = compile_object_for_target(ir, None, &opts.source_file, opts.debug_info)?;
        let tmp_bin = std::env::temp_dir().join(format!(
            "ia_pkg_{}_{}",
            std::process::id(),
            bin_name
        ));
        let linked = link_native_executable(&obj, &tmp_bin)?;
        let bin_bytes = fs::read(&linked).map_err(|e| format!("failed reading linked binary: {e}"))?;
        let _ = fs::remove_file(&linked);
        Ok((bin_bytes, None, None))
    } else {
        // Cross-compile a real Cranelift target object file for the destination architecture/OS!
        let obj = compile_object_for_target(ir, Some(triple), &opts.source_file, opts.debug_info)?;
        let launcher = if opts.format == PackageFormat::WindowsZip {
            format!(
                "@echo off\r\nREM Portable IA launcher (cross-packaged for target {triple})\r\nsetlocal\r\nset \"DIR=%~dp0\"\r\nwhere ia >nul 2>nul\r\nif %ERRORLEVEL%==0 (\r\n  ia --launch \"%DIR%{bin_name}.ia\" %*\r\n  exit /b %ERRORLEVEL%\r\n)\r\necho Install 'ia' on Windows to run {bin_name} (or link {bin_name}.obj + ia_runtime_shim.c). 1>&2\r\nexit /b 1\r\n"
            )
        } else {
            format!(
                "#!/bin/sh\n# Portable IA launcher (cross-packaged on host for target {triple})\nDIR=\"$(cd \"$(dirname \"$0\")\" && pwd)\"\nSRC=\"$DIR/../Resources/{bin_name}.ia\"\nif [ ! -f \"$SRC\" ]; then SRC=\"$DIR/../share/{bin_name}/{bin_name}.ia\"; fi\nif command -v ia >/dev/null 2>&1 && [ -f \"$SRC\" ]; then\n  exec ia --launch \"$SRC\" \"$@\"\nfi\nOBJ=\"$DIR/{bin_name}.o\"\nSHIM=\"$DIR/ia_runtime_shim.c\"\nif [ ! -f \"$OBJ\" ]; then OBJ=\"$DIR/../share/{bin_name}/{bin_name}.o\"; SHIM=\"$DIR/../share/{bin_name}/ia_runtime_shim.c\"; fi\nif [ -f \"$OBJ\" ] && [ -f \"$SHIM\" ] && command -v cc >/dev/null 2>&1; then\n  TMPBIN=\"${{TMPDIR:-/tmp}}/{bin_name}.$$.bin\"\n  trap 'rm -f \"$TMPBIN\"' EXIT\n  if cc \"$OBJ\" \"$SHIM\" -lm -lpthread -o \"$TMPBIN\"; then\n    \"$TMPBIN\" \"$@\"\n    exit $?\n  fi\nfi\necho \"Install 'ia' or 'cc' on target '{triple}' to run {bin_name}.\" >&2\nexit 1\n"
            )
        };
        let note = format!(
            "cross-compiled Cranelift `{triple}` object ({} bytes) + portable launcher (link natively on target OS for zero-dependency binary)",
            obj.len()
        );
        Ok((launcher.into_bytes(), Some(obj), Some(note)))
    }
}

fn info_plist(app_name: &str, bin_name: &str, version: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key>
    <string>{app_name}</string>
    <key>CFBundleDisplayName</key>
    <string>{app_name}</string>
    <key>CFBundleIdentifier</key>
    <string>org.ia-lang.app.{bin_name}</string>
    <key>CFBundleVersion</key>
    <string>{version}</string>
    <key>CFBundleShortVersionString</key>
    <string>{version}</string>
    <key>CFBundleExecutable</key>
    <string>{bin_name}</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>LSMinimumSystemVersion</key>
    <string>12.0</string>
    <key>NSHighResolutionCapable</key>
    <true/>
</dict>
</plist>
"#
    )
}

fn default_app_svg(app_name: &str) -> String {
    let ch = app_name.chars().next().unwrap_or('I').to_ascii_uppercase();
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 128 128"><rect width="128" height="128" rx="28" fill="#0f172a"/><text x="64" y="84" font-family="sans-serif" font-size="68" font-weight="700" text-anchor="middle" fill="#38bdf8">{ch}</text></svg>"##
    )
}

fn build_macos_app(
    ir: &IrModule,
    opts: &PackageOptions,
    bin_name: &str,
) -> Result<PackageArtifact, String> {
    let base = resolve_output_base(&opts.out_path, bin_name);
    let app_dir = if base.extension().and_then(|s| s.to_str()) == Some("app") {
        base
    } else {
        base.with_extension("app")
    };
    let contents = app_dir.join("Contents");
    let macos_dir = contents.join("MacOS");
    let res_dir = contents.join("Resources");
    fs::create_dir_all(&macos_dir).map_err(|e| e.to_string())?;
    fs::create_dir_all(&res_dir).map_err(|e| e.to_string())?;

    let (bin_bytes, cross_obj, note) = compile_target_payload(
        ir,
        opts,
        "aarch64-apple-darwin",
        cfg!(target_os = "macos"),
        bin_name,
    )?;

    fs::write(
        contents.join("Info.plist"),
        info_plist(&opts.app_name, bin_name, &opts.version),
    )
    .map_err(|e| e.to_string())?;
    let exe_path = macos_dir.join(bin_name);
    fs::write(&exe_path, &bin_bytes).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&exe_path, fs::Permissions::from_mode(0o755));
    }
    if let Some(obj) = cross_obj {
        fs::write(macos_dir.join(format!("{bin_name}.o")), obj).map_err(|e| e.to_string())?;
        fs::write(macos_dir.join("ia_runtime_shim.c"), NATIVE_RUNTIME_SHIM_C)
            .map_err(|e| e.to_string())?;
    }
    fs::write(res_dir.join(format!("{bin_name}.ia")), &opts.source_text)
        .map_err(|e| e.to_string())?;
    fs::write(res_dir.join("icon.svg"), default_app_svg(&opts.app_name))
        .map_err(|e| e.to_string())?;

    Ok(PackageArtifact {
        output_path: app_dir,
        format_label: "macOS .app bundle",
        cross_compiled_note: note,
    })
}

fn build_macos_dmg(
    ir: &IrModule,
    opts: &PackageOptions,
    bin_name: &str,
) -> Result<PackageArtifact, String> {
    let base = resolve_output_base(&opts.out_path, bin_name);
    let dmg_path = if base.extension().and_then(|s| s.to_str()) == Some("dmg") {
        base
    } else {
        base.with_extension("dmg")
    };

    let (bin_bytes, cross_obj, mut note) = compile_target_payload(
        ir,
        opts,
        "aarch64-apple-darwin",
        cfg!(target_os = "macos"),
        bin_name,
    )?;

    // On macOS, invoke Apple's native `hdiutil` for compressed UDZO DMG!
    #[cfg(target_os = "macos")]
    {
        let stage = std::env::temp_dir().join(format!("ia_dmg_stage_{}", std::process::id()));
        let _ = fs::remove_dir_all(&stage);
        let app_dir = stage.join(format!("{}.app", opts.app_name));
        let contents = app_dir.join("Contents");
        let macos_dir = contents.join("MacOS");
        let res_dir = contents.join("Resources");
        fs::create_dir_all(&macos_dir).map_err(|e| e.to_string())?;
        fs::create_dir_all(&res_dir).map_err(|e| e.to_string())?;
        fs::write(
            contents.join("Info.plist"),
            info_plist(&opts.app_name, bin_name, &opts.version),
        )
        .map_err(|e| e.to_string())?;
        let exe_path = macos_dir.join(bin_name);
        fs::write(&exe_path, &bin_bytes).map_err(|e| e.to_string())?;
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&exe_path, fs::Permissions::from_mode(0o755));
        if let Some(obj) = cross_obj {
            fs::write(macos_dir.join(format!("{bin_name}.o")), obj).map_err(|e| e.to_string())?;
            fs::write(macos_dir.join("ia_runtime_shim.c"), NATIVE_RUNTIME_SHIM_C)
                .map_err(|e| e.to_string())?;
        }
        fs::write(res_dir.join(format!("{bin_name}.ia")), &opts.source_text)
            .map_err(|e| e.to_string())?;
        let _ = std::os::unix::fs::symlink("/Applications", stage.join("Applications"));
        let status = Command::new("hdiutil")
            .args([
                "create",
                "-volname",
                &opts.app_name,
                "-srcfolder",
            ])
            .arg(&stage)
            .args(["-ov", "-format", "UDZO"])
            .arg(&dmg_path)
            .status()
            .map_err(|e| format!("failed to run `hdiutil`: {e}"))?;
        let _ = fs::remove_dir_all(&stage);
        if !status.success() {
            return Err(format!("`hdiutil create` exited with status {status}"));
        }
        return Ok(PackageArtifact {
            output_path: dmg_path,
            format_label: "macOS .dmg (UDZO)",
            cross_compiled_note: note,
        });
    }

    // Cross-platform pure-Rust ISO-9660 `.dmg` image (mountable on macOS DiskImageMounter!)
    #[cfg(not(target_os = "macos"))]
    {
        let mut files: Vec<(String, Vec<u8>)> = Vec::new();
        let plist_bytes = info_plist(&opts.app_name, bin_name, &opts.version).into_bytes();
        let readme = format!(
            "{} v{}\nBuilt with IA v0.4 (`ia package --format macos-dmg`).\n\nExtract APP.TGZ (double-click APP.TGZ or run `tar -xzf APP.TGZ`) to unpack {}.app,\nthen drag {}.app into /Applications (or run {}.app/Contents/MacOS/{bin_name}).\n",
            opts.app_name, opts.version, opts.app_name, opts.app_name, opts.app_name
        );
        // Include a tar.gz of the full .app bundle + flat files in the ISO-9660 volume
        let mut app_tar_entries: Vec<(String, Vec<u8>, u32)> = vec![
            (
                format!("{}.app/Contents/Info.plist", opts.app_name),
                plist_bytes.clone(),
                0o644,
            ),
            (
                format!("{}.app/Contents/MacOS/{bin_name}", opts.app_name),
                bin_bytes,
                0o755,
            ),
            (
                format!("{}.app/Contents/Resources/{bin_name}.ia", opts.app_name),
                opts.source_text.as_bytes().to_vec(),
                0o644,
            ),
            (
                format!("{}.app/Contents/Resources/icon.svg", opts.app_name),
                default_app_svg(&opts.app_name).into_bytes(),
                0o644,
            ),
        ];
        if let Some(obj) = cross_obj {
            app_tar_entries.push((
                format!("{}.app/Contents/MacOS/{bin_name}.o", opts.app_name),
                obj,
                0o644,
            ));
            app_tar_entries.push((
                format!("{}.app/Contents/MacOS/ia_runtime_shim.c", opts.app_name),
                NATIVE_RUNTIME_SHIM_C.as_bytes().to_vec(),
                0o644,
            ));
        }
        let app_bundle_tgz = build_tar_gz(&app_tar_entries)?;
        files.push(("README.TXT".to_string(), readme.into_bytes()));
        files.push(("INFO.PLI".to_string(), plist_bytes));
        files.push(("APP.TGZ".to_string(), app_bundle_tgz));

        let iso_bytes = build_iso9660_image(&opts.app_name, &files);
        fs::write(&dmg_path, &iso_bytes).map_err(|e| e.to_string())?;
        let iso_note = "pure-Rust ISO-9660 .dmg disk image (build on macOS for native Apple UDZO compression)".to_string();
        note = Some(match note {
            Some(prev) => format!("{prev}; {iso_note}"),
            None => iso_note,
        });
        Ok(PackageArtifact {
            output_path: dmg_path,
            format_label: "macOS .dmg (ISO-9660)",
            cross_compiled_note: note,
        })
    }
}

fn build_linux_deb(
    ir: &IrModule,
    opts: &PackageOptions,
    bin_name: &str,
) -> Result<PackageArtifact, String> {
    let base = resolve_output_base(&opts.out_path, bin_name);
    let deb_path = if base.extension().and_then(|s| s.to_str()) == Some("deb") {
        base
    } else {
        base.with_extension("deb")
    };

    let (bin_bytes, cross_obj, note) = compile_target_payload(
        ir,
        opts,
        "x86_64-unknown-linux-gnu",
        cfg!(target_os = "linux"),
        bin_name,
    )?;

    let arch = opts
        .target_triple
        .as_deref()
        .map(|t| if t.contains("aarch64") || t.contains("arm64") { "arm64" } else { "amd64" })
        .unwrap_or_else(|| if cfg!(target_arch = "aarch64") { "arm64" } else { "amd64" });
    let deb_pkg = debian_package_name(&opts.app_name);
    let deb_ver = debian_version(&opts.version);

    let control = format!(
        "Package: {deb_pkg}\nVersion: {deb_ver}\nSection: utils\nPriority: optional\nArchitecture: {arch}\nMaintainer: IA Packager <packages@ia-lang.org>\nDescription: {} built with IA v0.4\n",
        opts.app_name
    );
    let control_tgz = build_tar_gz(&[("./control".to_string(), control.into_bytes(), 0o644)])?;

    let desktop = format!(
        "[Desktop Entry]\nType=Application\nName={}\nExec=/usr/bin/{bin_name}\nTerminal=true\nCategories=Utility;\n",
        opts.app_name
    );
    let mut data_entries = vec![
        (format!("./usr/bin/{bin_name}"), bin_bytes, 0o755),
        (
            format!("./usr/share/applications/{bin_name}.desktop"),
            desktop.into_bytes(),
            0o644,
        ),
        (
            format!("./usr/share/{bin_name}/{bin_name}.ia"),
            opts.source_text.as_bytes().to_vec(),
            0o644,
        ),
    ];
    if let Some(obj) = cross_obj {
        data_entries.push((format!("./usr/share/{bin_name}/{bin_name}.o"), obj, 0o644));
        data_entries.push((
            format!("./usr/share/{bin_name}/ia_runtime_shim.c"),
            NATIVE_RUNTIME_SHIM_C.as_bytes().to_vec(),
            0o644,
        ));
    }
    let data_tgz = build_tar_gz(&data_entries)?;

    let deb_bytes = build_ar_archive(&[
        ("debian-binary", b"2.0\n"),
        ("control.tar.gz", &control_tgz),
        ("data.tar.gz", &data_tgz),
    ]);
    fs::write(&deb_path, deb_bytes).map_err(|e| e.to_string())?;

    Ok(PackageArtifact {
        output_path: deb_path,
        format_label: "Linux Debian .deb",
        cross_compiled_note: note,
    })
}

fn build_linux_tar(
    ir: &IrModule,
    opts: &PackageOptions,
    bin_name: &str,
) -> Result<PackageArtifact, String> {
    let base = resolve_output_base(&opts.out_path, bin_name);
    let tar_path = if base.to_string_lossy().ends_with(".tar.gz") {
        base
    } else {
        PathBuf::from(format!("{}.tar.gz", base.display()))
    };
    let (bin_bytes, cross_obj, note) = compile_target_payload(
        ir,
        opts,
        "x86_64-unknown-linux-gnu",
        cfg!(target_os = "linux"),
        bin_name,
    )?;

    let root = format!("{bin_name}-{}", opts.version);
    let install_sh = format!(
        "#!/bin/sh\nset -e\nDIR=\"$(cd \"$(dirname \"$0\")\" && pwd)\"\nmkdir -p \"$HOME/.local/bin\" \"$HOME/.local/share/{bin_name}\"\nif [ -f \"$DIR/Resources/{bin_name}.ia\" ]; then\n  cp \"$DIR/Resources/{bin_name}.ia\" \"$HOME/.local/share/{bin_name}/{bin_name}.ia\"\nfi\nif [ -f \"$DIR/bin/{bin_name}.o\" ] && [ -f \"$DIR/bin/ia_runtime_shim.c\" ]; then\n  cp \"$DIR/bin/{bin_name}.o\" \"$HOME/.local/share/{bin_name}/{bin_name}.o\"\n  cp \"$DIR/bin/ia_runtime_shim.c\" \"$HOME/.local/share/{bin_name}/ia_runtime_shim.c\"\n  if command -v cc >/dev/null 2>&1; then\n    cc \"$DIR/bin/{bin_name}.o\" \"$DIR/bin/ia_runtime_shim.c\" -lm -lpthread -o \"$HOME/.local/bin/{bin_name}\"\n    chmod +x \"$HOME/.local/bin/{bin_name}\"\n    echo \"Linked and installed native {bin_name} to $HOME/.local/bin/{bin_name}\"\n    exit 0\n  fi\nfi\ncp \"$DIR/bin/{bin_name}\" \"$HOME/.local/bin/{bin_name}\"\nchmod +x \"$HOME/.local/bin/{bin_name}\"\necho \"Installed {bin_name} to $HOME/.local/bin/{bin_name}\"\n"
    );
    let mut entries = vec![
        (format!("{root}/bin/{bin_name}"), bin_bytes, 0o755),
        (format!("{root}/install.sh"), install_sh.into_bytes(), 0o755),
        (
            format!("{root}/Resources/{bin_name}.ia"),
            opts.source_text.as_bytes().to_vec(),
            0o644,
        ),
    ];
    if let Some(obj) = cross_obj {
        entries.push((format!("{root}/bin/{bin_name}.o"), obj, 0o644));
        entries.push((
            format!("{root}/bin/ia_runtime_shim.c"),
            NATIVE_RUNTIME_SHIM_C.as_bytes().to_vec(),
            0o644,
        ));
    }
    let tgz = build_tar_gz(&entries)?;
    fs::write(&tar_path, tgz).map_err(|e| e.to_string())?;

    Ok(PackageArtifact {
        output_path: tar_path,
        format_label: "Linux .tar.gz",
        cross_compiled_note: note,
    })
}

fn build_linux_appimage(
    ir: &IrModule,
    opts: &PackageOptions,
    bin_name: &str,
) -> Result<PackageArtifact, String> {
    let base = resolve_output_base(&opts.out_path, bin_name);
    let img_path = if base.extension().and_then(|s| s.to_str()) == Some("AppImage") {
        base
    } else {
        base.with_extension("AppImage")
    };
    let (bin_bytes, cross_obj, note) = compile_target_payload(
        ir,
        opts,
        "x86_64-unknown-linux-gnu",
        cfg!(target_os = "linux"),
        bin_name,
    )?;

    let app_run = format!("#!/bin/sh\nHERE=\"$(dirname \"$(readlink -f \"$0\")\")\"\nexec \"$HERE/usr/bin/{bin_name}\" \"$@\"\n");
    let desktop = format!(
        "[Desktop Entry]\nType=Application\nName={}\nExec={bin_name}\nIcon={bin_name}\nTerminal=true\nCategories=Utility;\n",
        opts.app_name
    );
    let svg = default_app_svg(&opts.app_name);

    // If native Linux has `appimagetool`, use it to build a standard SquashFS AppImage
    #[cfg(target_os = "linux")]
    if Command::new("appimagetool").arg("--version").output().is_ok() {
        let appdir = std::env::temp_dir().join(format!("ia_appdir_{}.AppDir", std::process::id()));
        let _ = fs::remove_dir_all(&appdir);
        fs::create_dir_all(appdir.join("usr/bin")).map_err(|e| e.to_string())?;
        fs::create_dir_all(appdir.join("usr/Resources")).map_err(|e| e.to_string())?;
        fs::write(appdir.join("AppRun"), &app_run).map_err(|e| e.to_string())?;
        fs::write(appdir.join(format!("{bin_name}.desktop")), &desktop).map_err(|e| e.to_string())?;
        fs::write(appdir.join(format!("{bin_name}.svg")), &svg).map_err(|e| e.to_string())?;
        fs::write(appdir.join("usr/bin").join(bin_name), &bin_bytes).map_err(|e| e.to_string())?;
        if let Some(ref obj) = cross_obj {
            fs::write(appdir.join("usr/bin").join(format!("{bin_name}.o")), obj)
                .map_err(|e| e.to_string())?;
            fs::write(
                appdir.join("usr/bin/ia_runtime_shim.c"),
                NATIVE_RUNTIME_SHIM_C,
            )
            .map_err(|e| e.to_string())?;
        }
        fs::write(appdir.join("usr/Resources").join(format!("{bin_name}.ia")), &opts.source_text)
            .map_err(|e| e.to_string())?;
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(appdir.join("AppRun"), fs::Permissions::from_mode(0o755));
        let _ = fs::set_permissions(
            appdir.join("usr/bin").join(bin_name),
            fs::Permissions::from_mode(0o755),
        );
        let status = Command::new("appimagetool")
            .arg(&appdir)
            .arg(&img_path)
            .status();
        let _ = fs::remove_dir_all(&appdir);
        if let Ok(s) = status
            && s.success()
        {
            return Ok(PackageArtifact {
                output_path: img_path,
                format_label: "Linux .AppImage (SquashFS)",
                cross_compiled_note: note,
            });
        }
    }

    // Pure-Rust self-extracting AppDir bundle (runs directly on Linux via `./App.AppImage` without FUSE!)
    let mut entries = vec![
        ("AppDir/AppRun".to_string(), app_run.into_bytes(), 0o755),
        (format!("AppDir/{bin_name}.desktop"), desktop.into_bytes(), 0o644),
        (format!("AppDir/{bin_name}.svg"), svg.into_bytes(), 0o644),
        (format!("AppDir/usr/bin/{bin_name}"), bin_bytes, 0o755),
        (
            format!("AppDir/usr/Resources/{bin_name}.ia"),
            opts.source_text.as_bytes().to_vec(),
            0o644,
        ),
    ];
    if let Some(obj) = cross_obj {
        entries.push((format!("AppDir/usr/bin/{bin_name}.o"), obj, 0o644));
        entries.push((
            "AppDir/usr/bin/ia_runtime_shim.c".to_string(),
            NATIVE_RUNTIME_SHIM_C.as_bytes().to_vec(),
            0o644,
        ));
    }
    let payload_tgz = build_tar_gz(&entries)?;
    let stub = b"#!/bin/sh\nset -e\nWORK=\"${TMPDIR:-/tmp}/ia-appimage-$$\"\nmkdir -p \"$WORK\"\ntrap 'rm -rf \"$WORK\"' EXIT\nSKIP=$(awk '/^__IA_APPIMAGE_PAYLOAD__$/{print NR + 1; exit 0;}' \"$0\")\ntail -n +\"$SKIP\" \"$0\" | tar -xzf - -C \"$WORK\"\n\"$WORK/AppDir/AppRun\" \"$@\"\nexit $?\n__IA_APPIMAGE_PAYLOAD__\n";
    let mut out = Vec::with_capacity(stub.len() + payload_tgz.len());
    out.extend_from_slice(stub);
    out.extend_from_slice(&payload_tgz);
    fs::write(&img_path, &out).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&img_path, fs::Permissions::from_mode(0o755));
    }

    Ok(PackageArtifact {
        output_path: img_path,
        format_label: "Linux .AppImage (self-extracting AppDir)",
        cross_compiled_note: note,
    })
}

fn build_windows_zip(
    ir: &IrModule,
    opts: &PackageOptions,
    bin_name: &str,
) -> Result<PackageArtifact, String> {
    let base = resolve_output_base(&opts.out_path, bin_name);
    let zip_path = if base.extension().and_then(|s| s.to_str()) == Some("zip") {
        base
    } else {
        base.with_extension("zip")
    };
    let (bin_bytes, cross_obj, note) = compile_target_payload(
        ir,
        opts,
        "x86_64-pc-windows-msvc",
        cfg!(windows),
        bin_name,
    )?;

    let (exe_filename, readme) = if cross_obj.is_none() {
        (
            format!("{bin_name}.exe"),
            format!(
                "{} v{}\r\nDouble-click {bin_name}.exe to run.\r\n",
                opts.app_name, opts.version
            ),
        )
    } else {
        (
            format!("{bin_name}.cmd"),
            format!(
                "{} v{}\r\nCross-packaged for Windows. Double-click {bin_name}.cmd (requires `ia` on PATH)\r\nor link {bin_name}.obj + ia_runtime_shim.c on Windows for a standalone .exe.\r\n",
                opts.app_name, opts.version
            ),
        )
    };
    let mut files = vec![
        (exe_filename, bin_bytes),
        ("README.txt".to_string(), readme.into_bytes()),
        (format!("{bin_name}.ia"), opts.source_text.as_bytes().to_vec()),
    ];
    if let Some(obj) = cross_obj {
        files.push((format!("{bin_name}.obj"), obj));
        files.push((
            "ia_runtime_shim.c".to_string(),
            NATIVE_RUNTIME_SHIM_C.as_bytes().to_vec(),
        ));
    }
    let zip_bytes = build_zip(&files)?;
    fs::write(&zip_path, zip_bytes).map_err(|e| e.to_string())?;

    Ok(PackageArtifact {
        output_path: zip_path,
        format_label: "Windows .zip",
        cross_compiled_note: note,
    })
}

// === Pure-Rust Archive Builders (USTAR .tar.gz, UNIX ar/.deb, PKZip .zip, ISO-9660 .dmg) ===

pub fn build_tar_gz(entries: &[(String, Vec<u8>, u32)]) -> Result<Vec<u8>, String> {
    let mut tar = Vec::new();
    for (name, data, mode) in entries {
        let mut hdr = [0u8; 512];
        let name_bytes = name.as_bytes();
        let nlen = name_bytes.len().min(100);
        hdr[..nlen].copy_from_slice(&name_bytes[..nlen]);
        let mode_s = format!("{mode:07o}\0");
        hdr[100..108].copy_from_slice(mode_s.as_bytes());
        hdr[108..116].copy_from_slice(b"0000000\0");
        hdr[116..124].copy_from_slice(b"0000000\0");
        let size_s = format!("{:011o}\0", data.len());
        hdr[124..136].copy_from_slice(size_s.as_bytes());
        hdr[136..148].copy_from_slice(b"00000000000\0");
        hdr[148..156].fill(b' ');
        hdr[156] = b'0';
        hdr[257..263].copy_from_slice(b"ustar\0");
        hdr[263..265].copy_from_slice(b"00");
        let chksum: u32 = hdr.iter().map(|&b| u32::from(b)).sum();
        let chk_s = format!("{chksum:06o}\0 ");
        hdr[148..156].copy_from_slice(chk_s.as_bytes());
        tar.extend_from_slice(&hdr);
        tar.extend_from_slice(data);
        let pad = (512 - (data.len() % 512)) % 512;
        tar.resize(tar.len() + pad, 0);
    }
    tar.resize(tar.len() + 1024, 0); // two 512-byte zero EOF blocks

    let mut enc = GzEncoder::new(Vec::new(), Compression::default());
    enc.write_all(&tar).map_err(|e| e.to_string())?;
    enc.finish().map_err(|e| e.to_string())
}

pub fn build_ar_archive(members: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::from(&b"!<arch>\n"[..]);
    for (name, data) in members {
        let mut hdr = format!(
            "{:<16}{:<12}{:<6}{:<6}{:<8}{:<10}`\n",
            name,
            0,
            0,
            0,
            100644,
            data.len()
        );
        hdr.truncate(60);
        out.extend_from_slice(hdr.as_bytes());
        out.extend_from_slice(data);
        if data.len() % 2 == 1 {
            out.push(b'\n');
        }
    }
    out
}

pub fn build_zip(files: &[(String, Vec<u8>)]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut central = Vec::new();

    for (name, data) in files {
        let crc = crc32fast::hash(data);
        let mut deflater = DeflateEncoder::new(Vec::new(), Compression::default());
        deflater.write_all(data).map_err(|e| e.to_string())?;
        let comp = deflater.finish().map_err(|e| e.to_string())?;
        let local_offset = out.len() as u32;
        let name_b = name.as_bytes();

        // Local file header (PK\x03\x04)
        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes()); // version needed
        out.extend_from_slice(&0u16.to_le_bytes()); // flags
        out.extend_from_slice(&8u16.to_le_bytes()); // Deflate
        out.extend_from_slice(&0u16.to_le_bytes()); // mod time (00:00:00)
        out.extend_from_slice(&0x5C21u16.to_le_bytes()); // mod date (2026-01-01)
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&(comp.len() as u32).to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(name_b.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // extra len
        out.extend_from_slice(name_b);
        out.extend_from_slice(&comp);

        // Central directory header (PK\x01\x02)
        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes()); // version made by
        central.extend_from_slice(&20u16.to_le_bytes()); // version needed
        central.extend_from_slice(&0u16.to_le_bytes()); // flags
        central.extend_from_slice(&8u16.to_le_bytes()); // Deflate
        central.extend_from_slice(&0u16.to_le_bytes()); // mod time (00:00:00)
        central.extend_from_slice(&0x5C21u16.to_le_bytes()); // mod date (2026-01-01)
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&(comp.len() as u32).to_le_bytes());
        central.extend_from_slice(&(data.len() as u32).to_le_bytes());
        central.extend_from_slice(&(name_b.len() as u16).to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes()); // extra
        central.extend_from_slice(&0u16.to_le_bytes()); // comment
        central.extend_from_slice(&0u16.to_le_bytes()); // disk
        central.extend_from_slice(&0u16.to_le_bytes()); // internal attr
        central.extend_from_slice(&0u32.to_le_bytes()); // external attr
        central.extend_from_slice(&local_offset.to_le_bytes());
        central.extend_from_slice(name_b);
    }

    let cd_offset = out.len() as u32;
    let cd_size = central.len() as u32;
    out.extend_from_slice(&central);

    // End of Central Directory (PK\x05\x06)
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&(files.len() as u16).to_le_bytes());
    out.extend_from_slice(&(files.len() as u16).to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    Ok(out)
}

fn write_both_endian_u16(buf: &mut [u8], v: u16) {
    buf[0..2].copy_from_slice(&v.to_le_bytes());
    buf[2..4].copy_from_slice(&v.to_be_bytes());
}

fn write_both_endian_u32(buf: &mut [u8], v: u32) {
    buf[0..4].copy_from_slice(&v.to_le_bytes());
    buf[4..8].copy_from_slice(&v.to_be_bytes());
}

fn iso_dir_record(lba: u32, size: u32, flags: u8, ident: &[u8]) -> Vec<u8> {
    let mut rec_len = 33 + ident.len();
    if rec_len % 2 == 1 {
        rec_len += 1;
    }
    let mut r = vec![0u8; rec_len];
    r[0] = rec_len as u8;
    write_both_endian_u32(&mut r[2..10], lba);
    write_both_endian_u32(&mut r[10..18], size);
    r[18] = 126; // year 2026
    r[19] = 1;
    r[20] = 1;
    r[25] = flags;
    write_both_endian_u16(&mut r[28..32], 1); // volume seq 1
    r[32] = ident.len() as u8;
    r[33..33 + ident.len()].copy_from_slice(ident);
    r
}

/// Build a spec-compliant ISO-9660 (ECMA-119) disk image (2048-byte sectors),
/// including L-Path and M-Path tables and valid PVD timestamps, usable directly
/// as a cross-platform `.dmg` image mountable on macOS.
#[cfg(not(target_os = "macos"))]
pub fn build_iso9660_image(volume_name: &str, files: &[(String, Vec<u8>)]) -> Vec<u8> {
    const SEC: usize = 2048;
    // LBA 0..16: system area
    // LBA 16: Primary Volume Descriptor (PVD)
    // LBA 17: Volume Descriptor Set Terminator (VDST)
    // LBA 18: Type-L Path Table (little-endian)
    // LBA 19: Type-M Path Table (big-endian)
    // LBA 20: Root Directory
    // LBA 21+: File data extents
    let l_path_lba: u32 = 18;
    let m_path_lba: u32 = 19;
    let root_lba: u32 = 20;
    let mut cur_lba: u32 = 21;
    let mut file_extents: Vec<(u32, u32, String, &[u8])> = Vec::new();
    for (fname, data) in files {
        let sectors = data.len().div_ceil(SEC).max(1) as u32;
        let iso_name = format!("{};1", fname.to_ascii_uppercase());
        file_extents.push((cur_lba, data.len() as u32, iso_name, data.as_slice()));
        cur_lba += sectors;
    }
    let total_sectors = cur_lba;

    let mut root_dir = Vec::new();
    root_dir.extend_from_slice(&iso_dir_record(root_lba, SEC as u32, 0x02, &[0x00]));
    root_dir.extend_from_slice(&iso_dir_record(root_lba, SEC as u32, 0x02, &[0x01]));
    for (lba, sz, iso_name, _) in &file_extents {
        root_dir.extend_from_slice(&iso_dir_record(*lba, *sz, 0x00, iso_name.as_bytes()));
    }
    root_dir.resize(SEC, 0);

    // Root-only Path Table (ECMA-119 §9.4): 10 bytes
    let mut l_path = [0u8; 10];
    l_path[0] = 1; // Length of Directory Identifier
    l_path[1] = 0; // Extended Attribute Record Length
    l_path[2..6].copy_from_slice(&root_lba.to_le_bytes());
    l_path[6..8].copy_from_slice(&1u16.to_le_bytes()); // Parent directory number (1 = root)
    l_path[8] = 0x00; // Root identifier
    l_path[9] = 0x00; // Padding byte (even length)

    let mut m_path = [0u8; 10];
    m_path[0] = 1;
    m_path[1] = 0;
    m_path[2..6].copy_from_slice(&root_lba.to_be_bytes());
    m_path[6..8].copy_from_slice(&1u16.to_be_bytes());
    m_path[8] = 0x00;
    m_path[9] = 0x00;

    let mut img = vec![0u8; total_sectors as usize * SEC];

    // Primary Volume Descriptor at LBA 16
    let pvd = &mut img[16 * SEC..17 * SEC];
    pvd[0] = 1;
    pvd[1..6].copy_from_slice(b"CD001");
    pvd[6] = 1;
    pvd[8..40].fill(b' ');
    pvd[8..15].copy_from_slice(b"IA-LANG");
    pvd[40..72].fill(b' ');
    let vol_up: String = volume_name
        .chars()
        .take(32)
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect();
    pvd[40..40 + vol_up.len()].copy_from_slice(vol_up.as_bytes());
    write_both_endian_u32(&mut pvd[80..88], total_sectors);
    write_both_endian_u16(&mut pvd[120..124], 1); // Volume Set Size
    write_both_endian_u16(&mut pvd[124..128], 1); // Volume Sequence Number
    write_both_endian_u16(&mut pvd[128..132], SEC as u16); // Logical Block Size
    write_both_endian_u32(&mut pvd[132..140], l_path.len() as u32); // Path Table Size
    pvd[140..144].copy_from_slice(&l_path_lba.to_le_bytes()); // Type-L Path Table LBA
    pvd[148..152].copy_from_slice(&m_path_lba.to_be_bytes()); // Type-M Path Table LBA
    let root_rec = iso_dir_record(root_lba, SEC as u32, 0x02, &[0x00]);
    pvd[156..156 + root_rec.len()].copy_from_slice(&root_rec);
    // Space-pad identifier fields (190..813) per ECMA-119
    pvd[190..813].fill(b' ');
    // Valid 17-byte ISO-9660 ASCII date/time fields (813..881)
    let ts_now = b"2026010100000000\0";
    let ts_unset = b"0000000000000000\0";
    pvd[813..830].copy_from_slice(ts_now); // Volume Creation Date and Time
    pvd[830..847].copy_from_slice(ts_now); // Volume Modification Date and Time
    pvd[847..864].copy_from_slice(ts_unset); // Volume Expiration Date and Time
    pvd[864..881].copy_from_slice(ts_unset); // Volume Effective Date and Time
    pvd[881] = 1; // File Structure Version

    // Volume Descriptor Set Terminator at LBA 17
    let term = &mut img[17 * SEC..18 * SEC];
    term[0] = 255;
    term[1..6].copy_from_slice(b"CD001");
    term[6] = 1;

    // L-Path Table at LBA 18 & M-Path Table at LBA 19
    img[l_path_lba as usize * SEC..l_path_lba as usize * SEC + l_path.len()]
        .copy_from_slice(&l_path);
    img[m_path_lba as usize * SEC..m_path_lba as usize * SEC + m_path.len()]
        .copy_from_slice(&m_path);

    // Root Directory at LBA 20
    img[root_lba as usize * SEC..(root_lba as usize + 1) * SEC].copy_from_slice(&root_dir);

    // File data extents at LBA 21+
    for (lba, _, _, data) in file_extents {
        let start = lba as usize * SEC;
        img[start..start + data.len()].copy_from_slice(data);
    }
    img
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_ir() -> (IrModule, String) {
        let src = "pub fn main() [io] {\n    println(42)\n}\n".to_string();
        let parsed = ia_parser::parse(&src, "hello.ia");
        assert!(parsed.diagnostics.is_empty());
        let checked = ia_typeck::check(&parsed.program, &src, "hello.ia");
        assert!(checked.diagnostics.is_empty());
        (ia_ir::lower(&parsed.program, &checked), src)
    }

    #[test]
    fn packages_all_six_formats_with_valid_headers_and_cross_targets() {
        let (ir, src) = sample_ir();
        let dir = std::env::temp_dir().join(format!("ia_pkg_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        // 1. macOS .app (explicit x86_64-apple-darwin cross-target + DWARF debug)
        let app = build_package(
            &ir,
            &PackageOptions {
                format: PackageFormat::MacosApp,
                app_name: "DemoApp".into(),
                version: "0.4.0".into(),
                target_triple: Some("x86_64-apple-darwin".into()),
                out_path: dir.join("demo_app"),
                source_file: "hello.ia".into(),
                source_text: src.clone(),
                debug_info: true,
            },
        )
        .unwrap();
        assert!(app.output_path.join("Contents/Info.plist").is_file());
        assert!(app.output_path.join("Contents/MacOS/demoapp").is_file());
        assert!(app.output_path.join("Contents/Resources/demoapp.ia").is_file());
        if !cfg!(all(target_os = "macos", target_arch = "x86_64")) {
            let obj = fs::read(app.output_path.join("Contents/MacOS/demoapp.o")).unwrap();
            assert!(!obj.is_empty());
            // Mach-O 64-bit little-endian magic (0xfeedfacf)
            assert_eq!(&obj[0..4], &[0xcf, 0xfa, 0xed, 0xfe]);
        }

        // 2. macOS .dmg (default aarch64-apple-darwin)
        let dmg = build_package(
            &ir,
            &PackageOptions {
                format: PackageFormat::MacosDmg,
                app_name: "DemoApp".into(),
                version: "0.4.0".into(),
                target_triple: Some("aarch64-apple-darwin".into()),
                out_path: dir.join("demo_dmg"),
                source_file: "hello.ia".into(),
                source_text: src.clone(),
                debug_info: false,
            },
        )
        .unwrap();
        let dmg_bytes = fs::read(&dmg.output_path).unwrap();
        assert!(dmg_bytes.len() > 2048);
        #[cfg(not(target_os = "macos"))]
        {
            // ISO-9660 Primary Volume Descriptor magic at sector 16 offset 1
            let pvd = &dmg_bytes[16 * 2048..17 * 2048];
            assert_eq!(&pvd[1..6], b"CD001");
            // Valid ECMA-119 Path Table metadata (size 10, L-path LBA 18, M-path LBA 19)
            assert_eq!(u32::from_le_bytes(pvd[132..136].try_into().unwrap()), 10);
            assert_eq!(u32::from_be_bytes(pvd[136..140].try_into().unwrap()), 10);
            assert_eq!(u32::from_le_bytes(pvd[140..144].try_into().unwrap()), 18);
            assert_eq!(u32::from_be_bytes(pvd[148..152].try_into().unwrap()), 19);
        }

        // 3. Linux .deb (explicit aarch64-unknown-linux-gnu + underscore app name & v-prefixed version)
        assert_eq!(debian_package_name("shapes_and_fib"), "shapes-and-fib");
        assert_eq!(debian_version("v0.4.0"), "0.4.0");
        let deb = build_package(
            &ir,
            &PackageOptions {
                format: PackageFormat::LinuxDeb,
                app_name: "Demo_App".into(),
                version: "v0.4.0".into(),
                target_triple: Some("aarch64-unknown-linux-gnu".into()),
                out_path: dir.join("demo_deb"),
                source_file: "hello.ia".into(),
                source_text: src.clone(),
                debug_info: true,
            },
        )
        .unwrap();
        let deb_bytes = fs::read(&deb.output_path).unwrap();
        assert!(deb_bytes.starts_with(b"!<arch>\n"));
        assert!(deb_bytes.windows(13).any(|w| w == b"debian-binary"));

        // 4. Linux .tar.gz
        let tar = build_package(
            &ir,
            &PackageOptions {
                format: PackageFormat::LinuxTar,
                app_name: "DemoApp".into(),
                version: "0.4.0".into(),
                target_triple: Some("x86_64-unknown-linux-gnu".into()),
                out_path: dir.join("demo_tar"),
                source_file: "hello.ia".into(),
                source_text: src.clone(),
                debug_info: false,
            },
        )
        .unwrap();
        let tar_bytes = fs::read(&tar.output_path).unwrap();
        assert_eq!(&tar_bytes[0..2], &[0x1f, 0x8b]); // gzip header

        // 5. Linux .AppImage
        let appimg = build_package(
            &ir,
            &PackageOptions {
                format: PackageFormat::LinuxAppImage,
                app_name: "DemoApp".into(),
                version: "0.4.0".into(),
                target_triple: Some("x86_64-unknown-linux-gnu".into()),
                out_path: dir.join("demo_img"),
                source_file: "hello.ia".into(),
                source_text: src.clone(),
                debug_info: false,
            },
        )
        .unwrap();
        let appimg_bytes = fs::read(&appimg.output_path).unwrap();
        assert!(!appimg_bytes.is_empty());
        if appimg.format_label.contains("self-extracting") {
            assert!(appimg_bytes.starts_with(b"#!/bin/sh\n"));
            assert!(appimg_bytes
                .windows(b"__IA_APPIMAGE_PAYLOAD__".len())
                .any(|w| w == b"__IA_APPIMAGE_PAYLOAD__"));
        }

        // 6. Windows .zip (when passing existing directory as out_path -> creates demoapp.zip inside dir!)
        let zip = build_package(
            &ir,
            &PackageOptions {
                format: PackageFormat::WindowsZip,
                app_name: "DemoApp".into(),
                version: "0.4.0".into(),
                target_triple: None,
                out_path: dir.clone(),
                source_file: "hello.ia".into(),
                source_text: src,
                debug_info: false,
            },
        )
        .unwrap();
        assert_eq!(zip.output_path, dir.join("demoapp.zip"));
        let zip_bytes = fs::read(&zip.output_path).unwrap();
        assert_eq!(&zip_bytes[0..4], b"PK\x03\x04");

        let _ = fs::remove_dir_all(&dir);
    }
}
