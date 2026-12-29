//! Labs › Remove filler words: the English hesitations a model writes down
//! verbatim ("um", "umm", "uh", "uhh", "erm", "er", "ah") leave an English
//! dictation, with no model involved. A filler matches as a whole word,
//! lowercase or with only its first letter capitalised, so "umbrella",
//! "ahead", "error", "Uhura", "uh-huh", and "ER" stay as they are. The comma
//! or ellipsis that comes with a filler goes with it, the spaces around it
//! close up, and a capitalised filler that started a sentence hands its
//! capital to the next word. Line breaks are kept.
//!
//! Russian and "auto" dictations lose Russian hesitation sounds instead
//! (#4190): "э", "эээ", "эм", "хм", "ммм", "аа", and their hyphenated forms
//! such as "э-э-э" or "м-м". Only these Cyrillic shapes go, so "а", "ну", and
//! "мм" (millimetres) stay, and so does a word written in capitals.
//!
//! French and "auto" dictations also lose French hesitations (#4194): "euh",
//! "euhm", and their drawn-out forms such as "euuuh". "heu" and "heuh" only
//! go when the dictation is French, since "Heu" is German for hay. The same
//! goes for "hum", "hmm", "mmh", and "mmm" (#4199): only explicitly French
//! dictations lose them, since "hum" is an English word, and a plain "mm"
//! (millimetres) always stays. Words like "heure", "heurt", and "eu" stay, as
//! do "bah", "ben", and "eh", which carry meaning.
//!
//! The same switch also removes stuttered and pause-repeated function words
//! in French and English dictations; see [super::repeats].

const FILLERS: &[&str] = &["um", "umm", "uh", "uhh", "erm", "er", "ah"];

/// Whether a dictation in `language` loses its fillers. Only English does:
/// "er" and "um" are ordinary German and Portuguese words, so "auto" and
/// every other language keep their transcripts as heard.
pub fn applies_to(language: &str) -> bool {
    language == "en"
}

/// Whether a dictation in `language` loses Russian hesitations: Russian, or
/// "auto" and no language. The shapes are Cyrillic sounds, never English,
/// German, or Portuguese words.
fn russian_applies_to(language: &str) -> bool {
    super::spoken_formatting::reads(language, "ru")
}

/// Whether a dictation in `language` loses French hesitations: French, or
/// "auto" and no language. "euh" is not an English, German, or Portuguese
/// word; "heu" is German (hay), so only [explicitly_french] dictations lose it.
fn french_applies_to(language: &str) -> bool {
    super::spoken_formatting::reads(language, "fr")
}

/// Whether `language` names French itself, not "auto" or no language.
fn explicitly_french(language: &str) -> bool {
    let language = language.trim();
    !language.is_empty() && language != "auto" && french_applies_to(language)
}

/// `transcript` without its filler words when the Labs switch is `enabled`
/// and the dictation is English, or without its Russian and French
/// hesitations when it is Russian, French, or "auto"; `None` leaves the
/// caller's text untouched.
pub fn strip_if(transcript: &str, language: &str, enabled: bool) -> Option<String> {
    if !enabled {
        return None;
    }
    if applies_to(language) {
        return Some(apply(transcript));
    }
    let russian = russian_applies_to(language);
    let french = french_applies_to(language);
    let with_heu = explicitly_french(language);
    (russian || french).then(|| {
        apply_matching(transcript, |word| {
            (russian && is_russian_hesitation(word))
                || (french && is_french_hesitation(word, with_heu))
        })
    })
}

/// `word` as runs of repeated letters, lowercase or with only its first
/// letter capitalised; `None` for any other casing.
fn letter_runs(word: &[char]) -> Option<Vec<(char, usize)>> {
    let (&first, rest) = word.split_first()?;
    if rest.iter().any(|c| !c.is_lowercase()) {
        return None;
    }
    let mut runs: Vec<(char, usize)> = Vec::new();
    for c in std::iter::once(first)
        .flat_map(char::to_lowercase)
        .chain(rest.iter().copied())
    {
        match runs.last_mut() {
            Some((last, count)) if *last == c => *count += 1,
            _ => runs.push((c, 1)),
        }
    }
    Some(runs)
}

