//! Desktop notifications through the libnotify crate.

use crate::i18n::tr_args;
use crate::updates::RELEASES_URL;

/// Shows a desktop notification advertising `version`, including the direct
/// link to the releases page.
pub fn show_update_notification(version: &str) {
    let result = (|| -> Result<(), String> {
        if !libnotify::is_initted() {
            libnotify::init("easyCamera")?;
        }

        let message = tr_args(
            "New version available: {version}",
            &[("{version}", version.to_string())],
        );
        let body = format!("{message}\n{RELEASES_URL}");
        let notification =
            libnotify::Notification::new("easyCamera", Some(body.as_str()), None::<&str>);
        notification.show().map_err(|err| err.to_string())
    })();

    match result {
        Ok(()) => eprintln!("Notifica di aggiornamento mostrata per {version}"),
        Err(err) => eprintln!("Notifica di aggiornamento non disponibile: {err}"),
    }
}
