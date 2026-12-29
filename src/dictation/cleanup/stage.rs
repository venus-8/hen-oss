//! The cleanup stage shared by all desktop dictations.
//!
//! The words decide what runs. Text with Cyrillic, Russian or mixed with
//! English, loses its hesitation sounds by rule and nothing else. Latin-only
//! text passes through the structural tagger and permanent safety kernel when
//! the dictation is English, or on "auto" when the model heard English or
//! reported nothing. Verbatim, numbers-only, typed, and cancelled requests stay
//! as heard, and so does a text of another non-Latin script.
//! Missing models, deadlines, and runtime failures preserve the original text
//! and record counts and timing, never transcript contents.

use crate::app_settings::DictationStyle;
use crate::dictation::{processor::ProcessingObservation, vocabulary::VocabularyEntry};

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

/// Why a dictation that asked for a cleanup pasted as heard.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Skip {
    /// The model's answer was not there by the deadline.
    Late,
    /// The model is not installed yet; it downloads in the background.
    ModelMissing,
    /// Labs › Clean up what I say model folder is not installed.
    NotInstalled,
    /// The model could not load or run.
    Failed(String),
}

impl Skip {
    /// The reason History shows after "fell back:".
    pub(super) fn reason(&self) -> String {
        match self {
            Self::Late => "the cleanup exceeded its time budget".into(),
            Self::ModelMissing => "the cleanup model is still downloading".into(),
            Self::NotInstalled => "the cleanup model is not installed".into(),
            Self::Failed(why) => why.clone(),
        }
    }
}

/// What the step reads about one dictation, besides its words.
#[derive(Clone, Copy)]
pub(crate) struct Dictation<'a> {
    pub(crate) model: Option<crate::transcription::models::TranscriptionModelId>,
    /// The language the speech model was asked for: a BCP 47 tag, or "auto".
    pub(crate) language: &'a str,
    /// The language the speech model reported hearing, when it reports one:
    /// an "auto" dictation it heard as English is read as English.
    pub(crate) heard: Option<&'a str>,
    /// Labs › Dictation style's choice, while that lab is on.
    pub(crate) style: Option<DictationStyle>,
    /// Whether the words are numbers alone.
    pub(crate) numbers_only: bool,
    pub(crate) cancelled: &'a AtomicBool,
    /// The mode's own vocabulary; the shared list joins it.
    pub(crate) vocabulary: &'a [VocabularyEntry],
    /// Labs › Words on screen's terms read from the focused window for this capture.
    pub(crate) screen_terms: &'a [String],
}

fn primary_subtag(language: &str) -> &str {
    language.trim().split(['-', '_']).next().unwrap_or_default()
}

fn is_auto(language: &str) -> bool {
    language
        .trim()
        .eq_ignore_ascii_case(crate::transcription::models::AUTO_LANGUAGE)
}

/// Whether `language` names English itself, not "auto".
pub(crate) fn applies_to(language: &str) -> bool {
    primary_subtag(language).eq_ignore_ascii_case("en")
}

/// Whether the tagger reads Latin-only text of a dictation asked for in
/// `language`: English, or an "auto" dictation the model heard as English or
/// reported no language for, where only the words are left to go by. The words
/// can still keep it out ([`has_non_latin_letter`]).
fn applies_to_heard(language: &str, heard: Option<&str>) -> bool {
    applies_to(language) || (is_auto(language) && heard.is_none_or(applies_to))
}

/// Whether the tagger may read some dictation asked for in `language`, before
/// its words and the model's report are known: its model is prepared then.
pub(crate) fn tagger_may_run_for(language: &str) -> bool {
    is_auto(language) || applies_to(language)
}

/// Whether the step may act on some dictation asked for in `language`: the
/// tagger, or Russian, which loses its hesitations without a model.
pub(crate) fn may_run_for(language: &str) -> bool {
    tagger_may_run_for(language) || primary_subtag(language).eq_ignore_ascii_case("ru")
}