/// Whether `word` is a French hesitation, lowercase or with only its first
/// letter capitalised, any letter drawn out: "euh", "euhm", and, when
/// `with_heu` (an explicitly French dictation), "heu", "heuh", "hum", "hmm",
/// "mmh", and "mmm" (three or more m's: "mm" is millimetres).
fn is_french_hesitation(word: &[char], with_heu: bool) -> bool {
    let Some(runs) = letter_runs(word) else {
        return false;
    };
    let shape: String = runs.iter().map(|(c, _)| *c).collect();
    match shape.as_str() {
        "euh" | "euhm" => true,
        "heu" | "heuh" | "hum" | "hm" | "mh" => with_heu,
        "m" => with_heu && runs[0].1 >= 3,
        _ => false,
    }
}

/// Whether `word` is a Russian hesitation, lowercase or with only its first
/// letter capitalised, hyphens between its letters ignored: э+ ("эээ"),
/// э+м+ ("эм"), х+м+ ("хм"), а{2,} ("аа"), or м{3,} ("ммм"; "м-м" also
/// counts, but a plain "мм" is millimetres).
fn is_russian_hesitation(word: &[char]) -> bool {
    let parts: Vec<&[char]> = word.split(|&c| c == '-').collect();
    if parts.iter().any(|part| part.is_empty()) {
        return false;
    }
    let hyphenated = parts.len() > 1;
    let letters: Vec<char> = parts.concat();
    let Some(runs) = letter_runs(&letters) else {
        return false;
    };
    let shape: String = runs.iter().map(|(c, _)| *c).collect();
    match shape.as_str() {
        "э" | "эм" | "хм" => true,
        "а" => runs[0].1 >= 2,
        "м" => runs[0].1 >= 3 || (hyphenated && runs[0].1 >= 2),
        _ => false,
    }
}

/// Whether `word` is a sound Clean up what I say takes out of Russian and
/// mixed text: an English or Russian hesitation that is never a word. "er" and
/// "ah" stay, and so do the "а" shapes ("а-а" says no, "а-а-а" says "I see")
/// and "хм", which is a reaction.
fn is_mixed_speech_hesitation(word: &[char]) -> bool {
    if is_english_filler(word) {
        let word: String = word.iter().flat_map(|c| c.to_lowercase()).collect();
        return word != "er" && word != "ah";
    }
    is_russian_hesitation(word) && !word.iter().any(|&c| matches!(c, 'а' | 'А' | 'х' | 'Х'))
}

/// `transcript`, Russian or mixed with English, without its hesitation sounds.
/// A sound after a number stays ("5 эм", "300 м-м" name a unit or a size). A
/// removed sound that started a sentence hands its capital to a Russian word
/// only: a Latin term such as "kubectl" keeps its case.
pub(crate) fn remove_mixed_hesitations(transcript: &str) -> String {
    remove_words(
        transcript,
        is_mixed_speech_hesitation,
        crate::dictation::cleanup::is_cyrillic_letter,
        true,
    )
}

/// `transcript` without its filler words.
pub fn apply(transcript: &str) -> String {
    apply_matching(transcript, is_english_filler)
}

/// Whether `word` is one of the English fillers, lowercase or with only its
/// first letter capitalised.
fn is_english_filler(word: &[char]) -> bool {
    FILLERS.iter().any(|filler| {
        word.len() == filler.len()
            && word
                .iter()
                .zip(filler.chars())
                .enumerate()
                .all(|(number, (&c, expected))| {
                    c == expected || (number == 0 && c == expected.to_ascii_uppercase())
                })
    })
}

/// `transcript` without the whole words `is_filler` accepts, closing up the
/// commas, spaces, and capitals around each the way [apply] does.
pub(crate) fn apply_matching(transcript: &str, is_filler: impl Fn(&[char]) -> bool) -> String {
    remove_words(transcript, is_filler, |_| true, false)
}

