//! The Owner's writing assistant of a wiki: the AI chat of the site, one per
//! space, that reads, searches, suggests and changes that wiki's pages and
//! nothing else. This module holds its rules: the tools, their arguments,
//! the exact replacements of an edit, the body of a page apart from its
//! frontmatter (which the wiki keeps: context, reading order, publication),
//! the wiki's style guide (its voice and the conventions its pages share,
//! which the assistant keeps so the wiki speaks with one voice; not a page
//! template: each page's shape comes from its content) and the
//! context block of a turn, with the pages around the open one. The app
//! reads and writes the pages with the same checks as the editor of the
//! site.

use serde::Deserialize;
use serde_json::{json, Value};

use super::editing::parent_folder;
use super::site::ListedPage;
use crate::error::BackendError;
use crate::markdown_editing::without_frontmatter;

pub const LIST_TOOL: &str = "wiki_list_pages";
pub const READ_TOOL: &str = "wiki_read_page";
pub const SEARCH_TOOL: &str = "wiki_search";
pub const EDIT_TOOL: &str = "wiki_edit_page";
pub const WRITE_TOOL: &str = "wiki_write_page";
pub const CREATE_TOOL: &str = "wiki_create_page";
/// Saves the wiki's style guide. It writes no page, so it asks nothing.
pub const STYLE_TOOL: &str = "wiki_save_style";

pub const WIKI_READ_TOOLS: [&str; 3] = [LIST_TOOL, READ_TOOL, SEARCH_TOOL];
/// They ask for confirmation, with the change to check.
pub const WIKI_WRITE_TOOLS: [&str; 3] = [EDIT_TOOL, WRITE_TOOL, CREATE_TOOL];

/// Replacements of one `wiki_edit_page`.
pub const MAX_EDITS: usize = 50;
/// Longest page body the assistant writes, as the editor of the site.
pub const MAX_BODY_BYTES: usize = 2 * 1024 * 1024;
/// Messages of the wiki's chat the agent reads back, and that it keeps.
pub const MAX_KEPT_MESSAGES: usize = 200;

pub fn is_wiki_tool(name: &str) -> bool {
    WIKI_READ_TOOLS.contains(&name) || WIKI_WRITE_TOOLS.contains(&name) || name == STYLE_TOOL
}

pub fn is_wiki_write_tool(name: &str) -> bool {
    WIKI_WRITE_TOOLS.contains(&name)
}

fn arguments<T: for<'de> Deserialize<'de>>(tool: &str, value: &Value) -> Result<T, BackendError> {
    serde_json::from_value(value.clone()).map_err(|error| BackendError::invalid_input(format!("Argumentos inválidos para {tool}: {error}.")))
}

fn required(value: &str, what: &str) -> Result<String, BackendError> {
    let value = value.trim();
    if value.is_empty() {
        return Err(BackendError::invalid_input(format!("Falta {what}.")));
    }
    Ok(value.to_string())
}

/// `wiki_read_page`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadArgs {
    pub path: String,
}

/// `wiki_search`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchArgs {
    pub query: String,
}

/// One exact replacement of `wiki_edit_page`.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TextEdit {
    pub old_text: String,
    pub new_text: String,
}

/// `wiki_edit_page`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditArgs {
    pub path: String,
    pub edits: Vec<TextEdit>,
}

/// `wiki_write_page`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WriteArgs {
    pub path: String,
    pub content: String,
}

/// `wiki_create_page`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateArgs {
    pub folder: String,
    pub title: String,
    #[serde(default)]
    pub content: Option<String>,
    /// The page the new one follows in the reading order.
    #[serde(default)]
    pub after: Option<String>,
}

pub fn read_args(value: &Value) -> Result<ReadArgs, BackendError> {
    let args: ReadArgs = arguments(READ_TOOL, value)?;
    Ok(ReadArgs { path: required(&args.path, "path")? })
}

pub fn search_args(value: &Value) -> Result<SearchArgs, BackendError> {
    let args: SearchArgs = arguments(SEARCH_TOOL, value)?;
    Ok(SearchArgs { query: required(&args.query, "query")? })
}

pub fn edit_args(value: &Value) -> Result<EditArgs, BackendError> {
    let args: EditArgs = arguments(EDIT_TOOL, value)?;
    if args.edits.is_empty() || args.edits.len() > MAX_EDITS {
        return Err(BackendError::invalid_input(format!("edits lleva entre 1 y {MAX_EDITS} reemplazos.")));
    }
    Ok(EditArgs { path: required(&args.path, "path")?, edits: args.edits })
}

