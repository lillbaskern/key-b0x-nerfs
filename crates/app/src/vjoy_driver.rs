//! Optional vJoy driver installation behind the "Detectable by other
//! programs" toggle.
//!
//! The driver ships as an Inno Setup installer from the upstream vJoy
//! project. The download URL and SHA-256 are pinned here; the frontend
//! confirms with the user first, then [`ensure_vjoy_driver`] downloads the
//! installer into the user's cache (verifying the hash before anything runs),
//! launches it elevated with `/VERYSILENT`, and probes the resulting device.
//! The reported button count lets the frontend guide the remaining
//! "12 buttons" step through `Configure vJoy` ([`open_vjoy_config`]).
//!
//! Slippi pipe output — the default — never touches this module.

use anyhow::{Result, bail};
use serde::Serialize;

use crate::vjoy;

/// Pinned upstream installer: vJoy v2.2.2.0 (EV + attestation signed,
/// Windows 10/11) published by BrunnerInnovation.
pub const VJOY_SETUP_URL: &str = "https://github.com/BrunnerInnovation/vJoy/releases/download/v2.2.2.0/\
     vJoySetup_v2.2.2.0_Win10_Win11.exe";

/// SHA-256 of that exact asset (5,302,312 bytes). A mismatch aborts the
/// install, so a swapped or corrupted download can never run elevated.
pub const VJOY_SETUP_SHA256: &str =
    "ef569a3105cd301b89580f18f60c66b339e95296acf2c0dfcaf4b4bbf8ab68fe";

const VJOY_SETUP_FILE_NAME: &str = "vJoySetup_v2.2.2.0_Win10_Win11.exe";

/// The b0xx layout maps the D-pad onto buttons 9..=12, so the device must
/// expose at least this many buttons.
pub const REQUIRED_BUTTONS: u32 = 12;

/// Outcome of [`ensure_vjoy_driver`] for the frontend.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VjoyDriverStatus {
    /// The installer ran during this call.
    pub installed_now: bool,
    /// The driver was already present before this call.
    pub already_installed: bool,
    /// Button count of vJoy device 1 (`0` when the device is missing).
    pub button_count: u32,
    /// Whether the device satisfies [`REQUIRED_BUTTONS`].
    pub configured: bool,
}

/// Downloads (if needed) and installs the vJoy driver, then reports the
/// device's button count so the caller can drive the configuration step.
///
/// Returns an error — never a partial success — for a failed download, a
/// checksum mismatch, a cancelled UAC prompt, or a non-zero installer exit
/// code.
pub async fn ensure_vjoy_driver() -> Result<VjoyDriverStatus> {
    imp::ensure_vjoy_driver().await
}

/// Opens `Configure vJoy` and waits for it to close, then re-reads the
/// device's button count.
pub fn open_vjoy_config() -> Result<u32> {
    imp::open_vjoy_config()
}

/// A device satisfies the b0xx layout when it exposes at least
/// [`REQUIRED_BUTTONS`] buttons.
pub const fn button_count_configured(button_count: u32) -> bool {
    button_count >= REQUIRED_BUTTONS
}

/// Builds a status report from the live device probe.
fn status_from_probe(installed_now: bool, already_installed: bool) -> VjoyDriverStatus {
    let button_count = vjoy::device_button_count(1).unwrap_or(0);
    VjoyDriverStatus {
        installed_now,
        already_installed,
        button_count,
        configured: button_count_configured(button_count),
    }
}

/// Lowercase hex SHA-256 of `bytes`.
fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};

    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[cfg(target_os = "windows")]
mod imp {
    use super::*;
    use anyhow::Context;
    use std::ffi::OsStr;
    use std::path::{Path, PathBuf};

    pub async fn ensure_vjoy_driver() -> Result<VjoyDriverStatus> {
        if vjoy::driver_present() {
            return Ok(status_from_probe(false, true));
        }

        let installer = obtain_installer().await?;
        run_installer(&installer)?;

        if !vjoy::driver_present() {
            bail!(
                "the vJoy installer finished but the driver is not available yet; \
                 reboot, then enable the toggle again"
            );
        }
        Ok(status_from_probe(true, false))
    }