/// Whether `text` has a letter outside the Latin script. Such a text is not
/// all English whatever language is stored (a model that takes no hint hears
/// Russian under "en"), so the English cleanup leaves it as heard.
pub(crate) fn has_non_latin_letter(text: &str) -> bool {
    text.chars().any(|c| {
        c.is_alphabetic()
            && !matches!(
                c,
                'a'..='z'
                    | 'A'..='Z'
                    // ª, µ, º, accented letters, and phonetic letters.
                    | 'ª'
                    | 'µ'
                    | 'º'
                    | '\u{c0}'..='\u{2ff}'
                    | '\u{1e00}'..='\u{1eff}'
                    // Ligatures and full-width letters.
                    | '\u{fb00}'..='\u{fb06}'
                    | '\u{ff21}'..='\u{ff5a}'
            )
    })
}

fn has_cyrillic_letter(text: &str) -> bool {
    text.chars().any(is_cyrillic_letter)
}

pub(crate) fn is_cyrillic_letter(c: char) -> bool {
    c.is_alphabetic() && matches!(c, '\u{400}'..='\u{52f}')
}

/// Whether this dictation asks for any cleanup, whatever its words are.
fn asked(enabled: bool, text: &str, dictation: &Dictation<'_>) -> bool {
    enabled
        && dictation.style != Some(DictationStyle::Verbatim)
        && !dictation.numbers_only
        && !dictation.cancelled.load(Ordering::Acquire)
        && !text.trim().is_empty()
}

/// Whether the tagger reads one dictation, over what its caller read: the
/// switch, and the dictation itself. Pure, so every OS tests it.
fn wanted(enabled: bool, text: &str, dictation: &Dictation<'_>) -> bool {
    asked(enabled, text, dictation)
        && applies_to_heard(dictation.language, dictation.heard)
        && !has_non_latin_letter(text)
}

/// The rules for Russian and mixed text: hesitation sounds go, every word
/// stays as heard, repeats included. A dictation of nothing but hesitations is
/// pasted as heard, not as stray punctuation or nothing.
fn without_hesitations(text: &str) -> (String, Option<ProcessingObservation>) {
    let started = Instant::now();
    let mut cleaned = crate::dictation::filler_words::remove_mixed_hesitations(text);
    if !cleaned.chars().any(char::is_alphanumeric) {
        text.clone_into(&mut cleaned);
    }
    let observation = ProcessingObservation {
        profile: super::v2::PROFILE.into(),
        latency_ms: started.elapsed().as_millis() as u64,
        model: None,
        fallback: None,
    };
    (cleaned, Some(observation))
}