pub fn write_args(value: &Value) -> Result<WriteArgs, BackendError> {
    let args: WriteArgs = arguments(WRITE_TOOL, value)?;
    check_body(&args.content)?;
    Ok(WriteArgs { path: required(&args.path, "path")?, content: args.content })
}

pub fn create_args(value: &Value) -> Result<CreateArgs, BackendError> {
    let args: CreateArgs = arguments(CREATE_TOOL, value)?;
    if let Some(content) = args.content.as_deref().filter(|content| !content.trim().is_empty()) {
        check_body(content)?;
    }
    Ok(CreateArgs {
        folder: args.folder.trim().trim_matches('/').to_string(),
        title: required(&args.title, "title")?,
        content: args.content.filter(|content| !content.trim().is_empty()),
        after: args.after.map(|after| after.trim().to_string()).filter(|after| !after.is_empty()),
    })
}

fn check_body(body: &str) -> Result<(), BackendError> {
    if body.trim().is_empty() {
        return Err(BackendError::invalid_input("El contenido de la página no puede quedar vacío."));
    }
    if body.len() > MAX_BODY_BYTES {
        return Err(BackendError::invalid_input("La página es demasiado grande."));
    }
    // The frontmatter is the wiki's: a body that starts one would add another.
    if body.trim_start().starts_with("---") {
        return Err(BackendError::invalid_input(
            "Escribí solo el cuerpo de la página, sin frontmatter (---): la wiki conserva sus propiedades.",
        ));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// The wiki's notes for its assistant: its rules and its style guide
// ---------------------------------------------------------------------------

/// Where the notes of each wiki's assistant are: a folder of the library
/// per wiki, outside what a space can publish (a hidden folder), so they
/// travel with the library and the Owner reads and corrects them in Notia.
pub const WIKI_AGENT_DIRECTORY: &str = ".agent/wikis";
/// Guidelines of one guide: small on purpose, as it goes in every turn.
pub const MAX_STYLE_NOTES: usize = 40;
pub const MAX_STYLE_NOTE_CHARS: usize = 400;
pub const MAX_STYLE_CHARS: usize = 6_000;
/// What a turn takes of the wiki's rules: they go in every turn.
pub const MAX_RULES_CHARS: usize = 12_000;

/// The folder of the assistant's notes of the space `space_id`.
fn wiki_agent_folder(space_id: &str) -> String {
    let name: String = space_id
        .trim()
        .chars()
        .map(|character| if character.is_ascii_alphanumeric() || character == '-' || character == '_' { character } else { '-' })
        .collect();
    let name = name.trim_matches('-');
    format!("{WIKI_AGENT_DIRECTORY}/{}", if name.is_empty() { "wiki" } else { name })
}

/// The note of the style guide of the space `space_id`, which the
/// assistant keeps.
pub fn style_path(space_id: &str) -> String {
    format!("{}/style.md", wiki_agent_folder(space_id))
}

/// The note of the rules of the space `space_id`, which the Owner writes:
/// the wiki's chat follows them as the agent follows `rules.md`.
pub fn rules_path(space_id: &str) -> String {
    format!("{}/rules.md", wiki_agent_folder(space_id))
}

/// What the note of the rules explains to the Owner when Notia creates it.
const RULES_EXPLANATION: &str = "La IA del chat de esta wiki sigue estas reglas en cada turno, como el agente sigue las reglas de la biblioteca (`.agent/memory/rules.md`), que en ese chat no se usan. Esta nota no se publica: no se ve ni se puede abrir desde la wiki.";

/// The note of the rules of a wiki that has none yet.
pub fn rules_template(wiki: &str) -> String {
    format!("# Reglas de la wiki «{wiki}»\n\n{RULES_EXPLANATION}\n\n")
}

/// The rules a turn of the wiki takes from its note: without frontmatter,
/// at most `MAX_RULES_CHARS`; none while it only has its headings and the
/// explanation Notia wrote.
pub fn rules_of(source: &str) -> Option<String> {
    let rules = without_frontmatter(source).trim();
    let written = rules.lines().map(str::trim).any(|line| !line.is_empty() && !line.starts_with('#') && line != RULES_EXPLANATION);
    if !written {
        return None;
    }
    if rules.chars().count() <= MAX_RULES_CHARS {
        return Some(rules.to_string());
    }
    let kept: String = rules.chars().take(MAX_RULES_CHARS).collect();
    Some(format!("{}\n[Las reglas siguen, pero son demasiado largas: se usan las primeras {MAX_RULES_CHARS} letras.]", kept.trim_end()))
}

/// The guidelines of a style guide: its `- ` or `* ` lines, as the
/// assistant wrote them or the Owner corrected them.
pub fn parse_style(source: &str) -> Vec<String> {
    without_frontmatter(source)
        .lines()
        .filter_map(|line| line.trim_start().strip_prefix("- ").or_else(|| line.trim_start().strip_prefix("* ")))
        .map(|note| note.trim().to_string())
        .filter(|note| !note.is_empty())
        .collect()
}

/// The note of a style guide with `notes`.
pub fn render_style(wiki: &str, notes: &[String]) -> String {
    let list: String = notes.iter().map(|note| format!("- {note}\n")).collect();
    format!(
        "# Estilo de la wiki «{wiki}»\n\nLa IA del chat de la wiki escribe y sigue esta guía para que la wiki tenga una sola voz: qué lenguaje usa y qué convenciones comparten sus páginas. No es un molde: la estructura de cada página sale de su contenido. Podés corregirla: cada línea que empieza con «- » es una pauta.\n\n{list}"
    )
}

/// `wiki_save_style`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StyleArgs {
    pub notes: Vec<String>,
}

/// The whole guide, one guideline per item, without repeated ones. Too
/// long a guide goes back to the model, to sum it up.
pub fn style_args(value: &Value) -> Result<StyleArgs, BackendError> {
    let args: StyleArgs = arguments(STYLE_TOOL, value)?;
    let mut notes: Vec<String> = Vec::with_capacity(args.notes.len());
    for note in args.notes {
        let note = note.split_whitespace().collect::<Vec<_>>().join(" ");
        let note = note.trim_start_matches(['-', '*']).trim().to_string();
        if note.is_empty() || notes.iter().any(|kept| kept.eq_ignore_ascii_case(&note)) {
            continue;
        }
        if note.chars().count() > MAX_STYLE_NOTE_CHARS {
            return Err(BackendError::invalid_input(format!("Cada pauta tiene como mucho {MAX_STYLE_NOTE_CHARS} caracteres: partila o resumila.")));
        }
        notes.push(note);
    }
    if notes.is_empty() {
        return Err(BackendError::invalid_input("La guía de estilo necesita al menos una pauta."));
    }
    let total: usize = notes.iter().map(|note| note.chars().count()).sum();
    if notes.len() > MAX_STYLE_NOTES || total > MAX_STYLE_CHARS {
        return Err(BackendError::invalid_input(format!(
            "La guía tiene como mucho {MAX_STYLE_NOTES} pautas y {MAX_STYLE_CHARS} caracteres: uní las parecidas y quitá las que sobran."
        )));
    }
    Ok(StyleArgs { notes })
}

// ---------------------------------------------------------------------------
// Pages
// ---------------------------------------------------------------------------

/// A page split in its frontmatter (with its closing line) and its body.
pub fn split_page(source: &str) -> (&str, &str) {
    let body = without_frontmatter(source);
    (&source[..source.len() - body.len()], body)
}

/// The page with `body` after the frontmatter `head` it had.
pub fn with_body(head: &str, body: &str) -> String {
    if head.is_empty() || head.ends_with('\n') {
        format!("{head}{body}")
    } else {
        format!("{head}\n{body}")
    }
}

/// The body of a new page: `content` as written when it starts with its
/// title, or else under `# title`.
pub fn new_page_body(title: &str, content: &str) -> String {
    let content = content.trim_start_matches(['\n', '\r']);
    if content.trim_start().starts_with("# ") {
        content.to_string()
    } else {
        format!("# {}\n\n{content}", super::editing::heading_text(title))
    }
}

/// One replacement as the confirmation shows it, with the lines of the body
/// it touches (from 1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppliedEdit {
    pub start_line: u32,
    pub end_line: u32,
    pub old_text: String,
    pub new_text: String,
}

