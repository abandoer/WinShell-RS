//! `gcc` stand-in used only through `scripts\cargo.ps1`.
//!
//! Why: rustup's `x86_64-pc-windows-gnu` toolchain ships a `gcc.exe` that can only
//! act as a linker driver and cannot preprocess C files. `embed-resource` (used by
//! gpui's build script) calls `windres` without `--no-preprocess`, and windres then
//! spawns `gcc -E -xc -DRC_INVOKED -I... file.rc` through a shell. Without this
//! shim the build fails with "gcc is not recognized".
//!
//! Behavior:
//! - `-E` invocations: minimal resource-script preprocessing (object-like
//!   `#define`, quoted/angle `#include`, identifier expansion outside string and
//!   char literals; conditional directives and `#pragma` are ignored/dropped).
//!   Enough for manifest-only `.rc` files like gpui's.
//! - Anything else: forwarded unchanged to `x86_64-w64-mingw32-gcc.exe`.

use std::collections::HashMap;
use std::env;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

const REAL_GCC: &str = "x86_64-w64-mingw32-gcc.exe";

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();

    if !args.iter().any(|a| a == "-E") {
        return match Command::new(REAL_GCC).args(&args).status() {
            Ok(status) => {
                if status.success() {
                    ExitCode::SUCCESS
                } else {
                    ExitCode::from(status.code().unwrap_or(1) as u8)
                }
            }
            Err(err) => {
                eprintln!("rc-pp: failed to launch {REAL_GCC}: {err}");
                ExitCode::FAILURE
            }
        };
    }

    match preprocess(&args) {
        Ok(output) => {
            let mut stdout = io::stdout().lock();
            if let Err(err) = stdout.write_all(output.as_bytes()) {
                eprintln!("rc-pp: cannot write stdout: {err}");
                return ExitCode::FAILURE;
            }
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("rc-pp: {err}");
            ExitCode::FAILURE
        }
    }
}

struct Preprocessor {
    defines: HashMap<String, String>,
    include_dirs: Vec<PathBuf>,
    out: String,
}

fn preprocess(args: &[String]) -> Result<String, String> {
    let mut pp = Preprocessor {
        defines: HashMap::new(),
        include_dirs: Vec::new(),
        out: String::new(),
    };
    let mut inputs: Vec<PathBuf> = Vec::new();

    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        if arg == "-I" {
            if let Some(dir) = args.get(i + 1) {
                pp.include_dirs.push(PathBuf::from(dir));
                i += 1;
            }
        } else if let Some(dir) = arg.strip_prefix("-I") {
            if !dir.is_empty() {
                pp.include_dirs.push(PathBuf::from(dir));
            }
        } else if arg == "-D" {
            if let Some(def) = args.get(i + 1) {
                pp.add_define(def);
                i += 1;
            }
        } else if let Some(def) = arg.strip_prefix("-D") {
            if !def.is_empty() {
                pp.add_define(def);
            }
        } else if !arg.starts_with('-') {
            inputs.push(PathBuf::from(arg));
        }
        i += 1;
    }

    if inputs.is_empty() {
        return Err("no input file in gcc -E invocation".into());
    }
    for input in &inputs {
        pp.process_file(input, 0)?;
    }
    Ok(pp.out)
}

impl Preprocessor {
    fn add_define(&mut self, spec: &str) {
        match spec.split_once('=') {
            Some((name, value)) => {
                self.defines.insert(name.to_string(), value.to_string());
            }
            None => {
                self.defines.insert(spec.to_string(), "1".to_string());
            }
        }
    }

    fn resolve_include(&self, name: &str, current_dir: &Path) -> Option<PathBuf> {
        let candidate = current_dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
        for dir in &self.include_dirs {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
        None
    }

    fn process_file(&mut self, path: &Path, depth: usize) -> Result<(), String> {
        if depth > 16 {
            return Err(format!("include depth exceeded at {}", path.display()));
        }
        let bytes = fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        let text = String::from_utf8_lossy(&bytes);
        let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
        let dir = path.parent().unwrap_or_else(|| Path::new("."));

        for raw in text.lines() {
            let line = raw.trim_end_matches('\r');
            let trim = line.trim_start();
            if let Some(rest) = trim.strip_prefix("#define") {
                // `#define` must be followed by whitespace (or end) to be a directive.
                if rest.starts_with(char::is_whitespace) || rest.is_empty() {
                    self.define(rest.trim_start());
                }
                continue;
            }
            if let Some(rest) = trim.strip_prefix("#include") {
                let rest = rest.trim_start();
                let name = if let Some(r) = rest.strip_prefix('"') {
                    r.split('"').next()
                } else if let Some(r) = rest.strip_prefix('<') {
                    r.split('>').next()
                } else {
                    None
                };
                if let Some(name) = name {
                    let resolved = self.resolve_include(name, dir).ok_or_else(|| {
                        format!("cannot resolve include '{name}' from {}", path.display())
                    })?;
                    self.process_file(&resolved, depth + 1)?;
                }
                continue;
            }
            if trim.starts_with('#') {
                // Conditional blocks and pragmas are not interpreted by rc-pp.
                continue;
            }
            self.out.push_str(&self.expand(line));
            self.out.push('\n');
        }
        Ok(())
    }

    fn define(&mut self, rest: &str) {
        // Parse `NAME[(params)] value`. Function-like macros are stored with their
        // parameter list as part of the key so they never match a bare identifier;
        // only simple object-like macros are expected in manifest scripts.
        let Some(name_end) = rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')) else {
            self.defines.insert(rest.to_string(), String::new());
            return;
        };
        let name = &rest[..name_end];
        if name.is_empty() {
            return;
        }
        let after_name = &rest[name_end..];
        if after_name.starts_with('(') {
            // Function-like macro: ignore (not needed for rc manifests).
            return;
        }
        if !(after_name.starts_with(char::is_whitespace) || after_name.is_empty()) {
            return;
        }
        let value = after_name.trim();
        self.defines.insert(name.to_string(), value.to_string());
    }

    fn expand(&self, line: &str) -> String {
        let bytes = line.as_bytes();
        let mut out = String::with_capacity(line.len());
        let mut i = 0;
        let mut in_string = false;
        let mut in_quote = false;

        while i < bytes.len() {
            let c = bytes[i];
            if in_string {
                if c == b'\\' && i + 1 < bytes.len() {
                    out.push(c as char);
                    out.push(bytes[i + 1] as char);
                    i += 2;
                    continue;
                }
                if c == b'"' {
                    in_string = false;
                }
                out.push(c as char);
                i += 1;
                continue;
            }
            if in_quote {
                if c == b'\'' {
                    in_quote = false;
                }
                out.push(c as char);
                i += 1;
                continue;
            }
            if c == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
                break;
            }
            if c == b'"' {
                in_string = true;
                out.push('"');
                i += 1;
                continue;
            }
            if c == b'\'' {
                in_quote = true;
                out.push('\'');
                i += 1;
                continue;
            }
            if c.is_ascii_alphabetic() || c == b'_' {
                let start = i;
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                let word = &line[start..i];
                match self.defines.get(word) {
                    Some(value) => out.push_str(value),
                    None => out.push_str(word),
                }
                continue;
            }
            // Copy this byte; handle multi-byte UTF-8 by copying the char properly.
            if c < 0x80 {
                out.push(c as char);
                i += 1;
            } else {
                let ch = line[i..].chars().next().unwrap();
                out.push(ch);
                i += ch.len_utf8();
            }
        }
        out
    }
}
