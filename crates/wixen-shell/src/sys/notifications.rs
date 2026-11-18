//! How many notifications the notification centre holds (`UserNotificationListener`), polled on
//! a thread of its own for the bar's bell.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Once;
use std::time::Duration;

use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
use windows::UI::Notifications::Management::{UserNotificationListener, UserNotificationListenerAccessStatus};
use windows::UI::Notifications::NotificationKinds;

static COUNT: AtomicU32 = AtomicU32::new(0);

/// Notifications in the notification centre (0 until the first poll, or without access).
pub fn count() -> u32 {
    COUNT.load(Ordering::Relaxed)
}

/// Start polling (once).
pub fn start() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let _ = std::thread::Builder::new()
            .name("wixen-notifications".into())
            .spawn(|| {
                // SAFETY: COM initialisation of this thread, no pointers.
                let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
                let Ok(listener) = UserNotificationListener::Current() else {
                    return;
                };
                let access = listener.GetAccessStatus();
                if access != Ok(UserNotificationListenerAccessStatus::Allowed) {
                    tracing::info!("notifications: no access ({access:?}), the bell stays empty");
                    return;
                }
                loop {
                    match listener
                        .GetNotificationsAsync(NotificationKinds::Toast)
                        .and_then(|op| op.join())
                    {
                        Ok(list) => COUNT.store(list.Size().unwrap_or(0), Ordering::Relaxed),
                        Err(e) => tracing::debug!("notifications: {e}"),
                    }
                    std::thread::sleep(Duration::from_secs(2));
                }
            });
    });
}
