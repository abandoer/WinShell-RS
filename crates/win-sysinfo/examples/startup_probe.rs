use win_sysinfo::list_startup_apps;

fn main() {
    let apps = list_startup_apps();
    println!("TOTAL={}", apps.len());
    for app in &apps {
        println!(
            "NAME=[{}] | ENABLED={} | LOC=[{}] | PUB=[{}] | CMD=[{}]",
            app.name, app.enabled, app.location, app.publisher, app.command
        );
    }
}