thread_local! {
    static CAPTURE_REMOTE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

struct RemotePinScope(bool);

impl Drop for RemotePinScope {
    fn drop(&mut self) {
        let _ = CAPTURE_REMOTE.try_with(|pin| pin.set(self.0));
    }
}

/// Runs `run` with one capture's remote pin set, restoring the previous flag
/// on return (including unwinds). Remote-pinned captures skip the local tagger
/// even if remote dictation later turns off, and local captures still run it
/// when remote dictation turns on mid-capture.
pub(crate) fn for_capture<T>(remote: bool, run: impl FnOnce() -> T) -> T {
    let previous = CAPTURE_REMOTE.with(|pin| pin.replace(remote));
    let _scope = RemotePinScope(previous);
    run()
}

/// The step for one dictation: the words to paste and, when Clean up what I
/// say ran, the observation History and the live log record.
pub(crate) fn stage(
    enabled: bool,
    text: &str,
    dictation: &Dictation<'_>,
) -> (String, Option<ProcessingObservation>) {
    if CAPTURE_REMOTE.with(std::cell::Cell::get) {
        return (text.to_owned(), None);
    }
    if asked(enabled, text, dictation) && has_cyrillic_letter(text) {
        return without_hesitations(text);
    }
    if !wanted(enabled, text, dictation) {
        return (text.to_owned(), None);
    }
    super::v2::clean(
        text,
        dictation.model,
        dictation.style,
        dictation.vocabulary,
        dictation.screen_terms,
    )
}

/// As a capture starts: while Clean up what I say is on and the tagger may run
/// (English or Auto is configured), the cleanup model downloads in the
/// background if missing and warms on its worker thread behind the person
/// talking.
pub(crate) fn prepare() {
    #[cfg(not(test))]
    if crate::app_settings::runtime_enabled() {
        return;
    }
    #[cfg(not(test))]
    if crate::app_settings::clean_up_what_i_say() && crate::app_settings::clean_up_may_run_now() {
        super::v2::warm();
    }
}

/// Whether the loaded cleanup tagger will run and punctuate a dictation with
/// `processes` (not raw paste or service) in `language`.
pub(crate) fn will_punctuate(processes: bool, language: &str) -> bool {
    will_punctuate_when(
        processes,
        crate::app_settings::clean_up_what_i_say(),
        language,
        crate::labs::dictation_style(),
        super::v2::is_loaded(),
    )
}

fn will_punctuate_when(
    processes: bool,
    enabled: bool,
    language: &str,
    style: Option<DictationStyle>,
    model_loaded: bool,
) -> bool {
    processes
        && enabled
        && applies_to(language)
        && style != Some(DictationStyle::Verbatim)
        && model_loaded
}

/// Turning Clean up what I say off frees its loaded model.
pub(crate) fn reconcile(enabled: bool) {
    if !enabled {
        super::v2::release();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dictation<'a>(language: &'a str, cancelled: &'a AtomicBool) -> Dictation<'a> {
        Dictation {
            model: None,
            language,
            heard: None,
            style: None,
            numbers_only: false,
            cancelled,
            vocabulary: &[],
            screen_terms: &[],
        }
    }

    #[test]
    fn only_an_english_dictation_with_words_to_clean_is_cleaned() {
        let live = AtomicBool::new(false);
        let english = dictation("en", &live);
        assert!(wanted(true, "um hello", &english));
        assert!(!wanted(false, "um hello", &english), "the lab is off");
        assert!(!wanted(true, " \n ", &english), "nothing was said");
        assert!(!wanted(
            true,
            "um hello",
            &Dictation {
                numbers_only: true,
                ..english
            }
        ));
        assert!(!wanted(
            true,
            "um hello",
            &Dictation {
                style: Some(DictationStyle::Verbatim),
                ..english
            }
        ));
        for style in [
            DictationStyle::Polished,
            DictationStyle::Casual,
            DictationStyle::Notes,
        ] {
            assert!(wanted(
                true,
                "um hello",
                &Dictation {
                    style: Some(style),
                    ..english
                }
            ));
        }
        let cancelled = AtomicBool::new(true);
        assert!(!wanted(true, "um hello", &dictation("en", &cancelled)));
    }

    #[test]
    fn will_punctuate_requires_processed_english_non_verbatim_loaded_tagger() {
        assert!(will_punctuate_when(true, true, "en", None, true));
        assert!(will_punctuate_when(
            true,
            true,
            "en-US",
            Some(DictationStyle::Polished),
            true
        ));
        assert!(!will_punctuate_when(false, true, "en", None, true));
        assert!(!will_punctuate_when(true, false, "en", None, true));
        assert!(!will_punctuate_when(true, true, "auto", None, true));
        assert!(!will_punctuate_when(true, true, "es", None, true));
        assert!(!will_punctuate_when(
            true,
            true,
            "en",
            Some(DictationStyle::Verbatim),
            true
        ));
        assert!(!will_punctuate_when(true, true, "en", None, false));
    }

    /// Clean up what I say runs the v2 tagger on English dictations when
    /// enabled, and leaves other languages untouched.
    #[test]
    fn clean_up_what_i_say_cleans_english_and_skips_other_languages() {
        let live = AtomicBool::new(false);
        super::super::v2::stand_in(Some(Ok(&["um", "so"])));
        let said = "Um, so we go";
        let (text, observation) = stage(true, said, &dictation("en", &live));
        assert_eq!(text, "We go");
        assert_eq!(observation.unwrap().profile, "Clean up what I say");
        assert_eq!(
            stage(true, said, &dictation("es", &live)),
            (said.to_owned(), None)
        );
        super::super::v2::stand_in(None);
    }

    /// The tagger only knows English: on Spanish it took the "no" out of
    /// "Te digo que no puedo ir".
    #[test]
    fn a_language_picked_other_than_english_stays_as_heard() {
        for language in ["en", "EN", "en-US", "en_GB", " en "] {
            assert!(applies_to(language), "{language}");
        }
        for language in ["es", "de", "nb", "auto", "", "eng", "es-en", "zh-Hant"] {
            assert!(!applies_to(language), "{language}");
        }
        let live = AtomicBool::new(false);
        let text = "Te digo que no puedo ir";
        assert!(!wanted(true, text, &dictation("es", &live)));
        // Russian is cleaned by rule; its Latin-only text never reaches the
        // tagger.
        assert!(!wanted(true, "deploy it", &dictation("ru", &live)));
        // The whole step, with a tagger that would take the "no" out.
        super::super::v2::stand_in(Some(Ok(&["no"])));
        assert_eq!(
            stage(true, text, &dictation("es", &live)),
            (text.to_owned(), None)
        );
        super::super::v2::stand_in(None);
    }

    /// An Auto dictation of Latin words is read as English when the model said
    /// it heard English or said nothing; another language leaves it as heard.
    #[test]
    fn an_auto_dictation_is_read_as_english_unless_the_model_heard_another_language() {
        let live = AtomicBool::new(false);
        let auto = |heard: Option<&'static str>| Dictation {
            heard,
            ..dictation("auto", &live)
        };
        let said = "Um, so we go";
        super::super::v2::stand_in(Some(Ok(&["um", "so"])));
        for heard in ["en", "EN", "en-US"] {
            let (text, observation) = stage(true, said, &auto(Some(heard)));
            assert_eq!(text, "We go", "{heard}");
            assert!(observation.is_some());
        }
        for heard in ["es", "eng", "zh-Hant"] {
            assert_eq!(
                stage(true, said, &auto(Some(heard))),
                (said.to_owned(), None),
                "{heard}"
            );
        }
        // A model that reports no language, such as an imported GigaAM.
        let (text, observation) = stage(true, said, &auto(None));
        assert_eq!(text, "We go");
        assert_eq!(observation.unwrap().fallback, None);
        // Clean up what I say off still wins.
        assert_eq!(
            stage(false, said, &auto(Some("en"))),
            (said.to_owned(), None)
        );
        // A language the person chose is never overridden by what the model
        // heard.
        let spanish = Dictation {
            heard: Some("en"),
            ..dictation("es", &live)
        };
        assert_eq!(stage(true, said, &spanish), (said.to_owned(), None));
        super::super::v2::stand_in(None);

        // The Spanish sentence the tagger once broke stays as heard on Auto
        // when the model heard Spanish.
        super::super::v2::stand_in(Some(Ok(&["no"])));
        let text = "Te digo que no puedo ir";
        assert_eq!(
            stage(true, text, &auto(Some("es"))),
            (text.to_owned(), None)
        );
        super::super::v2::stand_in(None);
    }

    #[test]
    fn non_latin_letters_are_told_from_accented_latin_and_signs() {
        for text in ["Привет", "deploy в прод", "γεια", "שלום", "你好", "かな"]
        {
            assert!(has_non_latin_letter(text), "{text}");
        }
        for text in [
            "",
            "um, 42% — “ok” 🙂",
            "café naïve Łódź Việt",
            "5 µs, n.º 1",
            "ﬁle ＡＢ",
        ] {
            assert!(!has_non_latin_letter(text), "{text}");
        }
    }

    /// A stored "en" says nothing about words said in another script: the
    /// tagger took the repeats out of a Russian dictation.
    #[test]
    fn non_latin_text_stays_as_heard_on_a_stored_english() {
        let live = AtomicBool::new(false);
        let english = dictation("en", &live);
        super::super::v2::stand_in(Some(Ok(&["не", "сделай", "um"])));
        for said in ["не трогай, не трогай", "сделай deploy, сделай deploy"]
        {
            assert_eq!(stage(true, said, &english).0, said);
        }
        assert_eq!(stage(true, "Um, um, we go", &english).0, "We go");
        super::super::v2::stand_in(None);
    }

    /// Cyrillic text is cleaned by rule on Auto, Russian, and English,
    /// whatever the model reported, and the tagger never reads it.
    #[test]
    fn cyrillic_text_loses_only_hesitations() {
        let live = AtomicBool::new(false);
        // A tagger that would take these words out.
        super::super::v2::stand_in(Some(Ok(&["не", "сделай", "deploy", "ну"])));
        for (heard, written) in [
            (
                "Эм, ну, э-э, не трогай, не трогай.",
                "Ну, не трогай, не трогай.",
            ),
            (
                "Э-э, сделай deploy, um, сделай deploy",
                "Сделай deploy, сделай deploy",
            ),
            (
                "сделай deploy, сделай deploy",
                "сделай deploy, сделай deploy",
            ),
        ] {
            for (language, reported) in [
                ("auto", None),
                ("auto", Some("en")),
                ("auto", Some("ru")),
                ("ru", None),
                ("en", None),
            ] {
                let said = Dictation {
                    heard: reported,
                    ..dictation(language, &live)
                };
                let (text, observation) = stage(true, heard, &said);
                assert_eq!(text, written, "{language} {reported:?}");
                let observation = observation.unwrap();
                assert_eq!(observation.profile, "Clean up what I say");
                assert_eq!(observation.fallback, None);
            }
        }
        let said = "Эм, привет";
        let auto = dictation("auto", &live);
        assert_eq!(stage(false, said, &auto), (said.to_owned(), None));
        let verbatim = Dictation {
            style: Some(DictationStyle::Verbatim),
            ..auto
        };
        assert_eq!(stage(true, said, &verbatim), (said.to_owned(), None));
        let cancelled = AtomicBool::new(true);
        assert_eq!(
            stage(true, said, &dictation("auto", &cancelled)),
            (said.to_owned(), None)
        );
        assert_eq!(
            for_capture(true, || stage(true, said, &auto)),
            (said.to_owned(), None)
        );
        super::super::v2::stand_in(None);
    }

    #[test]
    fn a_dictation_of_only_hesitations_is_pasted_as_heard() {
        let live = AtomicBool::new(false);
        for said in ["Эм?", "Э-э... м-м.", "Um, эм!"] {
            assert_eq!(stage(true, said, &dictation("auto", &live)).0, said);
        }
    }

    #[test]
    fn turning_clean_up_off_asks_no_tagger_and_changes_nothing() {
        let live = AtomicBool::new(false);
        super::super::v2::stand_in(Some(Ok(&["um"])));
        let (text, observation) = stage(false, "Um, so we go", &dictation("en", &live));
        assert_eq!(text, "Um, so we go");
        assert_eq!(observation, None);
        let (text, observation) = stage(true, "Um, so we go", &dictation("en", &live));
        assert_eq!(text, "So we go");
        assert_eq!(observation.unwrap().fallback, None);
        super::super::v2::stand_in(None);
    }

    #[test]
    fn per_capture_remote_pin_skips_tagged_cleanup_only_for_remote_captures() {
        let live = AtomicBool::new(false);
        super::super::v2::stand_in(Some(Ok(&["um", "so"])));
        let said = "Um, so we go";
        let remote = for_capture(true, || stage(true, said, &dictation("en", &live)));
        assert_eq!(remote, (said.to_owned(), None));
        let local = for_capture(false, || stage(true, said, &dictation("en", &live)));
        assert_eq!(local.0, "We go");
        assert_eq!(stage(true, said, &dictation("en", &live)).0, "We go");
        super::super::v2::stand_in(None);
    }
}