/// [apply_matching], handing a removed filler's capital only to a letter
/// `takes_capital` accepts, and with `keeps_after_number` leaving a filler
/// that follows a digit.
fn remove_words(
    transcript: &str,
    is_filler: impl Fn(&[char]) -> bool,
    takes_capital: impl Fn(char) -> bool,
    keeps_after_number: bool,
) -> String {
    let chars: Vec<char> = transcript.chars().collect();
    let mut out = String::with_capacity(transcript.len());
    // A filler was just removed: the next text decides the spacing.
    let mut removed = false;
    let mut capitalize = false;
    let mut index = 0;
    while index < chars.len() {
        if let Some((word, end)) = removal_at(&chars, index, &is_filler)
            && !(keeps_after_number && follows_number(&chars, index))
        {
            // French spaces its quotes, "« oui »": that space stays.
            if !out.trim_end_matches(is_space).ends_with('«') {
                trim_end(&mut out, &[]);
            }
            if !removed {
                capitalize = chars[word].is_uppercase() && sentence_start(&out);
            }
            index = after_filler(&chars, end);
            // A filler between two dashes, or ahead of one that would start a
            // sentence, takes that dash with it.
            if chars.get(index).is_some_and(|&c| is_dash(c))
                && (out.ends_with(is_dash) || sentence_start(&out))
            {
                index = skip_spaces(&chars, index + 1);
            }
            removed = true;
            continue;
        }
        let c = chars[index];
        index += 1;
        if removed {
            if is_space(c) {
                continue;
            }
            if c == '\n' {
                trim_end(&mut out, &['—', '–']);
                removed = false;
                capitalize = false;
                out.push(c);
                continue;
            }
            if matches!(c, '.' | '!' | '?' | ',') && sentence_start(&out) {
                continue;
            }
            removed = false;
            let closing = matches!(
                c,
                '.' | ',' | ';' | ':' | '!' | '?' | ')' | ']' | '}' | '”' | '’' | '…' | '»'
            ) || (c == '"'
                && chars.get(index).is_none_or(|next| !next.is_alphanumeric()));
            if closing {
                trim_end(&mut out, &[',', '—', '–']);
                if c == '»' && spaces_its_quotes(&out) {
                    out.push(' ');
                }
                capitalize = false;
            } else {
                if needs_space(&out) {
                    out.push(' ');
                }
                if std::mem::take(&mut capitalize) && takes_capital(c) {
                    out.extend(c.to_uppercase());
                    continue;
                }
            }
        }
        out.push(c);
    }
    if removed {
        trim_end(&mut out, &[',', '—', '–']);
    }
    out
}

fn is_dash(c: char) -> bool {
    matches!(c, '—' | '–')
}

/// Whether the open guillemet in `out` has a space inside it, as French does.
fn spaces_its_quotes(out: &str) -> bool {
    out.rsplit_once('«')
        .is_some_and(|(_, inside)| inside.starts_with(is_space))
}

/// Where the filler's word starts and where it ends, for a filler at `start`:
/// the word itself, or a whole "(…)" or "[…]" that holds nothing else.
fn removal_at(
    chars: &[char],
    start: usize,
    is_filler: impl Fn(&[char]) -> bool,
) -> Option<(usize, usize)> {
    let closer = match chars[start] {
        '(' => ')',
        '[' => ']',
        _ => return filler_at(chars, start, is_filler).map(|end| (start, end)),
    };
    let end = filler_at(chars, start + 1, is_filler)?;
    (chars.get(end) == Some(&closer)).then_some((start + 1, end + 1))
}

/// Whether the nearest thing before `start` on its line is a digit.
fn follows_number(chars: &[char], start: usize) -> bool {
    chars[..start]
        .iter()
        .rev()
        .find(|&&c| !is_space(c))
        .is_some_and(|c| c.is_numeric())
}

/// Whether the word from `start` to `end` is part of a longer term such as
/// "er.ts", "src/er/main", "user_er", or "@er".
fn inside_term(chars: &[char], start: usize, end: usize) -> bool {
    let joins = |c: &char| matches!(c, '/' | '_' | '@');
    let before = start.checked_sub(1).map(|at| chars[at]);
    let after = chars.get(end);
    before.as_ref().is_some_and(joins)
        || after.is_some_and(joins)
        || (before == Some('.') && start >= 2 && chars[start - 2].is_alphanumeric())
        || (after == Some(&'.') && chars.get(end + 1).is_some_and(|c| c.is_alphanumeric()))
}

/// Whether the word from `start` to `end` is alone inside quotes: it is being
/// named, not hesitated over.
fn quoted(chars: &[char], start: usize, end: usize) -> bool {
    let before = start.checked_sub(1).map(|at| chars[at]);
    matches!(
        (before, chars.get(end)),
        (Some('«'), Some('»'))
            | (Some('"'), Some('"'))
            | (Some('“'), Some('”'))
            | (Some('„'), Some('“'))
    )
}

