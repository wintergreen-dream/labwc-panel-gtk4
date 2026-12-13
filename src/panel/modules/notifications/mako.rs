use crate::panel::i18n::{message as tr_format, text as tr};
use futures_util::future::try_join3;
use gtk::{gio, glib, prelude::*};
use std::collections::HashMap;

pub(super) const SERVICE: &str = "org.freedesktop.Notifications";
pub(super) const PATH: &str = "/fr/emersion/Mako";
pub(super) const INTERFACE: &str = "fr.emersion.Mako";
pub const QUIET_MODE: &str = "do-not-disturb";
const QUIET_RULE: &str = "\n# labwc-panel\n[mode=do-not-disturb]\ninvisible=1\n";
const MAX_LIST: usize = 40;

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Notification {
    pub app: String,
    pub summary: String,
    pub body: String,
}

pub(super) struct View {
    pub active: Vec<Notification>,
    pub history: Vec<Notification>,
    pub quiet: bool,
}

pub(super) struct Client {
    bus: gio::DBusConnection,
    owner: String,
}

impl Client {
    pub async fn connect() -> Result<Self, String> {
        let bus = gio::bus_get_future(gio::BusType::Session)
            .await
            .map_err(|error| error.to_string())?;
        let owner = match owner(&bus).await {
            Ok(owner) => owner,
            Err(error)
                if gio::DBusError::remote_error(&error).as_deref()
                    == Some("org.freedesktop.DBus.Error.NameHasNoOwner") =>
            {
                // Activate the session's configured notification service on demand.
                bus.call_future(
                    Some(SERVICE),
                    "/org/freedesktop/Notifications",
                    SERVICE,
                    "GetServerInformation",
                    None,
                    None,
                    gio::DBusCallFlags::NONE,
                    2500,
                )
                .await
                .map_err(backend_error)?;
                owner(&bus).await.map_err(backend_error)?
            }
            Err(error) => return Err(backend_error(error)),
        };
        let (owner,) = owner
            .get::<(String,)>()
            .ok_or(tr("notifications-invalid-reply"))?;
        Ok(Self { bus, owner })
    }

    async fn call(
        &self,
        method: &str,
        args: Option<&glib::Variant>,
    ) -> Result<glib::Variant, String> {
        self.bus
            .call_future(
                Some(&self.owner),
                PATH,
                INTERFACE,
                method,
                args,
                None,
                gio::DBusCallFlags::NO_AUTO_START,
                2500,
            )
            .await
            .map_err(backend_error)
    }

    async fn modes(&self) -> Result<Vec<String>, String> {
        let reply = self.call("ListModes", None).await?;
        reply
            .get::<(Vec<String>,)>()
            .map(|(modes,)| modes)
            .ok_or_else(|| tr("notifications-invalid-reply").into())
    }

    pub async fn view(&self) -> Result<View, String> {
        let (active, history, modes) = try_join3(
            self.call("ListNotifications", None),
            self.call("ListHistory", None),
            self.modes(),
        )
        .await?;
        Ok(View {
            active: list(&active)?,
            history: list(&history)?,
            quiet: modes.iter().any(|mode| mode == QUIET_MODE),
        })
    }

    pub async fn dismiss_all(&self) -> Result<(), String> {
        let args = HashMap::from([("all", true.to_variant())]);
        self.call("DismissNotifications", Some(&(args,).to_variant()))
            .await?;
        Ok(())
    }

    pub async fn set_quiet(&self, quiet: bool) -> Result<(), String> {
        let mut modes = self.modes().await?;
        if modes.iter().any(|mode| mode == QUIET_MODE) == quiet {
            return Ok(());
        }
        if quiet {
            self.prepare_quiet_mode().await?;
            // Read again after reloading so other active modes are preserved.
            modes = self.modes().await?;
            if !modes.iter().any(|mode| mode == QUIET_MODE) {
                modes.push(QUIET_MODE.into());
            }
        } else {
            modes.retain(|mode| mode != QUIET_MODE);
        }
        self.call("SetModes", Some(&(modes,).to_variant())).await?;
        Ok(())
    }

