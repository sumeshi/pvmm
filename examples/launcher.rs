//! Preview the actual launcher without building OpenVMM or starting a guest.
#[cfg(windows)]
fn main() -> std::io::Result<()> {
    pvmm::launcher::preview()
}
#[cfg(not(windows))]
fn main() {
    eprintln!("Run this example on Windows 11.");
}