fn joins_word(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '-' | '\'' | '’')
}

/// Where the filler starting at `start` ends, if one does.
fn filler_at(chars: &[char], start: usize, is_filler: impl Fn(&[char]) -> bool) -> Option<usize> {
    if start >= chars.len() || (start > 0 && joins_word(chars[start - 1])) {
        return None;
    }
    let length = chars[start..]
        .iter()
        .take_while(|&&c| joins_word(c))
        .count();
    let end = start + length;
    (length > 0
        && is_filler(&chars[start..end])
        && !inside_term(chars, start, end)
        && !quoted(chars, start, end))
    .then_some(end)
}

/// Where the text continues after a filler ending at `end`, past its own
/// comma or ellipsis.
fn after_filler(chars: &[char], end: usize) -> usize {
    let mut index = skip_spaces(chars, end);
    match chars.get(index) {
        Some(',' | '…') => index += 1,
        Some('.') if chars.get(index + 1) == Some(&'.') && chars.get(index + 2) == Some(&'.') => {
            index += 3
        }
        _ => {}
    }
    skip_spaces(chars, index)
}

fn is_space(c: char) -> bool {
    c.is_whitespace() && c != '\n'
}

fn skip_spaces(chars: &[char], mut index: usize) -> usize {
    while chars.get(index).is_some_and(|&c| is_space(c)) {
        index += 1;
    }
    index
}

fn trim_end(out: &mut String, also: &[char]) {
    while let Some(last) = out.chars().next_back() {
        if is_space(last) || also.contains(&last) {
            out.pop();
        } else {
            break;
        }
    }
}

fn sentence_start(out: &str) -> bool {
    out.trim_end_matches(|c| is_space(c) || matches!(c, '«' | '“' | '„' | '(' | '['))
        .chars()
        .next_back()
        .is_none_or(|last| matches!(last, '.' | '!' | '?' | '\n'))
}

fn needs_space(out: &str) -> bool {
    let mut reversed = out.chars().rev();
    match reversed.next() {
        None | Some('\n' | '(' | '[' | '{' | '“' | '‘' | '«' | '„') => false,
        Some(last) if is_space(last) => false,
        Some('"') => reversed
            .next()
            .is_some_and(|before| !before.is_whitespace()),
        Some(_) => true,
    }
}

#[cfg(test)]
mod tests {
    use super::{applies_to, apply, remove_mixed_hesitations, strip_if};

    #[test]
    fn russian_text_loses_hesitation_sounds_and_keeps_its_words() {
        for (heard, written) in [
            (
                "Эм, ну вот, э-э, давай типа в среду.",
                "Ну вот, давай типа в среду.",
            ),
            (
                "Я как бы, м-м, не уверен. Ээ... потом.",
                "Я как бы, не уверен. Потом.",
            ),
            ("Это, ммм, странно, эм.", "Это, странно."),
            ("Первая строка.\nЭм вторая", "Первая строка.\nВторая"),
        ] {
            assert_eq!(remove_mixed_hesitations(heard), written, "{heard}");
        }
        for said in [
            "А-а, не трогай. А-а-а, понял.",
            "Длина 5 мм, а не 6.",
            "Эмма и ЭЭГ, угу, эх.",
            "Хм, а может, хмм, х-м.",
            "Er, это ah, не то.",
        ] {
            assert_eq!(remove_mixed_hesitations(said), said);
        }
    }

    #[test]
    fn a_sound_inside_a_term_or_after_a_number_stays() {
        for said in [
            "Файл er.ts открой",
            "Папка src/er/main",
            "Поле user_er и er_table",
            "Файл um.ts открой, config.um тоже",
            "Папка src/um/main и um/",
            "Поле user_um и um_table",
            "Пиши @um или um@example",
            "5 эм на 3 эм",
            "300 м-м",
        ] {
            assert_eq!(remove_mixed_hesitations(said), said);
        }
        assert_eq!(remove_mixed_hesitations("Ну эм. Да, um..."), "Ну. Да");
    }

