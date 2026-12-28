fn main() {
    println!("cargo::rerun-if-env-changed=COPYRA_DIST");
    let dir = std::env::var("COPYRA_DIST")
        .unwrap_or_else(|_| concat!(env!("CARGO_MANIFEST_DIR"), r"\..\..\target\release").into());
    for name in ["copyra-gui.exe", "copyra.exe"] {
        println!(r"cargo::rerun-if-changed={dir}\{name}");
    }
    println!("cargo::rustc-env=COPYRA_DIST={dir}");
}
