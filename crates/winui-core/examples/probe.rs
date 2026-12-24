//! Prints the detected material capabilities and resolved policy for this session.
//! Run with: `.\scripts\cargo.ps1 run -p winui-core --example probe`

fn main() {
    let policy = winui_core::MaterialPolicy::detect();
    let palette = winui_core::ShellPalette::for_mode(policy.mode);
    println!("caps: {:#?}", policy.caps);
    println!(
        "mode: {:?}, backdrop: {:?}, mica_supported: {}",
        policy.mode,
        policy.backdrop,
        policy.caps.mica_supported()
    );
    println!("fallback_reasons: {:?}", policy.caps.fallback_reasons());
    println!(
        "palette: accent=#{:06x} card={:?} border={:?}",
        palette.accent, palette.card, palette.border
    );
}
