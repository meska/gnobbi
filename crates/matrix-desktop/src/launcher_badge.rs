//! Linux unread badge on the launcher icon: the `com.canonical.Unity.LauncherEntry` signal (KDE Plasma,
//! Ubuntu Dock, Dash to Dock).
use crate::app_id::APP_ID;
use crate::desktop_entry::detect::{Env, manager_entry};
use crate::taskbar_badge::changed;
use std::collections::HashMap;
use zbus::{blocking::Connection, zvariant::Value};

pub const INTERFACE: &str = "com.canonical.Unity.LauncherEntry";
const PATH: &str = "/com/canonical/unity/launcherentry/gnobbi";

/// Payload of `Update`: the launcher URI and its properties.
pub type Update = (String, HashMap<&'static str, Value<'static>>);

/// File name of the launcher the dock knows us by: the AppImage manager's own entry when it made one, else ours.
pub fn desktop_id(env: &Env) -> String {
    manager_entry(env).unwrap_or_else(|| format!("{APP_ID}.desktop"))
}

pub struct LauncherBadge {
    uri: String,
    last: Option<u32>,
    /// Kept for the whole run: docks drop the badge when the sender leaves the bus.
    bus: Option<Connection>,
}

impl LauncherBadge {
    pub fn new(env: Env, bus: Option<Connection>) -> Self {
        Self { uri: format!("application://{}", desktop_id(&env)), last: None, bus }
    }

    /// The signal to send for `total`, or `None` when it equals the last one.
    pub fn update(&mut self, total: u64) -> Option<Update> {
        let total = total.min(u32::MAX as u64) as u32;
        changed(&mut self.last, total).then(|| {
            let properties = HashMap::from([("count", Value::I64(total.into())), ("count-visible", Value::Bool(total > 0))]);
            (self.uri.clone(), properties)
        })
    }

    /// Sends the total when it changed; no bus or no dock must never matter to the app.
    pub fn sync(&mut self, total: u64) {
        let Some(update) = self.update(total) else { return };
        let Some(bus) = &self.bus else { return };
        if let Err(e) = bus.emit_signal(None::<&str>, PATH, INTERFACE, "Update", &update) {
            tracing::debug!("launcher badge not sent: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn entry(u: &Update) -> (i64, bool) {
        let get = |k| u.1.get(k).unwrap().try_clone().unwrap();
        (i64::try_from(get("count")).unwrap(), bool::try_from(get("count-visible")).unwrap())
    }

    #[test]
    fn a_change_is_sent_and_an_unchanged_total_is_not() {
        let mut b = LauncherBadge::new(Env::default(), None);
        let first = b.update(3).expect("first value");
        assert_eq!(first.0, "application://net.meskatech.gnobbi.desktop");
        assert_eq!(entry(&first), (3, true));
        assert!(b.update(3).is_none());
        assert_eq!(entry(&b.update(7).expect("changed")), (7, true));
    }

    #[test]
    fn zero_hides_the_count_also_as_first_value_and_on_close() {
        let mut b = LauncherBadge::new(Env::default(), None);
        assert_eq!(entry(&b.update(0).expect("clears a stale badge")), (0, false));
        assert!(b.update(0).is_none());
        b.update(5);
        // Closing the app is `sync(0)`.
        assert_eq!(entry(&b.update(0).expect("close")), (0, false));
    }

    fn env(name: &str, files: &[(&str, &str)], appimage: Option<&str>) -> (tempfile::TempDir, Env) {
        let home = tempfile::Builder::new().prefix(name).tempdir().unwrap();
        let apps = home.path().join(".local/share/applications");
        fs::create_dir_all(&apps).unwrap();
        for (file, exec) in files {
            fs::write(apps.join(file), format!("[Desktop Entry]\nExec={exec} %u\n")).unwrap();
        }
        let env = Env { home: Some(home.path().into()), appimage: appimage.map(Into::into), ..Default::default() };
        (home, env)
    }

    #[test]
    fn desktop_name_follows_the_installation() {
        let ours = "net.meskatech.gnobbi.desktop";
        let image = "/home/u/Applications/gnobbi.AppImage";
        // Package, `--install-desktop-entry` and the AppImage's own install all use our name.
        assert_eq!(desktop_id(&env("none", &[], None).1), ours);
        assert_eq!(desktop_id(&env("own", &[(ours, image)], Some(image)).1), ours);
        // An AppImage manager writes the entry under its own name.
        let managed = "appimagekit_0a1b-Gnobbi.desktop";
        assert_eq!(desktop_id(&env("kit", &[(managed, image), ("other.desktop", "/bin/x")], Some(image)).1), managed);
        // Not running from an AppImage: somebody else's entry is never taken.
        assert_eq!(desktop_id(&env("plain", &[(managed, image)], None).1), ours);
    }

    /// The signal on a real bus: `dbus-run-session -- cargo test ... -- --ignored launcher`.
    #[test]
    #[ignore = "requires a private session bus"]
    fn signal_reaches_the_bus() {
        let listener = Connection::session().unwrap();
        let proxy = zbus::blocking::fdo::DBusProxy::new(&listener).unwrap();
        let messages = zbus::blocking::MessageIterator::from(listener.clone());
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || messages.for_each(|m| drop(tx.send(m.unwrap()))));
        proxy.add_match_rule(format!("type='signal',interface='{INTERFACE}'").as_str().try_into().unwrap()).unwrap();
        let mut b = LauncherBadge::new(Env::default(), Some(Connection::session().unwrap()));
        for total in [4, 4, 0] {
            b.sync(total);
        }
        let mut next = || loop {
            let m = rx.recv_timeout(std::time::Duration::from_secs(10)).expect("no signal");
            if m.header().interface().is_some_and(|i| i.as_str() == INTERFACE) {
                assert_eq!(m.header().member().unwrap().as_str(), "Update");
                assert_eq!(m.body().signature().to_string(), "(sa{sv})");
                let (uri, props): (String, HashMap<String, zbus::zvariant::OwnedValue>) = m.body().deserialize().unwrap();
                return (uri, i64::try_from(props["count"].try_clone().unwrap()).unwrap());
            }
        };
        let uri = "application://net.meskatech.gnobbi.desktop".to_string();
        assert_eq!(next(), (uri.clone(), 4));
        assert_eq!(next(), (uri, 0)); // the repeated 4 was never sent
    }
}
