//! Launch policy and local console for the Windows OpenVMM frontend.
use clap::Parser;
use std::path::{Path, PathBuf};

pub mod diagnostics;
#[cfg(any(windows, test))]
mod library;

pub const APP_NAME: &str = "PVMM";
#[cfg(windows)]
pub mod display;
#[cfg(windows)]
pub mod launcher;

#[derive(Debug, Clone, Parser)]
#[command(
    name = "pvmm",
    about = "Start one disposable UEFI guest. CLI sessions discard changes unless saved. Run without arguments for the GUI."
)]
pub struct Launch {
    /// Ask whether to keep disk changes when the GUI session ends.
    #[arg(long = "gui-session", hide = true, conflicts_with = "save")]
    pub ask_on_exit: bool,
    #[arg(long, hide = true, requires = "ask_on_exit")]
    pub auto_discard: bool,
    /// Enable a temporary TPM 2.0 and Windows Secure Boot. TPM keys are lost on exit.
    #[arg(long)]
    pub windows11: bool,
    /// Local boot image (.iso or .vhdx)
    pub image: PathBuf,
    /// Send one Space to the ISO guest this many milliseconds after resume (100-5000)
    #[arg(long, value_parser = clap::value_parser!(u32).range(100..=5000))]
    pub boot_key_ms: Option<u32>,
    /// Load disk changes from a trusted .pvmm file
    #[arg(long)]
    pub restore: Option<PathBuf>,
    /// Write a new disk snapshot on guest shutdown
    #[arg(long)]
    pub save: Option<PathBuf>,
    #[arg(long, default_value_t = 2, value_parser = clap::value_parser!(u32).range(1..=64))]
    pub cpus: u32,
    /// Guest RAM in MiB (additional host memory is used for disk changes)
    #[arg(long, default_value_t = 4096, value_parser = clap::value_parser!(u32).range(256..=1048576))]
    pub memory: u32,
    /// Attach a user-mode NAT adapter
    #[arg(long)]
    pub network: bool,
    /// Save startup details, OpenVMM logs and panic backtraces in the current directory
    #[arg(long)]
    pub debug: bool,
}

#[derive(Debug, PartialEq)]
pub enum Boot {
    Dvd,
    Overlay,
}

impl Launch {
    #[cfg(any(windows, test))]
    fn session_args(&self) -> Vec<std::ffi::OsString> {
        let mut args = vec![
            "--gui-session".into(),
            "--cpus".into(),
            self.cpus.to_string().into(),
            "--memory".into(),
            self.memory.to_string().into(),
        ];
        if self.auto_discard {
            args.push("--auto-discard".into());
        }
        if self.windows11 {
            args.push("--windows11".into());
        }
        if self.network {
            args.push("--network".into());
        }
        if let Some(ms) = self.boot_key_ms {
            args.extend(["--boot-key-ms".into(), ms.to_string().into()]);
        }
        if let Some(path) = &self.restore {
            args.extend(["--restore".into(), path.as_os_str().to_owned()]);
        }
        args.extend(["--".into(), self.image.as_os_str().to_owned()]);
        args
    }

    pub fn boot(&self) -> Result<Boot, &'static str> {
        match self.image.extension().and_then(|s| s.to_str()) {
            Some(s) if s.eq_ignore_ascii_case("iso") => Ok(Boot::Dvd),
            Some(s) if s.eq_ignore_ascii_case("vhdx") && self.boot_key_ms.is_some() => {
                Err("--boot-key-ms requires an ISO")
            }
            Some(s) if s.eq_ignore_ascii_case("vhdx") => Ok(Boot::Overlay),
            _ => Err("expected an ISO or VHDX image"),
        }
    }
}

