//! Desktop notification server (`org.freedesktop.Notifications`).
//!
//! Runs a small D-Bus service on the private session bus created for the HUD
//! session, so applications (`notify-send`, Firefox, chat clients, ...) can
//! send notifications to the BLACK//K message centre. Events are forwarded to
//! the render thread over an `mpsc` channel.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::Sender;
use std::thread;
use std::time::Duration;

use zbus::zvariant::OwnedValue;

#[derive(Clone, Debug)]
pub struct NotifyEvent {
    pub app_name: String,
    pub summary: String,
    pub body: String,
    /// freedesktop urgency hint: 0 low, 1 normal, 2 critical.
    pub urgency: u8,
}

struct Service {
    tx: Sender<NotifyEvent>,
    next_id: AtomicU32,
}

#[zbus::interface(name = "org.freedesktop.Notifications")]
impl Service {
    fn get_capabilities(&self) -> Vec<String> {
        vec![
            String::from("body"),
            String::from("icon-static"),
            String::from("persistence"),
        ]
    }

    #[allow(clippy::too_many_arguments)]
    fn notify(
        &self,
        app_name: String,
        _replaces_id: u32,
        _app_icon: String,
        summary: String,
        body: String,
        _actions: Vec<String>,
        mut hints: HashMap<String, OwnedValue>,
        _expire_timeout: i32,
    ) -> u32 {
        let urgency = hints
            .remove("urgency")
            .and_then(|value| u8::try_from(value).ok())
            .unwrap_or(1);
        let _ = self.tx.send(NotifyEvent {
            app_name,
            summary,
            body,
            urgency,
        });
        // Ids start at 1 so 0 stays reserved for "new notification".
        self.next_id.fetch_add(1, Ordering::Relaxed).max(1)
    }

    fn close_notification(&self, _id: u32) {}

    fn get_server_information(&self) -> (String, String, String, String) {
        (
            String::from("BLACK//K UI"),
            String::from("blackk-ui"),
            String::from(env!("CARGO_PKG_VERSION")),
            String::from("1.2"),
        )
    }
}

/// Registers the notification service on the session bus in a background
/// thread. Safe to call when no bus is available: the error is logged and the
/// rest of the desktop keeps working.
pub fn start(tx: Sender<NotifyEvent>) {
    thread::Builder::new()
        .name("notify-dbus".into())
        .spawn(move || {
            let service = Service {
                tx,
                next_id: AtomicU32::new(1),
            };
            let connection = zbus::blocking::connection::Builder::session()
                .and_then(|builder| builder.name("org.freedesktop.Notifications"))
                .and_then(|builder| builder.serve_at("/org/freedesktop/Notifications", service))
                .and_then(|builder| builder.build());
            match connection {
                Ok(_connection) => {
                    println!("[notify] org.freedesktop.Notifications ready");
                    // Keep the connection (and its object server) alive.
                    loop {
                        thread::sleep(Duration::from_secs(3600));
                    }
                }
                Err(err) => {
                    eprintln!("[notify] D-Bus notification service unavailable: {err}");
                }
            }
        })
        .ok();
}
