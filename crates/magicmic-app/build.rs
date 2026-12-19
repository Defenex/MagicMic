#[cfg(windows)]
#[path = "src/icon.rs"]
#[allow(dead_code)]
mod icon;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/icon.rs");
    println!("cargo:rerun-if-env-changed=MAGICMIC_VERSION");

    let raw_version = std::env::var("MAGICMIC_VERSION")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.1.0".to_string())
        });

    let numeric_str = raw_version
        .strip_prefix('v')
        .or_else(|| raw_version.strip_prefix('V'))
        .unwrap_or(&raw_version)
        .to_string();

    let display_version = format!("v{numeric_str}");
    println!("cargo:rustc-env=MAGICMIC_DISPLAY_VERSION={display_version}");

    #[cfg(windows)]
    {
        if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
            embed_windows_version_info(&numeric_str, &display_version);
        }
    }
}

#[cfg(windows)]
fn escape_rc_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\"\""),
            '\r' | '\n' => {}
            _ => out.push(ch),
        }
    }
    out
}

#[cfg(windows)]
fn parse_version_parts(numeric_str: &str) -> (u16, u16, u16, u16) {
    let core = numeric_str
        .split(['-', '+'])
        .next()
        .unwrap_or(numeric_str);
    let mut parts = core.split('.').map(|seg| seg.parse::<u16>().unwrap_or(0));
    let major = parts.next().unwrap_or(0);
    let minor = parts.next().unwrap_or(0);
    let patch = parts.next().unwrap_or(0);
    let build = parts.next().unwrap_or(0);
    (major, minor, patch, build)
}

#[cfg(windows)]
fn embed_windows_version_info(numeric_str: &str, display_version: &str) {
    let (major, minor, patch, build) = parse_version_parts(numeric_str);
    let is_prerelease = numeric_str.contains('-');
    let file_flags = if is_prerelease { "0x2L" } else { "0x0L" };

    let file_version_rc = escape_rc_string(numeric_str);
    let product_version_rc = escape_rc_string(display_version);

    let rc_content = format!(
        r#"1 ICON "magicmic.ico"

1 VERSIONINFO
FILEVERSION {major},{minor},{patch},{build}
PRODUCTVERSION {major},{minor},{patch},{build}
FILEFLAGSMASK 0x3fL
FILEFLAGS {file_flags}
FILEOS 0x40004L
FILETYPE 0x1L
FILESUBTYPE 0x0L
BEGIN
    BLOCK "StringFileInfo"
    BEGIN
        BLOCK "040904B0"
        BEGIN
            VALUE "CompanyName", "defenex\0"
            VALUE "FileDescription", "MagicMic - Studio Voice Processor\0"
            VALUE "FileVersion", "{file_version_rc}\0"
            VALUE "InternalName", "MagicMic\0"
            VALUE "LegalCopyright", "Copyright (c) 2026 defenex\0"
            VALUE "OriginalFilename", "MagicMic.exe\0"
            VALUE "ProductName", "MagicMic\0"
            VALUE "ProductVersion", "{product_version_rc}\0"
        END
    END
    BLOCK "VarFileInfo"
    BEGIN
        VALUE "Translation", 0x0409, 1200
    END
END
"#
    );

    let out_dir = std::path::PathBuf::from(
        std::env::var("OUT_DIR").expect("OUT_DIR not set by Cargo"),
    );
    let ico_path = out_dir.join("magicmic.ico");
    let ico_bytes = icon::encode_ico(&[16, 32, 48, 64, 256]);
    std::fs::write(&ico_path, ico_bytes).expect("failed to write magicmic.ico");

    let rc_path = out_dir.join("magicmic_version.rc");
    std::fs::write(&rc_path, rc_content).expect("failed to write magicmic_version.rc");

    embed_resource::compile(&rc_path, embed_resource::ParamsIncludeDirs([&out_dir]))
        .manifest_required()
        .unwrap();
}
