//! Multiple choice questions (`{% choice %}`) and exams (`{% exam %}`) on
//! the public page. A question is its text and a task list of options, the
//! checked ones right; the page script (`quizControls.ts`, the same as the
//! editor's) answers them. The right answers go in the page only when it
//! needs them: a question that gives feedback, or one inside an exam. An
//! exercise (`{% exercise %}`) groups, inside an exam, a title, its
//! statement and its questions.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use regex::Regex;

use super::{attribute, escape_attribute, escape_text, markdown, write_nodes, Node, PageContext};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ChoiceOption {
    pub text: String,
    pub correct: bool,
}

fn task_pattern() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| Regex::new(r"^\s{0,3}([-*+])\s+\[([ xX])\]\s+(.*)$").expect("task pattern"))
}

/// The question's text and the options of the task list that ends it.
pub(crate) fn split_choice(source: &str) -> (String, Vec<ChoiceOption>) {
    let lines: Vec<&str> = source.lines().collect();
    // Where the last run of task items starts; blank lines and indented
    // continuations stay in it, and another bullet starts another list.
    let mut start: Option<(usize, String)> = None;
    for (index, line) in lines.iter().enumerate() {
        if let Some(found) = task_pattern().captures(line) {
            if start.as_ref().is_none_or(|(_, bullet)| bullet != &found[1]) {
                start = Some((index, found[1].to_string()));
            }
        } else if !(line.trim().is_empty() || (start.is_some() && line.starts_with("  "))) {
            start = None;
        }
    }
    let Some((start, _)) = start else { return (source.trim().to_string(), Vec::new()) };
    let mut options: Vec<ChoiceOption> = Vec::new();
    for line in &lines[start..] {
        if let Some(found) = task_pattern().captures(line) {
            options.push(ChoiceOption { text: found[3].trim().to_string(), correct: &found[2] != " " });
        } else if let Some(last) = options.last_mut().filter(|_| !line.trim().is_empty()) {
            last.text.push(' ');
            last.text.push_str(line.trim());
        }
    }
    (lines[..start].join("\n").trim().to_string(), options)
}

/// Where the page script shows the grade of a question with several right answers.
const GRADE_RING: &str = "<span class=\"ps-quiz-ring\" data-quiz-ring role=\"img\" hidden></span>";

/// One line of Markdown as inline HTML.
fn inline_markdown(text: &str, context: &mut PageContext<'_>) -> String {
    let mut html = String::new();
    markdown::write_markdown(text, context, &mut html);
    let html = html.trim();
    match html.strip_prefix("<p>").and_then(|inner| inner.strip_suffix("</p>")) {
        Some(inner) => inner.to_string(),
        None => html.to_string(),
    }
}

/// The question as the reader answers it, or what it holds when it holds more than Markdown.
pub(super) fn write_choice(attributes: &BTreeMap<String, String>, children: &[Node], context: &mut PageContext<'_>, output: &mut String) {
    let mut source = String::new();
    for child in children {
        match child {
            Node::Markdown(text) => source.push_str(text),
            Node::Block { .. } => {
                write_nodes(children, context, output);
                return;
            }
        }
    }
    let (question, options) = split_choice(&source);
    let multiple = options.iter().filter(|option| option.correct).count() > 1;
    let feedback = attribute(attributes, "feedback") != "false" && !context.in_exam;
    // Without feedback and outside an exam nothing grades it: the answers stay out of the page.
    let knows_answers = feedback || context.in_exam;
    output.push_str(&format!("<div class=\"ps-choice\" data-quiz-choice data-feedback=\"{feedback}\" data-multiple=\"{multiple}\">"));
    output.push_str("<div class=\"ps-choice-question\">");
    if !question.is_empty() {
        markdown::write_markdown(&question, context, output);
    }
    output.push_str("</div>");
    if multiple {
        output.push_str("<p class=\"ps-choice-hint\">Elegí todas las que correspondan.</p>");
    }
    let label = if question.is_empty() { "Opciones".to_string() } else { question.lines().next().unwrap_or_default().to_string() };
    output.push_str(&format!(
        "<ul class=\"ps-choice-options\" role=\"{}\" aria-label=\"{}\">",
        if multiple { "group" } else { "radiogroup" },
        escape_attribute(&label)
    ));
    for option in &options {
        let correct = if knows_answers { format!(" data-correct=\"{}\"", option.correct) } else { String::new() };
        output.push_str(&format!(
            "<li><label class=\"ps-choice-option\" data-quiz-row><input type=\"{}\" data-quiz-option{correct}><span class=\"ps-choice-text\">{}</span></label></li>",
            if multiple { "checkbox" } else { "radio" },
            inline_markdown(&option.text, context)
        ));
    }
    output.push_str("</ul><div class=\"ps-choice-foot\">");
    if multiple && feedback {
        output.push_str("<button type=\"button\" class=\"ps-choice-check\" data-quiz-check>Comprobar</button>");
    }
    if multiple {
        output.push_str(GRADE_RING);
    }
    output.push_str("<p class=\"ps-choice-result\" data-quiz-result role=\"status\" aria-live=\"polite\"></p></div></div>\n");
}

