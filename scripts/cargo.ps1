# Usage: .\scripts\cargo.ps1 <cargo args...>
# (No param() block on purpose: keeps flags like -p / --release intact in $args.)

$repoRoot = Split-Path -Parent $PSScriptRoot

# Unit tests assert the source-language (Simplified Chinese) UI strings. Default
# test runs to that language so they do not depend on the host Windows display
# language (the English GitHub runner previously failed 59 localized tests).
# An explicit WIN_SHELL_LANG still overrides for localization checks.
if ($args.Count -gt 0 -and $args[0] -eq 'test' -and [string]::IsNullOrEmpty($env:WIN_SHELL_LANG)) {
    $env:WIN_SHELL_LANG = 'zh-CN'
}

# The workspace uses the Rust 1.100.1 GNU toolchain (see rust-toolchain.toml and the
# per-directory rustup override). `rustc --print sysroot` resolves the active
# toolchain honouring both.
# Capture the whole output first: piping straight into `Select-Object -First 1`
# can stop the pipeline early and leave $LASTEXITCODE unset on some PowerShell
# versions, which made this guard fail on fresh CI runners.
$rustcRaw = & rustc --print sysroot 2>&1
$rustcExit = $LASTEXITCODE
$sysroot = ($rustcRaw | Where-Object { $_.ToString().Trim() } | Select-Object -First 1)
if ($rustcExit -ne 0 -or -not $sysroot) {
    Write-Error "rustc not found; install the Rust GNU toolchain first. (exit=$rustcExit sysroot='$sysroot')"
    exit 1
}
$sysroot = $sysroot.ToString().Trim()
$selfContained = Join-Path $sysroot 'lib\rustlib\x86_64-pc-windows-gnu\bin\self-contained'
if ((Test-Path -LiteralPath $selfContained) -and ($env:PATH -notlike "*$selfContained*")) {
    $env:PATH = "$selfContained;$env:PATH"
}

# Rust 1.100 no longer recognises the rustup-bundled MinGW gcc when it is only
# resolved through PATH, so it does not add the self-contained `crt2.o`,
# `-nostartfiles` and `-L ...\lib\self-contained` flags (ld then fails to find
# dllcrt2.o / crtbegin.o / -lkernel32 ...). Pointing the linker at the absolute
# path of the bundled gcc restores that detection.
$mingwGcc = Join-Path $selfContained 'x86_64-w64-mingw32-gcc.exe'
if (Test-Path -LiteralPath $mingwGcc) {
    $env:CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER = $mingwGcc
}

# Rust 1.100's rust-mingw component no longer ships `as.exe` / `windres.exe`, but its
# `dlltool.exe` still spawns `as` and embed-resource still needs `windres`. The
# pre-installed 1.99.1 toolchain on this machine has the full binutils set, so use
# those tools as a PATH fallback (the 1.100.1 self-contained dir above still wins
# for dlltool/ld/gcc).
$fallbackBinutils = Join-Path $env:USERPROFILE '.rustup\toolchains\stable-x86_64-pc-windows-gnu\lib\rustlib\x86_64-pc-windows-gnu\bin\self-contained'
if ((Test-Path -LiteralPath $fallbackBinutils) -and ($fallbackBinutils -ne $selfContained) -and ($env:PATH -notlike "*$fallbackBinutils*")) {
    $env:PATH = "$selfContained;$fallbackBinutils;$env:PATH"
}

# `windres` (needed by embed-resource when building gpui on the GNU target) calls
# `gcc -E` to preprocess .rc files, but rustup's bundled gcc is only a linker
# driver. `tools\rc-pp` builds a tiny `gcc.exe` shim that preprocesses .rc files
# and forwards every other call to the real toolchain driver.
& cargo build -p rc-pp --quiet
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
$shimDir = Join-Path $repoRoot 'target\rc-pp-bin'
New-Item -ItemType Directory -Path $shimDir -Force | Out-Null
Copy-Item -LiteralPath (Join-Path $repoRoot 'target\debug\gcc.exe') -Destination (Join-Path $shimDir 'gcc.exe') -Force
if ($env:PATH -notlike "*$shimDir*") {
    $env:PATH = "$shimDir;$env:PATH"
}

# Precompiled gpui HLSL shader objects (see tools\shader-precompile). gpui's
# build script copies them instead of calling the Windows SDK's fxc.exe.
# On a clean checkout (no target\gpui-shaders yet) generate them automatically
# from the gpui_renderer_d3d11 source in the cargo registry cache.
$shadersDir = Join-Path $repoRoot 'target\gpui-shaders'
if (-not (Test-Path -LiteralPath (Join-Path $shadersDir 'quad_vs.cso')) -and -not $env:GPUI_SHADERS_DIR) {
    $cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
    $hlsl = $null

    # 1) Prefer sources already unpacked by cargo.
    $registrySrc = Join-Path $cargoHome 'registry\src'
    if (Test-Path -LiteralPath $registrySrc) {
        $rendererDir = Get-ChildItem -LiteralPath $registrySrc -Recurse -Directory -Filter 'gpui_renderer_d3d11-*' -ErrorAction SilentlyContinue |
            Sort-Object Name -Descending | Select-Object -First 1
        if ($rendererDir) {
            $candidate = Join-Path $rendererDir.FullName 'src\shaders.hlsl'
            if (Test-Path -LiteralPath $candidate) { $hlsl = $candidate }
        }
    }

    # 2) Fresh CI runs (restored cargo cache, nothing unpacked yet) only have the
    #    .crate archive; read shaders.hlsl straight out of it.
    if (-not $hlsl) {
        $registryCache = Join-Path $cargoHome 'registry\cache'
        $crate = $null
        if (Test-Path -LiteralPath $registryCache) {
            $crate = Get-ChildItem -LiteralPath $registryCache -Recurse -Filter 'gpui_renderer_d3d11-*.crate' -ErrorAction SilentlyContinue |
                Sort-Object Name -Descending | Select-Object -First 1
        }
        if ($crate) {
            $extractDir = Join-Path $repoRoot 'target\gpui-shaders-src'
            New-Item -ItemType Directory -Path $extractDir -Force | Out-Null
            $stem = [IO.Path]::GetFileNameWithoutExtension($crate.Name)
            & tar.exe -xzf $crate.FullName -C $extractDir "$stem/src/shaders.hlsl"
            if ($LASTEXITCODE -eq 0) {
                $candidate = Join-Path $extractDir (Join-Path $stem 'src\shaders.hlsl')
                if (Test-Path -LiteralPath $candidate) { $hlsl = $candidate }
            }
        }
    }

    if ($hlsl) {
        & cargo run -p shader-precompile --quiet -- $hlsl $shadersDir
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    } else {
        Write-Warning 'gpui_renderer_d3d11 shaders.hlsl not found; run cargo fetch once and rebuild'
    }
}
if ((Test-Path -LiteralPath (Join-Path $shadersDir 'quad_vs.cso')) -and -not $env:GPUI_SHADERS_DIR) {
    $env:GPUI_SHADERS_DIR = $shadersDir
}

cargo @args
exit $LASTEXITCODE