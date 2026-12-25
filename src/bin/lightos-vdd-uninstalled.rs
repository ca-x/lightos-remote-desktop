// Windows removal-only runtime for PC installers using the v2 manifest.
fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("--version") => println!("Lazycat Remote 0.0.0-uninstalled"),
        Some("permissions") => {
            #[cfg(windows)]
            lightos_remote_desktop::platform::windows_vdd::removal_probe();
            println!(r#"{{"screen":"denied","input":"denied","can_start":false}}"#);
        }
        #[cfg(windows)]
        Some("cleanup-virtual-display") => {
            lightos_remote_desktop::platform::windows_vdd::removal_worker()
        }
        #[cfg(windows)]
        Some("remove-owned-virtual-display") => {
            if let Err(error) = lightos_remote_desktop::platform::windows_vdd::elevated_removal() {
                eprintln!("{error:#}");
                std::process::exit(1);
            }
        }
        _ => std::process::exit(1),
    }
}