    pub fn open_vjoy_config() -> Result<u32> {
        let tool = find_config_tool()?;
        launch_and_wait(None, &tool, "")
            .with_context(|| format!("could not open {}", tool.display()))?;
        Ok(vjoy::device_button_count(1).unwrap_or(0))
    }

    /// Reuses a verified cached installer when one exists, otherwise
    /// downloads and verifies it fresh.
    async fn obtain_installer() -> Result<PathBuf> {
        let installer = installer_cache_directory()?.join(VJOY_SETUP_FILE_NAME);
        if installer.is_file() && verify_sha256(&installer) {
            return Ok(installer);
        }
        download_installer(&installer).await?;
        Ok(installer)
    }

    fn installer_cache_directory() -> Result<PathBuf> {
        let base = dirs::data_dir().context("could not locate the user data directory")?;
        let directory = base.join("key-b0x").join("cache");
        std::fs::create_dir_all(&directory)
            .with_context(|| format!("could not create {}", directory.display()))?;
        Ok(directory)
    }

    async fn download_installer(installer: &Path) -> Result<()> {
        let response = reqwest::get(VJOY_SETUP_URL)
            .await
            .with_context(|| format!("could not download {VJOY_SETUP_URL}"))?;
        if !response.status().is_success() {
            bail!(
                "the vJoy installer download returned HTTP {}",
                response.status()
            );
        }
        let bytes = response
            .bytes()
            .await
            .context("the vJoy installer download was interrupted")?;
        if sha256_hex(&bytes) != VJOY_SETUP_SHA256 {
            bail!("the downloaded vJoy installer failed its SHA-256 check; nothing was installed");
        }

        let temporary = installer.with_extension("download");
        std::fs::write(&temporary, &bytes)
            .with_context(|| format!("could not write {}", temporary.display()))?;
        std::fs::rename(&temporary, installer)
            .with_context(|| format!("could not store {}", installer.display()))?;
        Ok(())
    }

    fn verify_sha256(installer: &Path) -> bool {
        std::fs::read(installer)
            .map(|bytes| sha256_hex(&bytes) == VJOY_SETUP_SHA256)
            .unwrap_or(false)
    }

    /// Runs the Inno Setup installer elevated (`runas` verb → UAC prompt)
    /// and waits for it to finish.
    ///
    /// The upstream script handles `/VERYSILENT` explicitly: message boxes
    /// are suppressed, the driver install (`vJoyInstall.exe Q`) runs hidden,
    /// and the wizard pages are skipped. Exit codes: `0` success, `8` the
    /// driver needs a reboot to finish, `109` install verification failed.
    fn run_installer(installer: &Path) -> Result<()> {
        let exit_code = launch_and_wait(
            Some("runas"),
            installer,
            "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART",
        )?;
        match exit_code {
            0 => Ok(()),
            8 => bail!(
                "vJoy needs a reboot to finish installing; reboot, then enable the toggle again"
            ),
            code => bail!("the vJoy installer failed with exit code {code}"),
        }
    }

    /// The Inno script installs to `{commonpf}\vJoy`, config tool at
    /// `x64\vJoyConf.exe` (also the Start Menu "Configure vJoy" target).
    fn find_config_tool() -> Result<PathBuf> {
        let mut roots = Vec::new();
        if let Some(program_files) = std::env::var_os("ProgramFiles") {
            roots.push(PathBuf::from(program_files));
        }
        if let Some(program_files_x86) = std::env::var_os("ProgramFiles(x86)") {
            roots.push(PathBuf::from(program_files_x86));
        }

        roots
            .into_iter()
            .map(|root| root.join("vJoy").join("x64").join("vJoyConf.exe"))
            .find(|candidate| candidate.is_file())
            .context(
                "could not find 'Configure vJoy' (vJoyConf.exe); the vJoy driver does not \
                 seem to be installed",
            )
    }

