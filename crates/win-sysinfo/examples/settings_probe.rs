fn main() {
    let mode = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "activate".to_string());
    let id_owned = std::env::args().nth(2);
    let id = id_owned.as_deref().unwrap_or(
        "windows.immersivecontrolpanel_cw5n1h2txyewy!microsoft.windows.immersivecontrolpanel",
    );
    let t = std::time::Instant::now();
    let r = if mode == "open" {
        win_sysinfo::open_path(std::path::Path::new("ms-settings:"))
    } else if mode == "mta" {
        let id_w = windows::core::HSTRING::from(id);
        unsafe {
            use windows::Win32::System::Com::{
                CLSCTX_LOCAL_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
            };
            let co = CoInitializeEx(None, COINIT_MULTITHREADED);
            let res = (|| -> windows::core::Result<u32> {
                let mgr: windows::Win32::UI::Shell::IApplicationActivationManager =
                    CoCreateInstance(
                        &windows::Win32::UI::Shell::ApplicationActivationManager,
                        None,
                        CLSCTX_LOCAL_SERVER,
                    )?;
                mgr.ActivateApplication(
                    windows::core::PCWSTR(id_w.as_ptr()),
                    windows::core::PCWSTR::null(),
                    windows::Win32::UI::Shell::AO_NONE,
                )?;
                Ok(0u32)
            })();
            if co.is_ok() {
                windows::Win32::System::Com::CoUninitialize();
            }
            res.map(|_| ()).map_err(|err| err.code().0 as u32)
        }
    } else {
        win_sysinfo::activate_packaged_app(id).map(|_| ())
    };
    println!("{mode}: {:?} in {:?}", r, t.elapsed());
}