    #[test]
    fn russian_quotes_dashes_and_brackets_close_up() {
        for (heard, written) in [
            ("«Эм, привет»", "«Привет»"),
            ("Он сказал: «привет, эм»", "Он сказал: «привет»"),
            ("Ну — эм — давай.", "Ну — давай."),
            ("Эм — давай.", "Давай."),
            ("Давай — эм.", "Давай."),
            ("Раз (эм) два", "Раз два"),
            ("Раз [um] два", "Раз два"),
            ("Раз (эм, два)", "Раз (два)"),
        ] {
            assert_eq!(remove_mixed_hesitations(heard), written, "{heard}");
        }
        for said in [
            "Он сказал «эм» и ушёл",
            "Слово \"um\" лишнее",
            "Москва — столица",
        ] {
            assert_eq!(remove_mixed_hesitations(said), said);
        }
    }

    #[test]
    fn mixed_text_keeps_its_latin_terms_as_heard() {
        for (heard, written) in [
            (
                "Эм, kubectl не видит, um, мой pull request, э-э, после deploy.",
                "kubectl не видит, мой pull request, после deploy.",
            ),
            (
                "Uh, перезапусти Kubernetes, uh-huh.",
                "Перезапусти Kubernetes, uh-huh.",
            ),
            (
                "Открой ER диаграмму, umm, в README.md",
                "Открой ER диаграмму, в README.md",
            ),
        ] {
            assert_eq!(remove_mixed_hesitations(heard), written, "{heard}");
        }
        // Repeats around a removed sound both stay.
        for (heard, written) in [
            ("э-э, не трогай, не трогай", "не трогай, не трогай"),
            (
                "сделай deploy, um, сделай deploy",
                "сделай deploy, сделай deploy",
            ),
        ] {
            assert_eq!(remove_mixed_hesitations(heard), written, "{heard}");
        }
    }

    #[test]
    fn russian_and_auto_dictations_lose_russian_hesitations() {
        for language in ["ru", "ru-RU", "auto", ""] {
            assert_eq!(
                strip_if("Эээ, давай в среду.", language, true).as_deref(),
                Some("Давай в среду."),
                "{language:?}"
            );
        }
        assert_eq!(strip_if("Эээ, давай в среду.", "ru", false), None);
        assert_eq!(strip_if("Эээ, давай в среду.", "uk", true), None);
        let strip = |text| strip_if(text, "ru", true).unwrap();
        for (heard, written) in [
            ("Я думаю, э-э-э, что да.", "Я думаю, что да."),
            ("Мм-м... не знаю", "Не знаю"),
            ("Хм, а может завтра?", "А может завтра?"),
            ("Ну эм ладно", "Ну ладно"),
            ("Ммм, ааа, пошли", "Пошли"),
            ("А-а-а, понял.", "Понял."),
            ("Первая строка.\nЭм вторая", "Первая строка.\nВторая"),
        ] {
            assert_eq!(strip(heard), written, "{heard}");
        }
        for said in [
            "А потом мы ушли.",
            "Длина 5 мм, а не 6.",
            "Ну и ладно, эх.",
            "Эмма и Эмиль",
            "ЭМ-излучение и ЭЭГ",
            "Um, it stays in Russian.",
        ] {
            assert_eq!(strip(said), said);
        }
        assert_eq!(
            strip_if("Um, please send the draft.", "auto", true).as_deref(),
            Some("Um, please send the draft.")
        );
    }

    #[test]
    fn french_and_auto_dictations_lose_french_hesitations() {
        for language in ["fr", "fr-FR", "auto", ""] {
            assert_eq!(
                strip_if("Euh, on se voit mercredi.", language, true).as_deref(),
                Some("On se voit mercredi."),
                "{language:?}"
            );
        }
        assert_eq!(strip_if("Euh, on se voit mercredi.", "fr", false), None);
        assert_eq!(strip_if("Euh, on se voit mercredi.", "it", true), None);
        let strip = |text| strip_if(text, "fr", true).unwrap();
        for (heard, written) in [
            ("Je pense, euh, que oui.", "Je pense, que oui."),
            ("Heu... je ne sais pas", "Je ne sais pas"),
            ("Alors euuuh on y va", "Alors on y va"),
            ("Euhm, heuh, d'accord.", "D'accord."),
            ("Première ligne.\nEuh deuxième", "Première ligne.\nDeuxième"),
        ] {
            assert_eq!(strip(heard), written, "{heard}");
        }
        for said in [
            "Il est quelle heure ? Il a eu un heurt.",
            "Bah, ben, eh oui.",
            "EUH reste en capitales.",
            "Une vis de 5 mm.",
            "Um, it stays in French.",
        ] {
            assert_eq!(strip(said), said);
        }
        assert_eq!(
            strip_if("Euh, эээ, hum, d'accord.", "auto", true).as_deref(),
            Some("Hum, d'accord.")
        );
        for language in ["fr", "fr-FR"] {
            assert_eq!(
                strip_if("Heu... je ne sais pas", language, true).as_deref(),
                Some("Je ne sais pas"),
                "{language:?}"
            );
        }
        for language in ["auto", ""] {
            assert_eq!(
                strip_if("Das Heu ist trocken.", language, true).as_deref(),
                Some("Das Heu ist trocken."),
                "{language:?}"
            );
        }
    }

