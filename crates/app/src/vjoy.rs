//! Optional vJoy virtual-gamepad output (Windows).
//!
//! The mapping deliberately replicates the vJoy layout that **b0xx-ahk**
//! produces, because that is the layout Melee Unlocked recognizes and applies
//! automatically for B0XX-style boxes:
//!
//! * axes `X`/`Y` = main stick, `Rx`/`Ry` = C-stick, with the Y axes inverted
//!   so up is the axis *minimum* (`Axis Y-` in Dolphin's DInput naming),
//! * axis `Z` = analog R trigger, `Slider0` = analog L trigger,
//! * buttons 1..=12 in b0xx-ahk order: L, Y, R, B, A, X, Z, Start,
//!   D-pad Up, D-pad Left, D-pad Down, D-pad Right (needs the vJoy device
//!   configured for 12 buttons).
//!
//! Slippi pipe output (the default) is untouched by this module.

use anyhow::Result;
use key_b0x_core::{ControllerSnapshot, denormalize_axis};

/// One controller state destined for a vJoy device.
///
/// Axis values are fractions (`0..1`) of the full vJoy axis range already in
/// vJoy/DInput direction convention: `0.0` is the axis minimum, and the Y
/// axes are inverted so up reads as the minimum.
#[derive(Clone, Debug, PartialEq)]
struct VjoyReport {
    main_x: f64,
    main_y: f64,
    c_x: f64,
    c_y: f64,
    l_trigger: f64,
    r_trigger: f64,
    buttons: [bool; 12],
}

impl VjoyReport {
    fn neutral() -> Self {
        Self {
            main_x: 0.5,
            main_y: 0.5,
            c_x: 0.5,
            c_y: 0.5,
            l_trigger: 0.0,
            r_trigger: 0.0,
            buttons: [false; 12],
        }
    }
}

/// Maps an engine snapshot onto the b0xx-ahk vJoy layout.
fn report_from_snapshot(snapshot: &ControllerSnapshot) -> VjoyReport {
    VjoyReport {
        main_x: axis_fraction(snapshot.main_x),
        main_y: 1.0 - axis_fraction(snapshot.main_y),
        c_x: axis_fraction(snapshot.c_x),
        c_y: 1.0 - axis_fraction(snapshot.c_y),
        l_trigger: snapshot.l_analog.clamp(0.0, 1.0),
        r_trigger: snapshot.r_analog.clamp(0.0, 1.0),
        buttons: [
            snapshot.l,       // 1: L (digital click)
            snapshot.y,       // 2: Y
            snapshot.r,       // 3: R (digital click)
            snapshot.b,       // 4: B
            snapshot.a,       // 5: A
            snapshot.x,       // 6: X
            snapshot.z,       // 7: Z
            snapshot.start,   // 8: Start
            snapshot.d_up,    // 9: D-pad Up
            snapshot.d_left,  // 10: D-pad Left
            snapshot.d_down,  // 11: D-pad Down
            snapshot.d_right, // 12: D-pad Right
        ],
    }
}

/// Maps the centered `0..1` pipe encoding onto `0..1` of a full device axis
/// range, undoing the engine's GameCube-gate radius scaling so a full input
/// deflects the virtual stick all the way (matching b0xx-ahk, which drives
/// digital directions to the axis extremes).
fn axis_fraction(normalized: f64) -> f64 {
    ((denormalize_axis(normalized) + 1.0) / 2.0).clamp(0.0, 1.0)
}

/// Owns one vJoy device while the runtime is in `output.mode = "vjoy"`.
pub struct VjoySink {
    device: imp::Device,
    last: Option<VjoyReport>,
}

impl VjoySink {
    pub fn open(device_id: u32) -> Result<Self> {
        Ok(Self {
            device: imp::Device::open(device_id)?,
            last: None,
        })
    }

    /// Pushes the snapshot to the virtual pad, skipping the FFI round-trip
    /// when nothing changed (travel ticks and reconnect probes re-emit the
    /// same state often).
    pub fn emit(&mut self, snapshot: &ControllerSnapshot) -> Result<()> {
        let report = report_from_snapshot(snapshot);
        if self.last.as_ref() == Some(&report) {
            return Ok(());
        }
        self.device.write(&report)?;
        self.last = Some(report);
        Ok(())
    }
}

impl Drop for VjoySink {
    fn drop(&mut self) {
        // The runtime teardown already emitted neutral; this covers panic
        // unwinds so the pad can never keep a stale stick value.
        let _ = self.device.write(&VjoyReport::neutral());
    }
}

/// True when `vjoy.dll` can be loaded, i.e. the vJoy driver is installed.
///
/// Used by the "Detectable by other programs" flow to decide whether the
/// installer still has to run.
pub fn driver_present() -> bool {
    imp::driver_present()
}