fn line_at(text: &str, offset: usize) -> u32 {
    1 + text[..offset].matches('\n').count() as u32
}

/// Applies `edits` in order to `body`: each `oldText` must appear exactly
/// once in the text as the previous edits left it. Errors say what to fix,
/// so the model can try again.
pub fn apply_edits(body: &str, edits: &[TextEdit]) -> Result<(String, Vec<AppliedEdit>), BackendError> {
    let mut text = body.to_string();
    let mut applied = Vec::with_capacity(edits.len());
    for (index, edit) in edits.iter().enumerate() {
        let number = index + 1;
        if edit.old_text.is_empty() {
            return Err(BackendError::invalid_input(format!("El reemplazo {number} no tiene oldText.")));
        }
        if edit.old_text == edit.new_text {
            return Err(BackendError::invalid_input(format!("El reemplazo {number} no cambia nada.")));
        }
        let mut found = text.match_indices(&edit.old_text);
        let Some((start, _)) = found.next() else {
            return Err(BackendError::invalid_input(format!(
                "El oldText del reemplazo {number} no aparece en la página. Leela de nuevo con {READ_TOOL} y copiá el texto exacto."
            )));
        };
        if found.next().is_some() {
            return Err(BackendError::invalid_input(format!(
                "El oldText del reemplazo {number} aparece más de una vez. Sumale texto de alrededor para que sea único."
            )));
        }
        let start_line = line_at(&text, start);
        let end_line = line_at(&text, start + edit.old_text.len());
        text.replace_range(start..start + edit.old_text.len(), &edit.new_text);
        applied.push(AppliedEdit { start_line, end_line, old_text: edit.old_text.clone(), new_text: edit.new_text.clone() });
    }
    if text.len() > MAX_BODY_BYTES {
        return Err(BackendError::invalid_input("La página quedaría demasiado grande."));
    }
    Ok((text, applied))
}

