fn main() {
    // The screens are embedded in the program. An empty folder is enough to compile and test the
    // Rust side; `cargo xtask bundle` and `npm run build` fill it.
    let screens = std::path::Path::new("../dist");
    if !screens.exists() {
        println!("cargo::warning=the window will be empty: run `npm run build` in apps/desktop");
        std::fs::create_dir_all(screens).expect("cannot create apps/desktop/dist");
    }
    tauri_build::build();
}
