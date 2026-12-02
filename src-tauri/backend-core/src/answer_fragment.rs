//! Answers that are only a stray piece of data: one technical word in
//! lowercase («mappings») or a bare timestamp («2026-12-02T02:34:26.700Z»).
//! A model sometimes writes such a word on a line of its own before its
//! answer («plan», blank line, the answer), or ends the round with only the
//! fragment (seen with DeepSeek V4 Pro on Ollama Cloud and thinking off,
//! on Telegram and in the chat). The agent drops the word before an answer
//! ([`without_stray_lead`]) and asks the round again when nothing else
//! came ([`answer_fragment`]), as «reintentá» did (see
//! `agent::run_agent_inner`).
//!
//! A real answer that happens to be one bare word (a file name, a code)
//! costs one more round, where the model says it in a sentence.

use std::sync::OnceLock;

use regex::Regex;

/// Longest text taken as a fragment; past it, it is an answer.
const MAX_FRAGMENT_CHARS: usize = 64;

/// What kind of stray piece an answer is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnswerFragment {
    /// «2026-12-02T02:34:26.700Z», «2026-12-02 02:34».
    Timestamp,
    /// «mappings», «created_at», «data.items»: a lowercase technical word.
    /// Links are not words: they are never dropped.
    Word,
}

impl AnswerFragment {
    /// How the turn's log names it, never with the text.
    pub fn label(self) -> &'static str {
        match self {
            Self::Timestamp => "una fecha y hora suelta",
            Self::Word => "una palabra suelta",
        }
    }
}

fn timestamp() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| {
        Regex::new(r"^\d{4}-\d{2}-\d{2}[T ]\d{2}:\d{2}(:\d{2}(\.\d+)?)?(Z|[+-]\d{2}:?\d{2})?$")
            .expect("valid pattern")
    })
}

fn technical_word() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| Regex::new(r"^[a-z][A-Za-z0-9_.\-]*$").expect("valid pattern"))
}

/// The answer without the quotes, code marks or bold around it, nor a
/// final period.
fn bare(answer: &str) -> &str {
    let wrappers: &[char] = &['`', '"', '\'', '*', '_', '«', '»', '“', '”'];
    answer
        .trim()
        .trim_end_matches('.')
        .trim_matches(wrappers)
        .trim_end_matches('.')
        .trim()
}

/// The kind of fragment `answer` is, if it is only one: a single token
/// (no spaces) that is a timestamp, or a word that starts in lowercase and
/// has only ASCII letters, digits and `_ . -`. Answers in Spanish
/// start with a capital, an opening mark or an emoji, carry accents or
/// spaces, and are never taken.
pub fn answer_fragment(answer: &str) -> Option<AnswerFragment> {
    let text = bare(answer);
    if text.is_empty() || text.chars().count() > MAX_FRAGMENT_CHARS {
        return None;
    }
    if timestamp().is_match(text) {
        return Some(AnswerFragment::Timestamp);
    }
    (!text.contains(char::is_whitespace) && technical_word().is_match(text))
        .then_some(AnswerFragment::Word)
}

/// The answer after a stray word on its own first line: «plan», then a
/// line break and the real answer. Only a technical word is dropped (a
/// timestamp or a link may be part of the answer), and only when an answer
/// follows it.
pub fn without_stray_lead(answer: &str) -> Option<&str> {
    let answer = answer.trim_start();
    let (first, rest) = answer.split_once('\n')?;
    let rest = rest.trim();
    (answer_fragment(first) == Some(AnswerFragment::Word) && !rest.is_empty()).then_some(rest)
}

/// What the agent is told to answer again after a fragment.
pub fn fragment_correction(answer: &str) -> String {
    format!(
        "Tu respuesta fue solo «{}», un dato suelto que no responde el pedido. Respondé ahora el último mensaje de la persona con oraciones completas, usando los resultados que ya tenés o las herramientas que necesites. Si ese dato era justo la respuesta, decilo en una oración.",
        bare(answer)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stray_words_and_timestamps_are_fragments() {
        assert_eq!(answer_fragment("mappings"), Some(AnswerFragment::Word));
        assert_eq!(answer_fragment("  mappings\n"), Some(AnswerFragment::Word));
        assert_eq!(answer_fragment("`created_at`"), Some(AnswerFragment::Word));
        assert_eq!(answer_fragment("data.items"), Some(AnswerFragment::Word));
        assert_eq!(answer_fragment("article"), Some(AnswerFragment::Word));
        assert_eq!(
            answer_fragment("2026-12-02T02:34:26.700Z"),
            Some(AnswerFragment::Timestamp)
        );
        assert_eq!(
            answer_fragment("\"2026-12-02T02:34:26Z\""),
            Some(AnswerFragment::Timestamp)
        );
        assert_eq!(
            answer_fragment("2026-12-02 02:34"),
            Some(AnswerFragment::Timestamp)
        );
        assert_eq!(
            answer_fragment("2026-12-02T02:34:26-03:00"),
            Some(AnswerFragment::Timestamp)
        );
    }

    #[test]
    fn answers_are_not_fragments() {
        for answer in [
            "Listo.",
            "Hola 👋 ¿Qué necesitás?",
            "¡Dale!",
            "Sí",
            "sí",
            "No",
            "42",
            "$ 3.500",
            "Este mes llevás $ 161.300 gastados.",
            "mappings y algo más",
            "2026-12-02",
            "ARS",
            "Supermercado",
            "https://dolarapi.com/v1/dolares",
            "",
            "   ",
        ] {
            assert_eq!(answer_fragment(answer), None, "{answer:?}");
        }
        let long = "a".repeat(MAX_FRAGMENT_CHARS + 1);
        assert_eq!(answer_fragment(&long), None);
    }

    #[test]
    fn a_stray_word_before_the_answer_is_dropped() {
        let answer = "plan\n\nPara mañana no tenés nada agendado.";
        assert_eq!(
            without_stray_lead(answer),
            Some("Para mañana no tenés nada agendado.")
        );
        assert_eq!(
            without_stray_lead("article\nNo es necesario."),
            Some("No es necesario.")
        );
        assert_eq!(without_stray_lead("Hola\n\n¿Qué necesitás?"), None);
        assert_eq!(
            without_stray_lead("mappings"),
            None,
            "nothing after it: asked again instead"
        );
        assert_eq!(without_stray_lead("mappings\n\n"), None);
        assert_eq!(
            without_stray_lead("2026-12-02T02:34:26Z\nEs la hora de la carga."),
            None
        );
        assert_eq!(
            without_stray_lead("https://dolarapi.com\n\nDe ahí sale."),
            None
        );
        assert_eq!(without_stray_lead("Listo.\nplan"), None);
    }

    #[test]
    fn the_correction_quotes_the_fragment() {
        let correction = fragment_correction("`mappings`.");
        assert!(
            correction.starts_with("Tu respuesta fue solo «mappings»"),
            "{correction}"
        );
    }
}
