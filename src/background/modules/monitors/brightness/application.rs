use std::sync::LazyLock;

use seelen_core::system_state::MonitorBrightness;
use wmi::WMIConnection;

use crate::{
    error::{Result, ResultLogExt},
    event_manager,
    modules::monitors::brightness::domain::{
        WmiMonitorBrightness, WmiMonitorBrightnessEvent, WmiMonitorBrightnessMethods,
        WmiSetBrightnessPayload,
    },
    utils::lock_free::SyncVec,
};

/// `WBEM_E_NOT_SUPPORTED`: the provider has no instances to offer on this hardware.
const WBEM_E_NOT_SUPPORTED: i32 = 0x8004100C_u32 as i32;

#[derive(Debug, Clone)]
pub enum BrightnessManagerEvent {
    Changed(Vec<MonitorBrightness>),
}

event_manager!(BrightnessManager, BrightnessManagerEvent);

impl From<WmiMonitorBrightness> for MonitorBrightness {
    fn from(b: WmiMonitorBrightness) -> Self {
        MonitorBrightness {
            instance_name: b.instance_name,
            current_brightness: b.current_brightness,
            levels: b.levels,
            available_levels: b.level,
            active: b.active,
        }
    }
}

pub struct BrightnessManager {
    /// Built-in laptop display brightness managed strictly through Windows WMI (no DDC/CI probing).
    wmi: SyncVec<WmiMonitorBrightness>,
}

impl BrightnessManager {
    pub fn instance() -> &'static Self {
        static INSTANCE: LazyLock<BrightnessManager> = LazyLock::new(|| {
            let m = BrightnessManager::new();
            m.init_wmi().log_error();
            m
        });
        &INSTANCE
    }

    fn new() -> Self {
        Self {
            wmi: SyncVec::new(),
        }
    }

    fn init_wmi(&self) -> Result<()> {
        let wmi = WMIConnection::with_namespace_path("ROOT\\WMI")?;

        let brightness: Vec<WmiMonitorBrightness> = match wmi.query() {
            Ok(brightness) => brightness,
            // No built-in panel exposes brightness through WMI (desktops / external monitors).
            // Brightness adjustment is intentionally restricted to laptop displays only.
            Err(wmi::WMIError::HResultError { hres }) if hres == WBEM_E_NOT_SUPPORTED => {
                log::debug!("Monitor brightness is not supported through WMI on this system");
                return Ok(());
            }
            Err(error) => return Err(error.into()),
        };

        if brightness.is_empty() {
            log::debug!("No built-in WMI brightness panels present on this system");
            return Ok(());
        }

        self.wmi.replace(brightness);

        std::thread::spawn(move || {
            let wmi = WMIConnection::with_namespace_path("ROOT\\WMI")?;
            for event in wmi.notification::<WmiMonitorBrightnessEvent>()? {
                let Ok(_event) = event else {
                    continue;
                };

                let brightness: Vec<WmiMonitorBrightness> = wmi.query()?;
                let manager = BrightnessManager::instance();
                manager.wmi.replace(brightness);
                manager.emit_changed();
            }
            Result::Ok(())
        });
        Ok(())
    }

    fn emit_changed(&self) {
        Self::send(BrightnessManagerEvent::Changed(self.get_all_brightness()));
    }

    pub fn get_all_brightness(&self) -> Vec<MonitorBrightness> {
        self.wmi.to_vec().into_iter().map(Into::into).collect()
    }

    pub fn set_brightness(&self, instance_name: &str, level: u8) -> Result<()> {
        if self.wmi.len() == 0 {
            return Err("Brightness adjustment is only available for built-in laptop displays".into());
        }
        self.set_wmi_brightness(instance_name, level)
    }

    fn set_wmi_brightness(&self, instance_name: &str, level: u8) -> Result<()> {
        let wmi = WMIConnection::with_namespace_path("ROOT\\WMI")?;

        let instances = wmi.query::<WmiMonitorBrightnessMethods>()?;

        let obj = instances
            .into_iter()
            .find(|v| v.instance_name == instance_name)
            .ok_or("Instance not found")?;

        wmi.exec_instance_method::<WmiMonitorBrightnessMethods, ()>(
            obj.__path,
            "WmiSetBrightness",
            WmiSetBrightnessPayload {
                timeout: 0,
                brightness: level,
            },
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_wmi_brightness_to_monitor_brightness() {
        let wmi = WmiMonitorBrightness {
            active: true,
            current_brightness: 60,
            instance_name: "DISPLAY\\LGD0000\\4&1234_0".to_string(),
            level: (0..=100).collect(),
            levels: 101,
        };
        let converted = MonitorBrightness::from(wmi);
        assert_eq!(converted.instance_name, "DISPLAY\\LGD0000\\4&1234_0");
        assert_eq!(converted.current_brightness, 60);
        assert_eq!(converted.levels, 101);
        assert!(converted.active);
    }

    #[test]
    fn desktop_without_wmi_panels_exposes_no_brightness_and_rejects_writes() {
        let mgr = BrightnessManager::new();
        assert!(mgr.get_all_brightness().is_empty());
        assert!(mgr.set_brightness("SAM7004", 50).is_err());
    }
}