/// `wiki_list_pages`: the wiki in reading order. `pending` says which pages
/// have changes readers do not see until Merge.
pub fn pages_view(name: &str, roots: &[String], pages: &[ListedPage<'_>], pending: impl Fn(&str) -> bool) -> Value {
    let pages: Vec<Value> = pages
        .iter()
        .map(|page| {
            json!({
                "path": page.path,
                "title": page.title,
                "folder": parent_folder(page.path),
                "published": !page.draft,
                "pendingChanges": pending(page.path),
            })
        })
        .collect();
    json!({ "wiki": name, "folders": roots, "pageCount": pages.len(), "pages": pages })
}

/// Pages on each side of the open one whose beginning goes in the turn.
pub const AROUND_DISTANCE: usize = 2;
/// Characters of the beginning of each of those pages.
pub const AROUND_EXCERPT_CHARS: usize = 1_500;

/// A page near another one in the reading order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Around<'a> {
    /// How far (negative before it, positive after it).
    pub offset: isize,
    pub path: &'a str,
    pub title: &'a str,
}

impl Around<'_> {
    /// «anterior», «siguiente», «2 antes», «2 después».
    pub fn position(&self) -> String {
        match self.offset {
            -1 => "anterior".to_string(),
            1 => "siguiente".to_string(),
            offset if offset < 0 => format!("{} antes", -offset),
            offset => format!("{offset} después"),
        }
    }
}

/// The pages up to `distance` before and after `path` in the reading
/// order `pages` (`(path, title)`), nearest first on each side.
pub fn pages_around<'a>(pages: &[(&'a str, &'a str)], path: &str, distance: usize) -> Vec<Around<'a>> {
    let Some(index) = pages.iter().position(|(page, _)| page.eq_ignore_ascii_case(path)) else {
        return Vec::new();
    };
    let before = (1..=distance).filter_map(|step| index.checked_sub(step).map(|at| (-(step as isize), at)));
    let after = (1..=distance).map(|step| (step as isize, index + step)).filter(|(_, at)| *at < pages.len());
    before.chain(after).map(|(offset, at)| Around { offset, path: pages[at].0, title: pages[at].1 }).collect()
}

/// The beginning of a page's body, up to `max_chars`, cut at a line.
pub fn excerpt(source: &str, max_chars: usize) -> String {
    let body = without_frontmatter(source).trim();
    if body.chars().count() <= max_chars {
        return body.to_string();
    }
    let cut: String = body.chars().take(max_chars).collect();
    let cut = cut.rsplit_once('\n').map_or(cut.as_str(), |(head, _)| head).trim_end();
    format!("{cut}\n[…]")
}