    #[test]
    fn explicitly_french_dictations_lose_hum_hmm_and_mmm() {
        let strip = |text| strip_if(text, "fr", true).unwrap();
        for (heard, written) in [
            ("Hum, bah, ben, eh oui.", "Bah, ben, eh oui."),
            ("Je pense, hmm, que oui.", "Je pense, que oui."),
            ("Mmm... d'accord", "D'accord"),
            ("Alors mmh on y va", "Alors on y va"),
            ("Hummm, c'est vrai.", "C'est vrai."),
        ] {
            assert_eq!(strip(heard), written, "{heard}");
        }
        for said in [
            "Une vis de 5 mm.",
            "HUM reste en capitales.",
            "Humour, humain",
        ] {
            assert_eq!(strip(said), said);
        }
        for language in ["auto", ""] {
            assert_eq!(
                strip_if("Hum, hmm, mmm.", language, true).as_deref(),
                Some("Hum, hmm, mmm."),
                "{language:?}"
            );
        }
    }

    #[test]
    fn only_english_dictations_apply_the_filter() {
        assert!(applies_to("en"));
        for language in ["de", "pt", "auto", ""] {
            assert!(!applies_to(language), "{language:?}");
        }
    }

    #[test]
    fn enabled_english_dictations_strip_their_fillers() {
        assert_eq!(
            strip_if("Um, please send the draft.", "en", true).as_deref(),
            Some("Please send the draft.")
        );
    }

    #[test]
    fn every_other_language_or_a_disabled_switch_keeps_the_words() {
        for (transcript, language) in [("Er kommt um acht Uhr.", "de"), ("Eu quero um café.", "pt")]
        {
            assert_eq!(strip_if(transcript, language, true), None, "{language:?}");
        }
        for language in ["auto", ""] {
            assert_eq!(
                strip_if("Um, please send the draft.", language, true).as_deref(),
                Some("Um, please send the draft."),
                "{language:?}"
            );
        }
        assert_eq!(strip_if("Um, please send the draft.", "en", false), None);
    }

    #[test]
    fn fillers_leave_with_their_commas_and_spaces() {
        assert_eq!(apply("So, um, we should go."), "So, we should go.");
        assert_eq!(apply("I think uh we should go."), "I think we should go.");
        assert_eq!(apply("I think, um."), "I think.");
        assert_eq!(apply("Well umm... maybe"), "Well maybe");
        assert_eq!(apply("It was, er, erm, fine"), "It was, fine");
        assert_eq!(apply("Done, uh"), "Done");
        assert_eq!(apply("(um, aside)"), "(aside)");
    }

    #[test]
    fn a_filler_that_started_a_sentence_hands_on_its_capital() {
        assert_eq!(apply("Um, so I think"), "So I think");
        assert_eq!(
            apply("Hello. Uh, we left. Ah. Then"),
            "Hello. We left. Then"
        );
        assert_eq!(apply("Uh, um, okay"), "Okay");
    }

    #[test]
    fn line_breaks_are_kept() {
        assert_eq!(apply("First line.\nUm, second"), "First line.\nSecond");
        assert_eq!(apply("one um\ntwo"), "one\ntwo");
    }

    #[test]
    fn other_words_are_left_alone() {
        for text in [
            "The umbrella is ahead of the error.",
            "Uhura said uh-huh.",
            "Take him to the ER.",
            "UM is a university.",
            "drum, Ahab, ermine",
            "Plain text, nothing to do.",
            "",
        ] {
            assert_eq!(apply(text), text);
        }
    }
}
