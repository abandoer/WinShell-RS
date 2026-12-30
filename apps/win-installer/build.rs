use std::env;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use flate2::Compression;
use flate2::write::GzEncoder;

const PAYLOAD_FILES: &[&str] = &[
    "win-shell.exe",
    "win-shell-install.exe",
    "win-shell-launcher.exe",
    "win-shell-watchdog.exe",
    "win-taskmgr-install.exe",
    "win_shellhook.dll",
    "win-shellhook32.exe",
    "win_shellhook32.dll",
    "restore-shell.ps1",
    "restore-shell.cmd",
    "restore-taskmgr.ps1",
    "restore-taskmgr.cmd",
];

fn compress_file(src: &Path, dst: &Path) -> std::io::Result<()> {
    let input = File::open(src)?;
    let output = File::create(dst)?;
    let mut encoder = GzEncoder::new(output, Compression::default());
    let mut reader = std::io::BufReader::new(input);
    std::io::copy(&mut reader, &mut encoder)?;
    let mut output = encoder.finish()?;
    output.flush()
}

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let repo_root = manifest_dir
        .parent()
        .and_then(Path::parent)
        .expect("apps/win-installer has a repo root");
    let payload_dir = env::var("WINSHELL_INSTALLER_PAYLOAD")
        .map(PathBuf::from)
        .unwrap_or_else(|_| repo_root.join("target/installer-payload"));
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));

    println!("cargo:rerun-if-env-changed=WINSHELL_INSTALLER_PAYLOAD");
    println!("cargo:rerun-if-changed=build.rs");

    let mut generated = String::new();
    generated.push_str("pub struct EmbeddedFile {\n");
    generated.push_str("    pub name: &'static str,\n");
    generated.push_str("    pub gz: &'static [u8],\n");
    generated.push_str("}\n\n");
    generated.push_str("pub const PAYLOAD: &[EmbeddedFile] = &[\n");

    let mut embedded = 0usize;
    let mut missing = Vec::new();
    for name in PAYLOAD_FILES {
        let src = payload_dir.join(name);
        println!("cargo:rerun-if-changed={}", src.display());
        if !src.is_file() {
            missing.push(*name);
            println!(
                "cargo:warning=installer payload missing {}; run scripts/build-installer.ps1 for a complete installer",
                src.display()
            );
            continue;
        }
        let gz_name = format!("{name}.gz");
        let gz_path = out_dir.join(&gz_name);
        compress_file(&src, &gz_path).unwrap_or_else(|err| {
            panic!("failed to compress {}: {err}", src.display());
        });
        embedded += 1;
        generated.push_str(&format!(
            "    EmbeddedFile {{ name: {:?}, gz: include_bytes!({:?}) }},\n",
            name,
            gz_path.to_string_lossy().replace('\\', "/")
        ));
    }
    generated.push_str("];\n");
    fs::write(out_dir.join("payload_generated.rs"), generated)
        .expect("write generated payload index");
    println!(
        "cargo:warning=installer embedded payload files: {embedded}/{}",
        PAYLOAD_FILES.len()
    );
    if env::var("PROFILE").as_deref() == Ok("release") && !missing.is_empty() {
        panic!(
            "release installer payload is incomplete (missing: {}); build the release installer via scripts/build-installer.ps1",
            missing.join(", ")
        );
    }

    // Embed the original multi-resolution application icon and the PerMonitorV2
    // manifest into the executable (required for crisp high-DPI text, modern
    // common controls and a proper Explorer / taskbar icon).
    println!("cargo:rerun-if-changed=assets/installer.rc");
    println!("cargo:rerun-if-changed=assets/winshell-installer.ico");
    println!("cargo:rerun-if-changed=assets/installer.manifest");
    embed_resource::compile("assets/installer.rc", embed_resource::NONE)
        .manifest_optional()
        .expect("compile win-installer resources");
}