/// Its blocks and questions, and «Enviar» to grade them.
pub(super) fn write_exam(attributes: &BTreeMap<String, String>, children: &[Node], context: &mut PageContext<'_>, output: &mut String) {
    let title = attribute(attributes, "title").trim();
    let reveal = attribute(attributes, "reveal") != "false";
    output.push_str(&format!(
        "<div class=\"ps-exam\" data-quiz-exam data-reveal=\"{reveal}\" role=\"group\" aria-label=\"{}\">",
        escape_attribute(if title.is_empty() { "Examen" } else { title })
    ));
    if !title.is_empty() {
        output.push_str(&format!("<div class=\"ps-exam-head\"><span class=\"ps-exam-title\">{}</span></div>", escape_text(title)));
    }
    output.push_str("<div class=\"ps-exam-body\">");
    let outer = context.in_exam;
    context.in_exam = true;
    write_nodes(children, context, output);
    context.in_exam = outer;
    output.push_str("</div><div class=\"ps-exam-foot\"><button type=\"button\" class=\"ps-exam-submit\" data-quiz-submit>Enviar</button><button type=\"button\" class=\"ps-exam-retry\" data-quiz-retry hidden>Reintentar</button><span class=\"ps-quiz-ring ps-exam-ring\" data-quiz-ring role=\"img\" hidden></span><p class=\"ps-exam-score\" data-quiz-score role=\"status\" aria-live=\"polite\"></p></div></div>\n");
}

/// A title, the statement under it and its questions.
pub(super) fn write_exercise(attributes: &BTreeMap<String, String>, children: &[Node], context: &mut PageContext<'_>, output: &mut String) {
    let title = attribute(attributes, "title").trim();
    output.push_str("<section class=\"ps-exercise\"");
    if !title.is_empty() {
        output.push_str(&format!(" aria-label=\"{}\"><div class=\"ps-exercise-title\">{}</div", escape_attribute(title), escape_text(title)));
    }
    output.push_str("><div class=\"ps-exercise-body\">");
    write_nodes(children, context, output);
    output.push_str("</div></section>\n");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn option(text: &str, correct: bool) -> ChoiceOption {
        ChoiceOption { text: text.to_string(), correct }
    }

    #[test]
    fn the_last_task_list_is_the_options() {
        let (question, options) = split_choice("¿Cuál?\n\n- [ ] uno\n- [x] **dos**\n  sigue\n\n- [X] tres\n");
        assert_eq!(question, "¿Cuál?");
        assert_eq!(options, vec![option("uno", false), option("**dos** sigue", true), option("tres", true)]);
        // Another bullet is another list, as in the editor.
        let (question, options) = split_choice("Elegí:\n\n- algo\n\n* [x] a\n");
        assert_eq!(question, "Elegí:\n\n- algo");
        assert_eq!(options, vec![option("a", true)]);
    }

    #[test]
    fn task_items_inside_the_question_are_not_options() {
        let (question, options) = split_choice("- [x] no\n\nTexto\n\n- [ ] sí\n");
        assert_eq!(question, "- [x] no\n\nTexto");
        assert_eq!(options, vec![option("sí", false)]);
        let (question, options) = split_choice("Solo una pregunta");
        assert_eq!((question.as_str(), options.len()), ("Solo una pregunta", 0));
    }
}