/// The context of a turn of the wiki's chat.
pub struct TurnContext<'a> {
    pub wiki: &'a str,
    pub page_count: usize,
    /// The page the Owner has open: `(path, title)`.
    pub open_page: Option<(&'a str, &'a str)>,
    /// The pages around it with the beginning of each.
    pub around: Vec<(Around<'a>, String)>,
    /// The wiki's style guide.
    pub style: Vec<String>,
    /// Where the guide is, for the Owner.
    pub style_path: String,
    /// Whether the Owner wrote rules for the wiki: they go with the
    /// agent's rules, not here.
    pub has_rules: bool,
    /// Where the rules are, for the Owner.
    pub rules_path: String,
}

/// The context block of a turn: which wiki, the page the Owner has open,
/// the beginning of the pages around it (their language and how they
/// present things) and the wiki's style guide. The pages themselves come
/// from the tools.
pub fn context_block(turn: &TurnContext<'_>) -> String {
    let TurnContext { wiki, page_count, .. } = turn;
    let mut text = format!(
        "Sos el asistente de escritura de la wiki «{wiki}» ({page_count} páginas), en el sitio de la wiki con su Owner. Este chat es de toda la wiki: sigue entre las páginas.\n"
    );
    match turn.open_page {
        Some((path, title)) => text.push_str(&format!("Página abierta ahora: «{title}» ({path}).\n")),
        None => text.push_str("No hay una página abierta ahora.\n"),
    }
    text.push_str("Solo trabajás sobre esta wiki, con sus herramientas wiki_*; no tenés la biblioteca, la memoria ni otras herramientas de Notia.\n");
    if !turn.around.is_empty() {
        text.push_str("\nPáginas de alrededor de la abierta, en el orden de lectura (el principio de cada una). Lo que escribas en la abierta sigue su lenguaje y continúa desde lo que ya explican, sin repetirlo. Su estructura no es un molde: la de la abierta sale de su propio contenido:\n");
        for (page, beginning) in &turn.around {
            text.push_str(&format!("\n### {} — «{}» ({})\n{beginning}\n", page.position(), page.title, page.path));
        }
    }
    if turn.has_rules {
        text.push_str(&format!(
            "\nEsta wiki tiene reglas propias: son las «Reglas de esta wiki» de tus reglas y valen por encima de la guía de estilo. Las escribe el Owner en Notia, en la nota {} de la biblioteca, que no se publica.\n",
            turn.rules_path
        ));
    } else {
        text.push_str(&format!(
            "\nEsta wiki no tiene reglas propias. El Owner las escribe en Notia, en la nota {} de la biblioteca (no se publica; la abre en Configuraciones → Publicar → «Reglas de la IA»).\n",
            turn.rules_path
        ));
    }
    text.push_str("Si el Owner te pide una regla permanente para la wiki, decile que la agregue en esa nota: vos no la escribís. Cómo se escribe la wiki sí va a tu guía de estilo.\n");
    text.push_str(&format!("\nGuía de estilo de esta wiki (tu memoria de su voz y sus convenciones, no un molde de página; está en la nota {} de la biblioteca):\n", turn.style_path));
    if turn.style.is_empty() {
        text.push_str(&format!(
            "Todavía no hay guía. Antes de escribir o sugerir cambios, leé dos o tres páginas representativas y guardá con {STYLE_TOOL} qué lenguaje usan y qué convenciones comparten.\n"
        ));
    } else {
        for note in &turn.style {
            text.push_str(&format!("- {note}\n"));
        }
    }
    text
}

/// What the person sees in the confirmation of a whole page.
pub fn write_summary(title: &str, published: bool) -> String {
    if published {
        format!("Reescribir «{title}» (queda pendiente hasta Merge)")
    } else {
        format!("Reescribir «{title}»")
    }
}

/// What the person sees in the confirmation of an edit.
pub fn edit_summary(title: &str, count: usize, published: bool) -> String {
    let changes = if count == 1 { "1 cambio".to_string() } else { format!("{count} cambios") };
    if published {
        format!("Editar «{title}»: {changes} (queda pendiente hasta Merge)")
    } else {
        format!("Editar «{title}»: {changes}")
    }
}