    async fn prepare_quiet_mode(&self) -> Result<(), String> {
        let legacy = glib::home_dir().join(".mako/config");
        let path = if legacy.is_file() {
            legacy
        } else {
            glib::user_config_dir().join("mako/config")
        };
        let config = gio::File::for_path(path);
        let (previous, etag) = match config.load_contents_future().await {
            Ok((bytes, etag)) => (bytes.to_vec(), etag),
            Err(error) if error.matches(gio::IOErrorEnum::NotFound) => (Vec::new(), None),
            Err(error) => return Err(config_error(&error.to_string())),
        };
        let current =
            std::str::from_utf8(&previous).map_err(|error| config_error(&error.to_string()))?;
        if has_quiet_rule(current) {
            return Ok(());
        }
        if let Some(parent) = config.parent()
            && let Err(error) = parent.make_directory_with_parents(gio::Cancellable::NONE)
            && !error.matches(gio::IOErrorEnum::Exists)
        {
            return Err(config_error(&error.to_string()));
        }
        let mut updated = previous.clone();
        updated.extend_from_slice(QUIET_RULE.as_bytes());
        let new_etag = config
            .replace_contents_future(
                updated,
                etag.as_deref(),
                false,
                gio::FileCreateFlags::PRIVATE,
            )
            .await
            .map_err(|(_, error)| config_error(&error.to_string()))?
            .1;
        if let Err(error) = self.call("Reload", None).await {
            let restored = config
                .replace_contents_future(
                    previous,
                    new_etag.as_deref(),
                    false,
                    gio::FileCreateFlags::PRIVATE,
                )
                .await;
            return match restored {
                Ok(_) => Err(config_error(&error)),
                Err((_, restore_error)) => Err(config_error(&format!("{error}\n{restore_error}"))),
            };
        }
        Ok(())
    }
}

pub(super) async fn quiet_status(bus: &gio::DBusConnection) -> bool {
    Client {
        bus: bus.clone(),
        owner: SERVICE.into(),
    }
    .modes()
    .await
    .is_ok_and(|modes| modes.iter().any(|mode| mode == QUIET_MODE))
}

async fn owner(bus: &gio::DBusConnection) -> Result<glib::Variant, glib::Error> {
    bus.call_future(
        Some("org.freedesktop.DBus"),
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        "GetNameOwner",
        Some(&(SERVICE,).to_variant()),
        None,
        gio::DBusCallFlags::NONE,
        2500,
    )
    .await
}

fn config_error(error: &str) -> String {
    tr_format("notifications-config-error", &[("error", error.into())])
}

fn backend_error(error: glib::Error) -> String {
    match gio::DBusError::remote_error(&error).as_deref() {
        Some(
            "org.freedesktop.DBus.Error.NameHasNoOwner"
            | "org.freedesktop.DBus.Error.ServiceUnknown"
            | "org.freedesktop.DBus.Error.UnknownObject"
            | "org.freedesktop.DBus.Error.UnknownInterface"
            | "org.freedesktop.DBus.Error.UnknownMethod",
        ) => tr("notifications-mako-unavailable").into(),
        _ => error.to_string(),
    }
}

fn has_quiet_rule(config: &str) -> bool {
    let mut quiet = false;
    let mut invisible = false;
    for line in config.lines().map(str::trim) {
        if line.starts_with('[') {
            quiet = line == "[mode=do-not-disturb]";
        } else if quiet
            && let Some((key, value)) = line.split_once('=')
            && key.trim() == "invisible"
        {
            invisible = value.trim() == "1";
        }
    }
    invisible
}

fn list(reply: &glib::Variant) -> Result<Vec<Notification>, String> {
    type Record = HashMap<String, glib::Variant>;
    let (records,) = reply
        .get::<(Vec<Record>,)>()
        .ok_or(tr("notifications-invalid-reply"))?;
    Ok(records
        .iter()
        .take(MAX_LIST)
        .map(|record| {
            let text = |key| {
                record
                    .get(key)
                    .and_then(glib::Variant::str)
                    .unwrap_or_default()
            };
            let to_body = text("body");
            let plain = gtk::pango::parse_markup(to_body, '\0')
                .map(|(_, text, _)| text.to_string())
                .unwrap_or_else(|_| to_body.to_owned());
            Notification {
                app: text("app-name").chars().take(100).collect(),
                summary: text("summary").chars().take(250).collect(),
                body: plain.chars().take(1000).collect(),
            }
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_mako_messages_as_plain_text() {
        let row = HashMap::from([
            ("app-name", "Mail".to_variant()),
            ("summary", "<literal subject>".to_variant()),
            ("body", "<b>Hello</b> &amp; welcome".to_variant()),
            ("id", 5_u32.to_variant()),
        ]);
        let result = list(&(vec![row],).to_variant()).unwrap();
        assert_eq!(
            result,
            [Notification {
                app: "Mail".into(),
                summary: "<literal subject>".into(),
                body: "Hello & welcome".into(),
            }]
        );
        assert!(list(&("unexpected",).to_variant()).is_err());
    }

    #[test]
    fn detects_an_existing_quiet_rule_only_in_its_own_section() {
        assert!(has_quiet_rule(QUIET_RULE));
        assert!(!has_quiet_rule("[mode=other]\ninvisible=1"));
        assert!(!has_quiet_rule("[mode=do-not-disturb]\ninvisible=0"));
    }
}
