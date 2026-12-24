fn main() -> anyhow::Result<()> {
    // For removing Seatmate: macOS keeps starting the recorder at login until this is done.
    if std::env::args().nth(1).as_deref() == Some("--unregister-recorder") {
        return seatmate_desktop::unregister_recorder();
    }
    seatmate_desktop::run()
}
