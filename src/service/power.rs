use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering};

use windows::Win32::{
    Foundation::HANDLE,
    System::Power::{DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS, RegisterSuspendResumeNotification},
    UI::WindowsAndMessaging::{
        DEVICE_NOTIFY_CALLBACK, PBT_APMRESUMEAUTOMATIC, PBT_APMRESUMESUSPEND, PBT_APMSUSPEND,
    },
};

use crate::app_management::{on_system_resume, on_system_suspend};

/// Even generations are awake; odd generations are suspended.
/// Advancing on both suspend and resume prevents a full sleep/wake cycle between
/// polls from passing unnoticed as the same awake epoch.
#[derive(Default)]
pub struct PowerState(AtomicU64);

impl PowerState {
    pub fn suspend(&self) {
        self.0.fetch_or(1, Ordering::SeqCst);
    }

    pub fn resume(&self) {
        let _ = self
            .0
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| {
                Some((n | 1).wrapping_add(1))
            });
    }

    pub fn awake_generation(&self) -> Option<u64> {
        let n = self.0.load(Ordering::SeqCst);
        (n & 1 == 0).then_some(n)
    }

    pub fn still_awake(&self, before_probe: u64) -> bool {
        self.awake_generation() == Some(before_probe)
    }
}

unsafe extern "system" fn power_callback(
    _context: *const c_void,
    event_type: u32,
    _setting: *const c_void,
) -> u32 {
    match event_type {
        PBT_APMSUSPEND => on_system_suspend(),
        PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND => on_system_resume(),
        _ => {}
    }
    0
}

pub fn start_power_monitoring() {
    std::thread::spawn(|| {
        // Heap-allocate params so its address stays stable for the lifetime of the registration.
        let params = Box::new(DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS {
            Callback: Some(power_callback),
            Context: std::ptr::null_mut(),
        });

        let token = unsafe {
            RegisterSuspendResumeNotification(
                HANDLE(&*params as *const _ as _),
                DEVICE_NOTIFY_CALLBACK,
            )
        };

        match token {
            Err(e) => {
                log::error!("Failed to register power notifications: {e:?}");
            }
            Ok(_token) => {
                log::info!("Power suspend/resume monitoring active.");
                // Keep params and _token alive until the service exits.
                while !crate::EXITING.load(Ordering::SeqCst) {
                    std::thread::sleep(std::time::Duration::from_secs(10));
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::PowerState;

    #[test]
    fn suspend_invalidates_an_in_flight_health_check() {
        let power = PowerState::default();
        let initial = power.awake_generation().unwrap();
        power.suspend();
        assert!(!power.still_awake(initial));
        assert_eq!(power.awake_generation(), None);
    }

    #[test]
    fn a_complete_sleep_cycle_between_polls_advances_the_generation() {
        let power = PowerState::default();
        let before_probe = power.awake_generation().unwrap();
        power.suspend();
        power.resume();
        let after_probe = power.awake_generation().unwrap();
        assert!(!power.still_awake(before_probe));
        assert!(power.still_awake(after_probe));
    }
}
