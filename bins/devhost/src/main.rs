//! Stand-in for the desktop app until milestone 5. It registers the recorder with launchd the
//! way the real app will, then waits to be killed.

use anyhow::{anyhow, bail};
use objc2_foundation::NSString;
use objc2_service_management::{SMAppService, SMAppServiceStatus};

fn main() -> anyhow::Result<()> {
    let plist = NSString::from_str(&format!("{}.plist", seatmate_proto::RECORDER_LABEL));
    // SAFETY: called from a normal process with a valid file name inside the app bundle.
    let service = unsafe { SMAppService::agentServiceWithPlistName(&plist) };
    match std::env::args().nth(1).as_deref() {
        Some("unregister") => {
            // SAFETY: `service` is a valid agent service.
            unsafe { service.unregisterAndReturnError() }.map_err(|e| anyhow!("{e}"))?;
            println!("unregistered");
        }
        Some("status") => println!("{}", describe(&service)),
        None | Some("run") => {
            // SAFETY: `service` is a valid agent service.
            unsafe { service.registerAndReturnError() }.map_err(|e| anyhow!("{e}"))?;
            println!("{}", describe(&service));
            loop {
                std::thread::park();
            }
        }
        Some(other) => bail!("unknown command {other}: use run, status or unregister"),
    }
    Ok(())
}

fn describe(service: &SMAppService) -> &'static str {
    // SAFETY: `service` is a valid agent service.
    match unsafe { service.status() } {
        SMAppServiceStatus::Enabled => "enabled",
        SMAppServiceStatus::RequiresApproval => {
            "waiting for approval in System Settings > General > Login Items"
        }
        SMAppServiceStatus::NotRegistered => "not registered",
        SMAppServiceStatus::NotFound => "recorder not found in the app bundle",
        _ => "unknown",
    }
}
