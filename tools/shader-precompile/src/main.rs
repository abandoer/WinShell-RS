//! Precompiles gpui's HLSL shaders without the Windows SDK.
//!
//! `gpui_renderer_d3d11`'s build script normally shells out to the SDK's `fxc.exe`.
//! This machine only has Windows 10/11's inbox `d3dcompiler_47.dll`, so this tool
//! calls `D3DCompile` from that DLL directly with the exact same entry points,
//! profiles and flags as the build script, and writes the 16 `.cso` files into an
//! output directory. Point `GPUI_SHADERS_DIR` at that directory when building.
//!
//! Usage:
//!   shader-precompile <shaders.hlsl> <out-dir> [--debug]
//!
//! Keep the module/stage lists below in sync with
//! `gpui_renderer_d3d11-0.3.0/build.rs`.

use std::env;
use std::ffi::CString;
use std::fs;
use std::path::Path;
use std::process::ExitCode;

use windows::Win32::Graphics::Direct3D::Fxc::{
    D3DCOMPILE_DEBUG, D3DCOMPILE_OPTIMIZATION_LEVEL3, D3DCOMPILE_SKIP_OPTIMIZATION, D3DCompile,
};
use windows::Win32::Graphics::Direct3D::{ID3DBlob, ID3DInclude};
use windows::core::PCSTR;

const SHADER_MODULES: [&str; 8] = [
    "quad",
    "opaque_quad",
    "shadow",
    "path_tile",
    "underline",
    "monochrome_sprite",
    "subpixel_sprite",
    "polychrome_sprite",
];
const SHADER_STAGES: [(&str, &str); 2] = [("vertex", "vs"), ("fragment", "ps")];

fn main() -> ExitCode {
    match run() {
        Ok(count) => {
            println!("shader-precompile: wrote {count} shader objects");
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("shader-precompile: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<usize, String> {
    let args: Vec<String> = env::args().skip(1).collect();
    let mut positional = Vec::new();
    let mut debug = false;
    for arg in &args {
        match arg.as_str() {
            "--debug" => debug = true,
            other => positional.push(other.to_string()),
        }
    }
    if positional.len() != 2 {
        return Err("usage: shader-precompile <shaders.hlsl> <out-dir> [--debug]".into());
    }
    let source_path = Path::new(&positional[0]);
    let out_dir = Path::new(&positional[1]);
    let source =
        fs::read(source_path).map_err(|e| format!("cannot read {}: {e}", source_path.display()))?;
    fs::create_dir_all(out_dir).map_err(|e| format!("cannot create {}: {e}", out_dir.display()))?;

    let source_name = CString::new(source_path.display().to_string())
        .map_err(|e| format!("bad source path: {e}"))?;

    let flags = if debug {
        D3DCOMPILE_DEBUG | D3DCOMPILE_SKIP_OPTIMIZATION
    } else {
        D3DCOMPILE_OPTIMIZATION_LEVEL3
    };

    let mut written = 0usize;
    for module in SHADER_MODULES {
        for (stage, suffix) in SHADER_STAGES {
            let entry = format!("{module}_{stage}");
            let profile = format!("{suffix}_4_1");
            let entry_c = CString::new(entry.clone()).unwrap();
            let profile_c = CString::new(profile.clone()).unwrap();

            let mut blob: Option<ID3DBlob> = None;
            let mut errors: Option<ID3DBlob> = None;
            let result = unsafe {
                D3DCompile(
                    source.as_ptr() as *const core::ffi::c_void,
                    source.len(),
                    PCSTR(source_name.as_ptr() as *const u8),
                    None,
                    None::<&ID3DInclude>,
                    PCSTR(entry_c.as_ptr() as *const u8),
                    PCSTR(profile_c.as_ptr() as *const u8),
                    flags,
                    0,
                    &mut blob,
                    Some(&mut errors),
                )
            };

            if let Err(err) = result {
                let detail = errors
                    .as_ref()
                    .map(|e| unsafe {
                        let ptr = e.GetBufferPointer() as *const u8;
                        let len = e.GetBufferSize();
                        String::from_utf8_lossy(core::slice::from_raw_parts(ptr, len)).into_owned()
                    })
                    .unwrap_or_default();
                return Err(format!(
                    "D3DCompile({entry}, {profile}) failed: {err}\n{detail}"
                ));
            }

            let blob = blob.ok_or_else(|| format!("D3DCompile({entry}) returned no blob"))?;
            let bytes = unsafe {
                let ptr = blob.GetBufferPointer() as *const u8;
                let len = blob.GetBufferSize();
                core::slice::from_raw_parts(ptr, len).to_vec()
            };
            let out_path = out_dir.join(format!("{module}_{suffix}.cso"));
            fs::write(&out_path, bytes)
                .map_err(|e| format!("cannot write {}: {e}", out_path.display()))?;
            written += 1;
        }
    }
    Ok(written)
}