/// What the tool tells the model about where a change went.
pub fn saved_note(pending: bool) -> &'static str {
    if pending {
        "La página está publicada: el cambio quedó como versión pendiente. Los lectores la ven igual hasta que el Owner haga Merge."
    } else {
        "Guardado en la página (es un borrador: los lectores no la ven hasta publicarla)."
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edit(old: &str, new: &str) -> TextEdit {
        TextEdit { old_text: old.into(), new_text: new.into() }
    }

    #[test]
    fn the_frontmatter_stays_out_of_the_body() {
        let source = "---\ncontexto: \"#Publico\"\n---\n# Uno\nTexto\n";
        let (head, body) = split_page(source);
        assert_eq!(head, "---\ncontexto: \"#Publico\"\n---\n");
        assert_eq!(body, "# Uno\nTexto\n");
        assert_eq!(with_body(head, "# Dos\n"), "---\ncontexto: \"#Publico\"\n---\n# Dos\n");
        assert_eq!(split_page("# Sin\n"), ("", "# Sin\n"));
    }

    #[test]
    fn each_edit_replaces_one_exact_place() {
        let (text, applied) = apply_edits("# Uno\nhola\nchau\n", &[edit("hola", "buenas"), edit("chau\n", "chau\nmás\n")]).expect("edits");
        assert_eq!(text, "# Uno\nbuenas\nchau\nmás\n");
        assert_eq!((applied[0].start_line, applied[0].end_line), (2, 2));
        assert_eq!((applied[1].start_line, applied[1].end_line), (3, 4));
    }

    #[test]
    fn a_missing_or_repeated_text_goes_back_to_the_model() {
        assert!(apply_edits("a a", &[edit("a", "b")]).expect_err("repeated").message.contains("más de una vez"));
        assert!(apply_edits("a", &[edit("x", "b")]).expect_err("missing").message.contains("no aparece"));
        assert!(apply_edits("a", &[edit("", "b")]).is_err());
        assert!(apply_edits("a", &[edit("a", "a")]).is_err());
    }

    #[test]
    fn a_body_with_its_own_frontmatter_is_refused() {
        assert!(write_args(&json!({ "path": "W/a.md", "content": "---\nx: 1\n---\n# A" })).is_err());
        assert!(write_args(&json!({ "path": "W/a.md", "content": "  " })).is_err());
        assert!(write_args(&json!({ "path": "W/a.md", "content": "# A\n" })).is_ok());
        assert!(edit_args(&json!({ "path": "W/a.md", "edits": [] })).is_err());
    }

    #[test]
    fn a_new_page_starts_with_its_title() {
        assert_eq!(new_page_body("Guía  rápida", "Paso 1"), "# Guía rápida\n\nPaso 1");
        assert_eq!(new_page_body("Guía", "# Otra\nTexto"), "# Otra\nTexto");
        let args = create_args(&json!({ "folder": "/Wiki/", "title": "Nueva", "content": " ", "after": "" })).expect("args");
        assert_eq!((args.folder.as_str(), args.content, args.after), ("Wiki", None, None));
    }

    #[test]
    fn the_list_says_what_is_published_and_pending() {
        let pages = [
            ListedPage { path: "Wiki/a.md", title: "A", source: "", draft: false },
            ListedPage { path: "Wiki/sub/b.md", title: "B", source: "", draft: true },
        ];
        let view = pages_view("Wiki", &["Wiki".into()], &pages, |path| path == "Wiki/a.md");
        assert_eq!(view["pageCount"], 2);
        assert_eq!(view["pages"][0]["pendingChanges"], true);
        assert_eq!(view["pages"][1]["published"], false);
        assert_eq!(view["pages"][1]["folder"], "Wiki/sub");
    }

    #[test]
    fn the_turn_sees_the_pages_around_the_open_one_and_the_style_guide() {
        let pages = [("W/a.md", "A"), ("W/b.md", "B"), ("W/c.md", "C"), ("W/d.md", "D"), ("W/e.md", "E")];
        let around = pages_around(&pages, "w/c.md", 2);
        let named: Vec<(String, &str)> = around.iter().map(|page| (page.position(), page.title)).collect();
        assert_eq!(named, [("anterior".to_string(), "B"), ("2 antes".to_string(), "A"), ("siguiente".to_string(), "D"), ("2 después".to_string(), "E")]);
        assert_eq!(pages_around(&pages, "W/a.md", 2).iter().map(|page| page.title).collect::<Vec<_>>(), ["B", "C"]);
        assert!(pages_around(&pages, "W/x.md", 2).is_empty());

        assert_eq!(excerpt("---\nx: 1\n---\n# A\nCorto.\n", 100), "# A\nCorto.");
        assert_eq!(excerpt("# A\nlínea uno\nlínea dos\n", 15), "# A\nlínea uno\n[…]");

        let turn = TurnContext {
            wiki: "Wiki",
            page_count: 5,
            open_page: Some(("W/c.md", "C")),
            around: vec![(around[0], "# B\nUsted configura…".to_string())],
            style: vec!["Tutea al lector.".to_string()],
            style_path: style_path("wiki"),
            has_rules: true,
            rules_path: rules_path("wiki"),
        };
        let text = context_block(&turn);
        assert!(text.contains("«C» (W/c.md)"));
        assert!(text.contains("### anterior — «B» (W/b.md)\n# B\nUsted configura…"));
        assert!(text.contains("Su estructura no es un molde") && text.contains("no un molde de página"));
        assert!(text.contains("nota .agent/wikis/wiki/style.md") && text.contains("- Tutea al lector."));
        assert!(text.contains("tiene reglas propias") && text.contains("nota .agent/wikis/wiki/rules.md"));
        let empty = context_block(&TurnContext { open_page: None, around: Vec::new(), style: Vec::new(), has_rules: false, ..turn });
        assert!(empty.contains("No hay una página abierta") && empty.contains("Todavía no hay guía") && empty.contains(STYLE_TOOL));
        assert!(empty.contains("no tiene reglas propias") && empty.contains("«Reglas de la IA»"));
        assert!(!empty.contains("Páginas de alrededor"));
    }

    #[test]
    fn the_style_guide_is_a_short_list_the_owner_can_correct() {
        assert_eq!(style_path("wiki"), ".agent/wikis/wiki/style.md");
        assert_eq!(style_path("../Mi wiki"), ".agent/wikis/Mi-wiki/style.md");
        assert_eq!(style_path("///"), ".agent/wikis/wiki/style.md");
        let args = style_args(&json!({ "notes": ["  Tutea   al lector. ", "- Títulos en infinitivo.", "tutea al lector.", ""] })).expect("args");
        assert_eq!(args.notes, ["Tutea al lector.", "Títulos en infinitivo."]);
        let note = render_style("Curso", &args.notes);
        assert!(note.starts_with("# Estilo de la wiki «Curso»"));
        // The Owner's corrections are read back, with `*` lines too.
        let corrected = format!("{note}* Ejemplos en Python.\nTexto suelto.\n");
        assert_eq!(parse_style(&corrected), ["Tutea al lector.", "Títulos en infinitivo.", "Ejemplos en Python."]);
        assert!(style_args(&json!({ "notes": [] })).is_err());
        assert!(style_args(&json!({ "notes": ["x".repeat(MAX_STYLE_NOTE_CHARS + 1)] })).is_err());
        assert!(style_args(&json!({ "notes": (0..=MAX_STYLE_NOTES).map(|index| format!("Pauta {index}")).collect::<Vec<_>>() })).is_err());
    }

    #[test]
    fn the_rules_of_a_wiki_are_a_hidden_note_the_owner_writes() {
        assert_eq!(rules_path("curso-rust"), ".agent/wikis/curso-rust/rules.md");
        assert_eq!(rules_path("../x"), ".agent/wikis/x/rules.md");
        // Out of what a space may publish.
        assert!(crate::public_spaces::publishable_path(&rules_path("curso-rust")).is_none());
        let template = rules_template("Curso");
        assert!(template.starts_with("# Reglas de la wiki «Curso»"));
        // A note with only what Notia wrote has no rules yet.
        assert_eq!(rules_of(&template), None);
        assert_eq!(rules_of("---\ncontexto: x\n---\n\n"), None);
        let written = format!("{template}- Cada página termina con ejercicios.\n");
        assert_eq!(rules_of(&format!("---\ncontexto: x\n---\n{written}")).as_deref(), Some(written.trim()));
        let long = rules_of(&"a".repeat(MAX_RULES_CHARS + 10)).expect("rules");
        assert!(long.starts_with(&"a".repeat(MAX_RULES_CHARS)) && long.contains("demasiado largas"));
    }
}