/// Button count of `device_id`, or `None` when the driver or that device
/// is missing. Queries only — the device is not acquired.
pub fn device_button_count(device_id: u32) -> Option<u32> {
    imp::device_button_count(device_id)
}

#[cfg(target_os = "windows")]
mod imp {
    use super::VjoyReport;
    use anyhow::{Context, Result, bail};
    use libloading::Library;

    const VJD_STAT_OWN: i32 = 0;
    const VJD_STAT_FREE: i32 = 1;
    const VJD_STAT_BUSY: i32 = 2;
    const VJD_STAT_MISS: i32 = 3;

    // HID usage IDs for the vJoy axes (vjoy.h / HID spec).
    const HID_USAGE_X: u32 = 0x30;
    const HID_USAGE_Y: u32 = 0x31;
    const HID_USAGE_Z: u32 = 0x32;
    const HID_USAGE_RX: u32 = 0x33;
    const HID_USAGE_RY: u32 = 0x34;
    const HID_USAGE_SLIDER0: u32 = 0x36;

    const REQUIRED_AXES: [(&str, u32); 6] = [
        ("X", HID_USAGE_X),
        ("Y", HID_USAGE_Y),
        ("Z", HID_USAGE_Z),
        ("Rx", HID_USAGE_RX),
        ("Ry", HID_USAGE_RY),
        ("Slider0", HID_USAGE_SLIDER0),
    ];

    /// b0xx-ahk drives12 buttons; D-pad lives on9..=12.
    const VJOY_BUTTON_COUNT: u32 = 12;

    type GetVjdStatusFn = unsafe extern "system" fn(u32) -> i32;
    type AcquireVjdFn = unsafe extern "system" fn(u32) -> i32;
    type RelinquishVjdFn = unsafe extern "system" fn(u32);
    type GetVjdAxisBoundFn = unsafe extern "system" fn(u32, u32, *mut i32) -> i32;
    type GetVjdAxisExistFn = unsafe extern "system" fn(u32, u32) -> i32;
    type GetVjdButtonNumberFn = unsafe extern "system" fn(u32) -> u32;
    type SetAxisFn = unsafe extern "system" fn(i32, u32, u32) -> i32;
    type SetBtnFn = unsafe extern "system" fn(i32, u32, u32) -> i32;

    fn load_symbol<T: Copy>(library: &Library, name: &[u8]) -> Result<T> {
        // SAFETY: `name` is a NUL-terminated export name and `T` matches the
        // vjoy.dll signature; the symbol is copied out as a function pointer
        // while `_library` keeps the DLL loaded for the device's lifetime.
        let symbol = unsafe { library.get::<T>(name) }.with_context(|| {
            format!(
                "vjoy.dll is missing {}",
                String::from_utf8_lossy(name).trim_end_matches('\0')
            )
        })?;
        Ok(*symbol)
    }

    pub struct Device {
        // Declared first so the DLL stays loaded while the function pointers
        // below are alive (fields drop in declaration order).
        _library: Library,
        set_axis: SetAxisFn,
        set_btn: SetBtnFn,
        relinquish_vjd: RelinquishVjdFn,
        device_id: u32,
        axis_ranges: [(u32, (i32, i32)); REQUIRED_AXES.len()],
    }

