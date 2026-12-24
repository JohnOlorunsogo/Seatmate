//! Registers the recorder with macOS, which then starts it at login and after a crash.

use anyhow::anyhow;
use objc2::rc::Retained;
use objc2_foundation::NSString;
use objc2_service_management::{SMAppService, SMAppServiceStatus};

fn recorder() -> Retained<SMAppService> {
    let plist = NSString::from_str(&format!("{}.plist", seatmate_proto::RECORDER_LABEL));
    // SAFETY: called from a normal process with a valid file name inside the app bundle.
    unsafe { SMAppService::agentServiceWithPlistName(&plist) }
}

pub fn register() -> anyhow::Result<()> {
    // SAFETY: `recorder` returns a valid agent service.
    unsafe { recorder().registerAndReturnError() }.map_err(|error| anyhow!("{error}"))
}

pub fn unregister() -> anyhow::Result<()> {
    // SAFETY: `recorder` returns a valid agent service.
    unsafe { recorder().unregisterAndReturnError() }.map_err(|error| anyhow!("{error}"))
}

/// The user turned the recorder off in System Settings, or has not allowed it yet.
pub fn needs_approval() -> bool {
    // SAFETY: `recorder` returns a valid agent service.
    unsafe { recorder().status() == SMAppServiceStatus::RequiresApproval }
}
