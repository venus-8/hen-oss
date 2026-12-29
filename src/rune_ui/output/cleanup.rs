//! Output › Cleanup: Clean up what I say's switch, and a note under its card
//! saying why it can't run when it can't.

use rune::{El, row, text};

use super::super::Ui;
use super::super::controls::{
    DESCRIPTION, METRICS, Paint, disabled_row_switch, icon_row, icon_toggle_row,
};
use super::super::icons::ERASER;
use super::section;
use crate::desktop::i18n::{tr, tr_fill};

/// Why Clean up what I say can't run on any dictation with these settings,
/// or `None` when it can.
///
/// The step acts on English, Russian, and mixed speech. An English, Russian,
/// or Auto language (the dictation's, or a mode's own) reaches it.
fn blocked_reason(settings: &crate::app_settings::AppSettings) -> Option<String> {
    if crate::app_settings::remote_transcription_enabled(settings) {
        return Some(tr("Clean up what I say only runs with local dictation").to_owned());
    }
    if crate::app_settings::clean_up_may_run(settings) {
        return None;
    }
    let language = settings.transcription.language.trim();
    Some(tr_fill(
        "Only works in English. Your language is {}",
        crate::transcription::models::language_name(language),
    ))
}

/// On-device cleanup: the English tagger removes disfluencies and formats
/// spoken numbers, emails, and links, and Russian or mixed speech loses its
/// hesitation sounds; anyone who wants verbatim output can switch it off here.
///
/// When it can't run on any dictation, the switch shows off and is disabled
/// (the saved value stays). Explain the unavailable switch even when its
/// saved value is off.
pub(super) fn clean_up_what_i_say(ui: &Ui, p: Paint) -> El {
    let on = ui.settings.clean_up_what_i_say;
    let title = tr("Clean up what I say");
    let description = tr("Removes ums and repeats, and writes numbers, emails, and links as text");
    let Some(reason) = blocked_reason(&ui.settings) else {
        let toggle = icon_toggle_row(
            p,
            "clean-up-what-i-say",
            &ERASER,
            title,
            description,
            on,
            |ui: &mut Ui| {
                let on = !ui.settings.clean_up_what_i_say;
                ui.update(|settings| settings.clean_up_what_i_say = on);
            },
        );
        return section(p, "clean-up-output", tr("Cleanup"), vec![toggle]);
    };
    let switch = disabled_row_switch(p);
    let blocked = icon_row(
        p,
        "clean-up-what-i-say",
        &ERASER,
        title,
        Some(description),
        switch,
    )
    .description(format!("{description}. {reason}"))
    .role("switch")
    .checked(false)
    .disabled(true);
    section(p, "clean-up-output", tr("Cleanup"), vec![blocked]).child(
        row()
            .key("clean-up-blocked")
            .pl(METRICS.row_px + METRICS.icon_lead)
            .pr(METRICS.row_px)
            .child(
                text(reason)
                    .key("copy")
                    .font(DESCRIPTION)
                    .color(p.muted())
                    .wrap()
                    .grow(1.0)
                    .a11y_hidden(),
            ),
    )
}

#[cfg(test)]
mod tests {
    use super::blocked_reason;
    use crate::app_settings::AppSettings;
    use crate::transcription::models::TranscriptionModelId;

    #[test]
    fn the_switch_works_on_auto_and_russian_and_not_on_another_language() {
        let mut settings = AppSettings::default();
        // A model that doesn't report the language it heard.
        settings.transcription.model = TranscriptionModelId::ParakeetV3;
        for (language, blocked) in [("auto", false), ("ru", false), ("en", false), ("es", true)] {
            settings.transcription.language = language.into();
            assert_eq!(blocked_reason(&settings).is_some(), blocked, "{language}");
        }
    }

    /// The scene exists to show the disabled switch and its note; its modes and
    /// layouts must not choose a language that enables it.
    #[test]
    fn the_blocked_scene_is_blocked() {
        let mut ui = crate::rune_ui::scenes::portal_fixture();
        let (_, apply) = crate::rune_ui::SCENES
            .iter()
            .find(|(name, _)| *name == "output-cleanup-blocked")
            .unwrap();
        apply(&mut ui);
        assert!(blocked_reason(&ui.settings).is_some());
    }
}