    impl Device {
        pub fn open(device_id: u32) -> Result<Self> {
            let library = unsafe { Library::new("vjoy.dll") }.context(
                "vJoy driver not found; install vJoy from https://vjoystick.net/ and set the \
                 button count to 12 in 'Configure vJoy'",
            )?;

            let get_status = load_symbol::<GetVjdStatusFn>(&library, b"GetVJDStatus\0")?;
            let acquire = load_symbol::<AcquireVjdFn>(&library, b"AcquireVJD\0")?;
            let relinquish_vjd = load_symbol::<RelinquishVjdFn>(&library, b"RelinquishVJD\0")?;
            let get_axis_exist = load_symbol::<GetVjdAxisExistFn>(&library, b"GetVJDAxisExist\0")?;
            let get_axis_min = load_symbol::<GetVjdAxisBoundFn>(&library, b"GetVJDAxisMin\0")?;
            let get_axis_max = load_symbol::<GetVjdAxisBoundFn>(&library, b"GetVJDAxisMax\0")?;
            let get_button_count =
                load_symbol::<GetVjdButtonNumberFn>(&library, b"GetVJDButtonNumber\0")?;
            let set_axis = load_symbol::<SetAxisFn>(&library, b"SetAxis\0")?;
            let set_btn = load_symbol::<SetBtnFn>(&library, b"SetBtn\0")?;

            let status = unsafe { get_status(device_id) };
            match status {
                VJD_STAT_OWN | VJD_STAT_FREE => {}
                VJD_STAT_BUSY => bail!(
                    "vJoy device {device_id} is in use by another application; close it and try again"
                ),
                VJD_STAT_MISS => bail!(
                    "vJoy device {device_id} does not exist; install vJoy from \
                     https://vjoystick.net/ and enable at least one device in 'Configure vJoy'"
                ),
                _ => bail!("vJoy device {device_id} returned unknown driver status {status}"),
            }

            // Validate before acquiring so a failed open leaves no ownership behind.
            let mut axis_ranges = [(0_u32, (0_i32, 0_i32)); REQUIRED_AXES.len()];
            for (index, (name, usage)) in REQUIRED_AXES.into_iter().enumerate() {
                if unsafe { get_axis_exist(device_id, usage) } == 0 {
                    bail!(
                        "vJoy device {device_id} axis {name} is disabled; enable it in \
                         'Configure vJoy'"
                    );
                }

                let mut min = 0_i32;
                let mut max = 0_i32;
                let min_ok = unsafe { get_axis_min(device_id, usage, &mut min) };
                let max_ok = unsafe { get_axis_max(device_id, usage, &mut max) };
                if min_ok == 0 || max_ok == 0 || min >= max {
                    bail!("failed to read vJoy device {device_id} axis {name} range");
                }
                axis_ranges[index] = (usage, (min, max));
            }

            let button_count = unsafe { get_button_count(device_id) };
            if button_count < VJOY_BUTTON_COUNT {
                bail!(
                    "vJoy device {device_id} has only {button_count} buttons; open \
                     'Configure vJoy' and set the number of buttons to {VJOY_BUTTON_COUNT}"
                );
            }

            if status == VJD_STAT_FREE && unsafe { acquire(device_id) } == 0 {
                bail!("failed to acquire vJoy device {device_id}");
            }

            Ok(Self {
                _library: library,
                set_axis,
                set_btn,
                relinquish_vjd,
                device_id,
                axis_ranges,
            })
        }

        pub fn write(&self, report: &VjoyReport) -> Result<()> {
            for (usage, (min, max)) in self.axis_ranges {
                let fraction = match usage {
                    HID_USAGE_X => report.main_x,
                    HID_USAGE_Y => report.main_y,
                    HID_USAGE_Z => report.r_trigger,
                    HID_USAGE_RX => report.c_x,
                    HID_USAGE_RY => report.c_y,
                    HID_USAGE_SLIDER0 => report.l_trigger,
                    _ => unreachable!("axis_ranges only contains REQUIRED_AXES"),
                };
                let value = min + (fraction.clamp(0.0, 1.0) * f64::from(max - min)).round() as i32;
                if unsafe { (self.set_axis)(value, self.device_id, usage) } == 0 {
                    bail!(
                        "failed to write vJoy device {} axis {usage:#04x}",
                        self.device_id
                    );
                }
            }

            for (index, pressed) in report.buttons.iter().enumerate() {
                let result = unsafe {
                    (self.set_btn)(i32::from(*pressed), self.device_id, index as u32 + 1)
                };
                if result == 0 {
                    bail!(
                        "failed to write vJoy device {} button {}",
                        self.device_id,
                        index + 1
                    );
                }
            }

            Ok(())
        }
    }

    impl Drop for Device {
        fn drop(&mut self) {
            // SAFETY: releasing an owned (or already released) device is a
            // no-op in the driver; the function pointer is valid while
            // `_library` is alive.
            unsafe { (self.relinquish_vjd)(self.device_id) };
        }
    }

    pub fn driver_present() -> bool {
        // SAFETY: only tests whether the DLL loads; the handle is dropped
        // immediately and no symbols are used.
        unsafe { Library::new("vjoy.dll") }.is_ok()
    }

    pub fn device_button_count(device_id: u32) -> Option<u32> {
        // SAFETY: the library outlives the copied function pointers below.
        let library = unsafe { Library::new("vjoy.dll") }.ok()?;
        let get_status = load_symbol::<GetVjdStatusFn>(&library, b"GetVJDStatus\0").ok()?;
        let get_button_count =
            load_symbol::<GetVjdButtonNumberFn>(&library, b"GetVJDButtonNumber\0").ok()?;

        // SAFETY: both pointers match the vJoy API for `device_id`.
        if unsafe { get_status(device_id) } == VJD_STAT_MISS {
            return None;
        }
        Some(unsafe { get_button_count(device_id) })
    }
}

#[cfg(not(target_os = "windows"))]
mod imp {
    use super::VjoyReport;
    use anyhow::{Result, bail};

    pub struct Device;

    impl Device {
        pub fn open(_device_id: u32) -> Result<Self> {
            bail!("vJoy output is only supported on Windows")
        }

