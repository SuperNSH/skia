#[cfg(target_os = "android")]
use std::{
    fs,
    path::{Path, PathBuf},
    sync::OnceLock,
    time::Instant,
};

const QUALCOMM: u32 = 0x5143;
const LAST_DISTRUSTED_UNREAD_DRIVER: u32 = 0x8014_b000;
const VERSION_PREFIX: &[u8] = b"EV031.";
const COMPILER_LIBRARY: &str = "libllvm-glnext.so";

#[cfg(target_os = "android")]
const VENDOR_LIBRARIES: &str = if cfg!(target_pointer_width = "64") { "/vendor/lib64" } else { "/vendor/lib" };

#[cfg(target_os = "android")]
pub(crate) fn compiles_no_shader(vendor: u32, device: u32, driver: u32) -> bool {
    static VERDICT: OnceLock<bool> = OnceLock::new();
    is_adreno_5xx(vendor, device) && *VERDICT.get_or_init(|| read_and_judge(driver))
}

#[cfg(target_os = "android")]
fn read_and_judge(driver: u32) -> bool {
    let started = Instant::now();
    let maps = fs::read_to_string("/proc/self/maps").unwrap_or_default();
    let in_driver = mapped(&maps, is_vulkan_driver)
        .map(PathBuf::from)
        .or_else(installed_vulkan_driver)
        .and_then(|library| version_in(&library));
    let in_compiler = match mapped(&maps, is_compiler_library) {
        Some(library) => version_in(Path::new(library)),
        None => version_in(&Path::new(VENDOR_LIBRARIES).join(COMPILER_LIBRARY)),
    };
    let mixed = is_broken(driver, in_driver.as_deref(), in_compiler.as_deref());
    log::log!(
        if mixed { log::Level::Warn } else { log::Level::Info },
        "Adreno 5xx driver {driver:#x}: shader compiler in the Vulkan driver {}, in {COMPILER_LIBRARY} {}, read in {} ms",
        in_driver.as_deref().unwrap_or("unreadable"),
        in_compiler.as_deref().unwrap_or("unreadable"),
        started.elapsed().as_millis(),
    );
    mixed
}

#[cfg(target_os = "android")]
fn installed_vulkan_driver() -> Option<PathBuf> {
    fs::read_dir(Path::new(VENDOR_LIBRARIES).join("hw"))
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .find(|path| path.to_str().is_some_and(is_vulkan_driver))
}

#[cfg(target_os = "android")]
fn version_in(library: &Path) -> Option<String> {
    compiler_version(&fs::read(library).ok()?)
}

fn is_adreno_5xx(vendor: u32, device: u32) -> bool {
    vendor == QUALCOMM && device >> 24 == 5
}

// why: a custom ROM can ship an older Vulkan driver beside a newer compiler library, and then creating any pipeline never returns (Adreno 540, LineageOS 22.2).
fn is_broken(driver: u32, in_driver: Option<&str>, in_compiler: Option<&str>) -> bool {
    match (in_driver, in_compiler) {
        (Some(built_with), Some(loads)) => built_with != loads,
        _ => driver <= LAST_DISTRUSTED_UNREAD_DRIVER,
    }
}

fn compiler_version(library: &[u8]) -> Option<String> {
    library.windows(VERSION_PREFIX.len()).enumerate().filter(|(_, window)| *window == VERSION_PREFIX).find_map(
        |(at, _)| {
            let rest = &library[at + VERSION_PREFIX.len()..];
            rest.first().filter(|byte| byte.is_ascii_digit())?;
            let digits = rest.iter().take_while(|&&byte| byte.is_ascii_digit() || byte == b'.');
            let version: String = VERSION_PREFIX.iter().chain(digits).map(|&byte| char::from(byte)).collect();
            Some(version.trim_end_matches('.').to_owned())
        },
    )
}

fn mapped(maps: &str, wanted: fn(&str) -> bool) -> Option<&str> {
    maps.lines().filter_map(|line| line.find('/').map(|at| &line[at..])).find(|path| wanted(path))
}

fn is_vulkan_driver(path: &str) -> bool {
    path.rsplit_once('/').is_some_and(|(folder, name)| {
        folder.contains("/vendor/") && folder.ends_with("/hw") && name.starts_with("vulkan.") && name.ends_with(".so")
    })
}

fn is_compiler_library(path: &str) -> bool {
    path.rsplit_once('/').is_some_and(|(_, name)| name == COMPILER_LIBRARY)
}

#[cfg(test)]
mod tests {
    use super::*;

    const OLD: u32 = 0x8014_b000;
    const NEWER: u32 = 0x8014_b001;
    const EARLY: &str = "EV031.25.03.02";
    const LATE: &str = "EV031.27.05.01";

    #[test]
    fn matching_compiler_versions_keep_vulkan() {
        assert!(!is_broken(OLD, Some(EARLY), Some(EARLY)));
        assert!(!is_broken(NEWER, Some(LATE), Some(LATE)));
    }

    #[test]
    fn different_compiler_versions_do_not_keep_vulkan() {
        assert!(is_broken(OLD, Some(EARLY), Some(LATE)));
        assert!(is_broken(NEWER, Some(LATE), Some(EARLY)));
    }

    #[test]
    fn unreadable_versions_follow_the_driver_version() {
        for (in_driver, in_compiler) in [(None, Some(LATE)), (Some(EARLY), None), (None, None)] {
            assert!(is_broken(OLD, in_driver, in_compiler));
            assert!(!is_broken(NEWER, in_driver, in_compiler));
        }
    }

    #[test]
    fn only_adreno_5xx_is_suspect() {
        assert!(is_adreno_5xx(0x5143, 0x0500_0000));
        assert!(is_adreno_5xx(0x5143, 0x05ff_ffff));
        assert!(!is_adreno_5xx(0x5143, 0x0403_0002));
        assert!(!is_adreno_5xx(0x5143, 0x0601_0001));
        assert!(!is_adreno_5xx(0x13b5, 0x0504_0001));
    }

    #[test]
    fn the_compiler_version_is_the_first_prefix_with_digits() {
        let library = b"\x7fELF\0EV031.%02d\0Shader Compiler Version : EV031.25.03.02.\0EV031.27.05.01";
        assert_eq!(compiler_version(library).as_deref(), Some(EARLY));
        assert_eq!(compiler_version(b"\0EV031.27").as_deref(), Some("EV031.27"));
        assert_eq!(compiler_version(b"EV031."), None);
        assert_eq!(compiler_version(b"EV030.25.03.02"), None);
    }

    #[test]
    fn both_libraries_are_found_in_the_process_maps() {
        let maps = "\
7000-8000 r-xp 00000000 fd:00 11 /data/app/demo/lib/arm64/vulkan.layer.so
8000-9000 r-xp 00000000 fd:00 12 /vendor/lib64/hw/vulkan.msm8998.so
9000-a000 rw-p 00000000 00:00 0 [anon:.bss]
a000-b000 r-xp 00000000 fd:00 13 /vendor/lib64/libllvm-glnext.so
";
        assert_eq!(mapped(maps, is_vulkan_driver), Some("/vendor/lib64/hw/vulkan.msm8998.so"));
        assert_eq!(mapped(maps, is_compiler_library), Some("/vendor/lib64/libllvm-glnext.so"));
        assert_eq!(mapped("", is_vulkan_driver), None);
    }
}
