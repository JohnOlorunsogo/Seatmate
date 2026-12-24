//! The real recorder with simulated devices, for tests that kill it. Disk limits come from the
//! environment, in bytes.

use std::sync::Arc;

use seatmate_capture::fake::FakeDevice;
use seatmate_capture::host_now_ns;
use seatmate_recorder::{Config, DiskLimits, OpenSource};

fn main() -> anyhow::Result<()> {
    let limit = |name| std::env::var(name).ok().and_then(|value| value.parse().ok()).unwrap_or(0);
    seatmate_recorder::run(Config {
        data_dir: seatmate_proto::data_dir()?,
        mic: device(44_100, 80.0),
        system: device(48_000, -40.0),
        disk: DiskLimits { warn_below: limit("WARN_BELOW"), stop_below: limit("STOP_BELOW") },
    })
}

fn device(sample_rate: u32, drift_ppm: f64) -> OpenSource {
    let device = FakeDevice::new(sample_rate, Arc::new(host_now_ns));
    device.set(|settings| settings.drift_ppm = drift_ppm);
    Arc::new(move || Ok(Box::new(device.open()?)))
}