        pub fn write(&mut self, report: &VjoyReport) -> Result<()> {
            // Destructure so the shared mapping stays warning-free on
            // platforms without the vJoy driver.
            let VjoyReport {
                main_x,
                main_y,
                c_x,
                c_y,
                l_trigger,
                r_trigger,
                buttons,
            } = report;
            let _ = (main_x, main_y, c_x, c_y, l_trigger, r_trigger, buttons);
            bail!("vJoy output is only supported on Windows")
        }
    }

    pub fn driver_present() -> bool {
        false
    }

    pub fn device_button_count(_device_id: u32) -> Option<u32> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Mirrors the engine's `normalize_axis` (GameCube gate80 / Dolphin127).
    fn normalized(raw: f64) -> f64 {
        (((raw.clamp(-1.0, 1.0) * 80.0) / 127.0) + 1.0) / 2.0
    }

    fn assert_close(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() < 1e-12,
            "expected {expected}, got {actual}"
        );
    }

    #[test]
    fn neutral_snapshot_centers_every_axis() {
        let report = report_from_snapshot(&ControllerSnapshot::neutral());

        assert_eq!(report, VjoyReport::neutral());
        assert_eq!(report.main_x, 0.5);
        assert_eq!(report.main_y, 0.5);
        assert_eq!(report.c_x, 0.5);
        assert_eq!(report.c_y, 0.5);
        assert_eq!(report.l_trigger, 0.0);
        assert_eq!(report.r_trigger, 0.0);
        assert!(report.buttons.iter().all(|pressed| !pressed));
    }

    #[test]
    fn sticks_follow_b0xx_ahk_axis_directions() {
        let full_right = report_from_snapshot(&ControllerSnapshot {
            main_x: normalized(1.0),
            ..ControllerSnapshot::neutral()
        });
        assert_close(full_right.main_x, 1.0); // right = X+

        let full_left = report_from_snapshot(&ControllerSnapshot {
            main_x: normalized(-1.0),
            ..ControllerSnapshot::neutral()
        });
        assert_close(full_left.main_x, 0.0); // left = X-

        let full_up = report_from_snapshot(&ControllerSnapshot {
            main_y: normalized(1.0),
            ..ControllerSnapshot::neutral()
        });
        assert_close(full_up.main_y, 0.0); // up = Y- (axis minimum)

        let full_down = report_from_snapshot(&ControllerSnapshot {
            main_y: normalized(-1.0),
            ..ControllerSnapshot::neutral()
        });
        assert_close(full_down.main_y, 1.0); // down = Y+

        let c_up = report_from_snapshot(&ControllerSnapshot {
            c_y: normalized(1.0),
            ..ControllerSnapshot::neutral()
        });
        assert_close(c_up.c_y, 0.0); // C-stick up = Ry-

        let c_right = report_from_snapshot(&ControllerSnapshot {
            c_x: normalized(1.0),
            ..ControllerSnapshot::neutral()
        });
        assert_close(c_right.c_x, 1.0); // C-stick right = Rx+
    }

    #[test]
    fn out_of_range_values_clamp_to_the_axis_extremes() {
        let report = report_from_snapshot(&ControllerSnapshot {
            main_x: 1.5,
            main_y: -0.4,
            l_analog: -0.3,
            r_analog: 2.0,
            ..ControllerSnapshot::neutral()
        });

        assert_eq!(report.main_x, 1.0);
        assert_eq!(report.main_y, 1.0);
        assert_eq!(report.l_trigger, 0.0);
        assert_eq!(report.r_trigger, 1.0);
    }

    #[test]
    fn triggers_pass_through_analog_shield_values() {
        let report = report_from_snapshot(&ControllerSnapshot {
            l_analog: 49.0 / 255.0,
            r_analog: 94.0 / 255.0,
            ..ControllerSnapshot::neutral()
        });

        assert_close(report.l_trigger, 49.0 / 255.0);
        assert_close(report.r_trigger, 94.0 / 255.0);
    }

    #[test]
    fn buttons_follow_the_b0xx_ahk_layout() {
        let report = report_from_snapshot(&ControllerSnapshot {
            a: true,
            x: true,
            z: true,
            start: true,
            l: true,
            r: true,
            d_up: true,
            d_left: true,
            ..ControllerSnapshot::neutral()
        });

        assert_eq!(
            report.buttons,
            [
                true,  // 1: L
                false, // 2: Y
                true,  // 3: R
                false, // 4: B
                true,  // 5: A
                true,  // 6: X
                true,  // 7: Z
                true,  // 8: Start
                true,  // 9: D-pad Up
                true,  // 10: D-pad Left
                false, // 11: D-pad Down
                false, // 12: D-pad Right
            ]
        );
    }
}