pub fn firmware(exe: &Path) -> PathBuf {
    exe.with_file_name("MSVM.fd")
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Input {
    Key { code: u16, down: bool },
    Pointer { buttons: u8, x: u16, y: u16 },
}

#[cfg(any(windows, test))]
fn scan_code(bits: isize) -> u16 {
    let code = ((bits >> 16) & 0xff) as u16;
    if bits & (1 << 24) != 0 {
        code | 0xe000
    } else {
        code
    }
}

#[cfg(any(windows, test))]
fn absolute(pixel: i32, size: i32) -> u16 {
    let last = (size - 1).max(1);
    (i64::from(pixel.clamp(0, last)) * 0x7fff / i64::from(last)) as u16
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launcher_session_preserves_arguments() {
        let mut vm = Launch::try_parse_from([
            "pvmm",
            "--windows11",
            "--boot-key-ms",
            "1500",
            "--network",
            "--cpus",
            "4",
            "--memory",
            "8192",
            "--restore",
            "C:/Images/hello world.pvmm",
            "C:/Images/live, test.iso",
        ])
        .unwrap();
        vm.auto_discard = true;
        let next = Launch::try_parse_from(std::iter::once("pvmm".into()).chain(vm.session_args()))
            .unwrap();
        assert!(
            next.windows11
                && next.auto_discard
                && next.ask_on_exit
                && next.network
                && next.save.is_none()
        );
        assert_eq!(
            (next.cpus, next.memory, next.boot_key_ms),
            (4, 8192, Some(1500))
        );
        assert_eq!((next.image, next.restore), (vm.image, vm.restore));
    }

    #[test]
    fn defaults_are_isolated() {
        let vm = Launch::try_parse_from(["pvmm", "test.VHDX"]).unwrap();
        assert_eq!(vm.boot(), Ok(Boot::Overlay));
        assert!(!vm.network && !vm.debug && !vm.ask_on_exit);
        assert_eq!((vm.cpus, vm.memory), (2, 4096));
    }

    #[test]
    fn path_is_data() {
        let path = r"C:\vm files\test-🧪,ro;create=8G.iso";
        let vm =
            Launch::try_parse_from(["pvmm", path, "--network", "--cpus", "4", "--memory", "2048"])
                .unwrap();
        assert_eq!(vm.image, Path::new(path));
        assert_eq!(vm.boot(), Ok(Boot::Dvd));
        assert!(vm.network);
        assert_eq!((vm.cpus, vm.memory), (4, 2048));
    }

    #[test]
    fn reject_invalid_arguments() {
        for option in [
            ["--cpus", "0"],
            ["--memory", "-1"],
            ["--disk", "file:foo"],
            ["--memory", "64"],
        ] {
            assert!(Launch::try_parse_from(["pvmm", "a.iso", option[0], option[1]]).is_err());
        }
        assert!(
            Launch::try_parse_from(["pvmm", "a.raw"])
                .unwrap()
                .boot()
                .is_err()
        );
    }

    #[test]
    fn debug_is_independent_of_network() {
        let vm = Launch::try_parse_from(["pvmm", "--debug", "a.iso"]).unwrap();
        assert!(vm.debug && !vm.network);
    }

    #[test]
    fn boot_key_is_opt_in_and_iso_only() {
        assert_eq!(
            Launch::try_parse_from(["pvmm", "boot.iso"])
                .unwrap()
                .boot_key_ms,
            None
        );
        for ms in ["0", "99", "5001"] {
            assert!(Launch::try_parse_from(["pvmm", "boot.iso", "--boot-key-ms", ms]).is_err());
        }
        let mut launch =
            Launch::try_parse_from(["pvmm", "boot.iso", "--boot-key-ms", "1500"]).unwrap();
        assert_eq!(launch.boot(), Ok(Boot::Dvd));
        assert_eq!(launch.boot_key_ms, Some(1500));
        launch.image = "base.vhdx".into();
        assert!(launch.boot().is_err());
        assert_eq!(scan_code(0x00390001), 0x39);
    }

    #[test]
    fn translate_input() {
        assert_eq!(scan_code(0x014d0001), 0xe04d);
        assert_eq!(scan_code(0x001e0001), 0x1e);
        assert_eq!(absolute(-1, 640), 0);
        assert_eq!(absolute(639, 640), 0x7fff);
        assert_eq!(absolute(320, 641), 0x3fff);
        assert_eq!(absolute(0, 0), 0);
    }
}
