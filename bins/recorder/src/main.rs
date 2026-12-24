use std::sync::Arc;

use seatmate_capture::{start_mic, start_system};
use seatmate_recorder::{Config, DiskLimits};

fn main() -> anyhow::Result<()> {
    seatmate_recorder::run(Config {
        data_dir: seatmate_proto::data_dir()?,
        mic: Arc::new(|| Ok(Box::new(start_mic()?))),
        system: Arc::new(|| Ok(Box::new(start_system()?))),
        disk: DiskLimits::default(),
    })
}
