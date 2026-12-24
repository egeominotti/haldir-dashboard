//! The interface is built separately (`ui/`). An empty folder lets the crate compile without it.

fn main() -> std::io::Result<()> {
    println!("cargo::rerun-if-changed=ui/dist");
    std::fs::create_dir_all("ui/dist")
}
