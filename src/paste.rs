//! Clipboard insertion and generation-safe clipboard restoration.

pub(crate) mod clipboard_restore;

#[cfg(target_os = "macos")]
mod aculux;
#[cfg(all(target_os = "macos", hex_capture))]
pub(crate) mod browse;
#[cfg(all(target_os = "macos", hex_capture))]
pub(crate) mod capture;
#[cfg(all(target_os = "macos", hex_capture))]
pub(crate) mod gesture;
#[cfg(target_os = "macos")]
pub(crate) mod pacing;
#[cfg(all(target_os = "macos", hex_capture))]
pub(crate) mod recent;
#[cfg(target_os = "macos")]
pub(crate) mod return_to_app;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) mod settle;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(all(target_os = "macos", hex_capture, test))]
use macos::ClipboardFlavor;
#[cfg(target_os = "macos")]
pub(crate) use macos::PasteResult;
#[cfg(all(target_os = "macos", hex_capture))]
use macos::{
    CLIPBOARD_MANAGER_MARKERS, ClipboardRestore, ClipboardSnapshot, capture_clipboard,
    restore_clipboard, write_items,
};
#[cfg(target_os = "macos")]
pub use macos::{PasteMode, Paster};
#[cfg(target_os = "macos")]
pub(crate) use macos::{audio_fits_wav_cap, note_paste, paste_generation};

/// Whether a paste must be refused because macOS 27.3 split posting key events
/// out of Accessibility and this process may not control the app in front:
/// `allowed` is the post-event preflight or the per-app grant for that app.
/// Below 27.3 the split does not exist, and a stale preflight never blocks a
/// paste.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) const fn keystroke_refused(split: bool, allowed: bool) -> bool {
    split && !allowed
}

/// What a refused paste says: Hex may not control the app in front, so the
/// words wait on the clipboard. It is also the HUD notice's English source and
/// its i18n key; `{app}` is that app's name.
pub(crate) const POST_EVENT_REFUSED: &str = "Hex has no access to {app}, so your text is on the clipboard (Cmd-V). \
     Add the app under System Settings > Privacy & Security > System & App Protection Override > Hex.";

/// The app a refusal in `message` names: a failure the HUD explains, because
/// nothing else says why the words never landed.
pub(crate) fn refused_app(message: &str) -> Option<&str> {
    let (head, tail) = POST_EVENT_REFUSED.split_once("{app}")?;
    let (_, rest) = message.split_once(head)?;
    let (tail, _) = tail.split_once(" (")?;
    rest.split_once(tail).map(|(app, _)| app)
}

/// Whether `message` is that refusal.
#[cfg(target_os = "macos")]
pub(crate) fn refused_by_macos(message: &str) -> bool {
    refused_app(message).is_some()
}

/// What a Windows paste says when `SendInput` rejects its chord: an elevated
/// window or security software blocking Hex's simulated input (#2975). The
/// transcript stays on the clipboard. It is also the HUD notice's English
/// source and its i18n key.
pub(crate) const WINDOWS_PASTE_BLOCKED: &str = "Windows blocked Hex's paste. Your words are on the clipboard: \
     press Ctrl+V. Security software or an app running as administrator can cause this.";

/// Whether `message` is that Windows refusal, which, like the macOS one, the
/// HUD explains.
pub(crate) fn blocked_by_windows(message: &str) -> bool {
    message.contains(WINDOWS_PASTE_BLOCKED)
}

/// What the HUD says when AcuLux did not and will not send a dictation handed
/// to it. Also its i18n key.
#[cfg(target_os = "macos")]
pub(crate) const ACULUX_REJECTED: &str =
    "AcuLux did not take the text. It is kept for Paste last dictation.";

/// What the HUD says when AcuLux's text-paste option is off.
#[cfg(target_os = "macos")]
pub(crate) const ACULUX_DISABLED: &str = "AcuLux did not take the text. Turn on ‘Paste Hex dictation on the mini’ in AcuLux Client. It is kept for Paste last dictation.";

/// What the HUD says when AcuLux may or may not have sent a dictation. Also its
/// i18n key.
#[cfg(target_os = "macos")]
pub(crate) const ACULUX_UNCONFIRMED: &str =
    "AcuLux did not confirm the text. Check it before pasting again.";

/// The AcuLux notice `message` carries, which the HUD explains like a refused
/// paste.
#[cfg(target_os = "macos")]
pub(crate) fn aculux_notice(message: &str) -> Option<&'static str> {
    [ACULUX_REJECTED, ACULUX_DISABLED, ACULUX_UNCONFIRMED]
        .into_iter()
        .find(|notice| message.contains(notice))
}

/// Refuses a paste that would post a keystroke when macOS 27.3 does not let
/// Hex control the app in front, before anything touches the clipboard. Every paste path
/// calls it: dictation, Paste last dictation, and captures.
#[cfg(target_os = "macos")]
pub(crate) fn ensure_keystroke_access() -> color_eyre::Result<()> {
    macos::ensure_keystroke_access()
}

#[cfg(test)]
mod tests {
    use super::{POST_EVENT_REFUSED, keystroke_refused, refused_app};

    #[test]
    fn a_refusal_names_its_app() {
        let message = POST_EVENT_REFUSED.replace("{app}", "Notes");
        assert_eq!(refused_app(&message), Some("Notes"));
        assert_eq!(refused_app(&format!("capture: {message}")), Some("Notes"));
        assert_eq!(refused_app("paste target changed"), None);
    }

    #[test]
    fn a_split_paste_needs_the_post_event_grant() {
        assert!(keystroke_refused(true, false));
        assert!(!keystroke_refused(true, true));
        assert!(
            !keystroke_refused(false, false),
            "below 27.3 the Accessibility grant path is unchanged"
        );
        assert!(!keystroke_refused(false, true));
    }
}