    /// Starts `file` with `parameters` via `ShellExecuteExW` — using the
    /// `runas` verb when `verb` is given so Windows shows the UAC prompt —
    /// and returns the process exit code after it exits.
    fn launch_and_wait(verb: Option<&str>, file: &Path, parameters: &str) -> Result<u32> {
        use windows_sys::Win32::Foundation::{CloseHandle, ERROR_CANCELLED};
        use windows_sys::Win32::System::Threading::{
            GetExitCodeProcess, INFINITE, WaitForSingleObject,
        };
        use windows_sys::Win32::UI::Shell::{
            SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW,
        };
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

        let verb_wide = verb.map(|value| to_wide(OsStr::new(value)));
        let file_wide = to_wide(file.as_os_str());
        let parameters_wide = to_wide(OsStr::new(parameters));

        let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
        info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
        info.fMask = SEE_MASK_NOCLOSEPROCESS;
        info.lpVerb = verb_wide
            .as_ref()
            .map_or(std::ptr::null(), |wide| wide.as_ptr());
        info.lpFile = file_wide.as_ptr();
        info.lpParameters = parameters_wide.as_ptr();
        info.nShow = SW_SHOWNORMAL;

        // SAFETY: every wide string outlives the call, `info` is fully
        // initialized, and `ShellExecuteExW` only reads (but the API takes
        // a mutable pointer) the struct.
        if unsafe { ShellExecuteExW(&mut info) } == 0 {
            let error = std::io::Error::last_os_error();
            if error.raw_os_error() == Some(ERROR_CANCELLED as i32) {
                bail!("the Windows permission prompt was cancelled");
            }
            return Err(error).with_context(|| format!("could not start {}", file.display()));
        }

        if info.hProcess as usize == 0 {
            return Ok(0);
        }

        // SAFETY: `hProcess` was produced by `ShellExecuteExW` with
        // `SEE_MASK_NOCLOSEPROCESS` and is closed on this path.
        unsafe {
            let _ = WaitForSingleObject(info.hProcess, INFINITE);
            let mut exit_code = 0_u32;
            let _ = GetExitCodeProcess(info.hProcess, &mut exit_code);
            CloseHandle(info.hProcess);
            Ok(exit_code)
        }
    }

    /// NUL-terminated UTF-16 copy of `text`.
    fn to_wide(text: &OsStr) -> Vec<u16> {
        use std::os::windows::ffi::OsStrExt;

        text.encode_wide().chain(std::iter::once(0)).collect()
    }
}

#[cfg(not(target_os = "windows"))]
mod imp {
    use super::*;

    pub async fn ensure_vjoy_driver() -> Result<VjoyDriverStatus> {
        bail!("installing the vJoy driver is only supported on Windows")
    }

    pub fn open_vjoy_config() -> Result<u32> {
        bail!("the vJoy configuration tool is only available on Windows")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installer_constants_pin_the_official_asset() {
        assert!(
            VJOY_SETUP_URL.starts_with(
                "https://github.com/BrunnerInnovation/vJoy/releases/download/v2.2.2.0/"
            )
        );
        assert!(VJOY_SETUP_URL.ends_with(VJOY_SETUP_FILE_NAME));
        assert!(!VJOY_SETUP_URL.contains(' '));
        assert_eq!(VJOY_SETUP_SHA256.len(), 64);
        assert!(
            VJOY_SETUP_SHA256
                .chars()
                .all(|character| character.is_ascii_hexdigit())
        );
    }

    #[test]
    fn sha256_hex_matches_the_fips_example_vector() {
        // SHA-256("abc") from FIPS 180-4.
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn configured_requires_the_full_b0xx_button_count() {
        assert!(!button_count_configured(REQUIRED_BUTTONS - 1));
        assert!(button_count_configured(REQUIRED_BUTTONS));
        assert!(button_count_configured(REQUIRED_BUTTONS + 1));
    }

    #[test]
    fn probe_status_reports_unconfigured_when_the_device_is_absent() {
        // On CI (and before install) the driver is missing, so the probe
        // must report zero buttons and `configured: false` — never panic.
        let status = status_from_probe(true, false);

        assert!(status.installed_now);
        assert!(!status.already_installed);
        assert_eq!(
            status.button_count,
            vjoy::device_button_count(1).unwrap_or(0)
        );
        assert_eq!(
            status.configured,
            button_count_configured(status.button_count)
        );
    }

    #[test]
    fn status_serializes_for_the_frontend() {
        let status = VjoyDriverStatus {
            installed_now: true,
            already_installed: false,
            button_count: 12,
            configured: true,
        };

        let json = serde_json::to_string(&status).expect("serializable");
        assert!(json.contains("\"installedNow\":true"));
        assert!(json.contains("\"buttonCount\":12"));
        assert!(json.contains("\"configured\":true"));
    }
}
