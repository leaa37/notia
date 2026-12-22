//! What the Owner may change in a public space from its site: which notes
//! and folders, the name and first text of a new page, and how a page is
//! linked into the reading order (`nextPage` / `previousPage`). The app
//! reads and writes the files; the rules are here.

use super::{in_items, publishable_path, ItemKind, SpaceItem, PUBLIC_CONTEXT_TAG, PUBLISHED_PROPERTY};
use crate::markdown_editing::with_property;
use crate::page_links::{extract_link_path, frontmatter_value, resolve_link_path};
use crate::prompt::strip_frontmatter;

/// Title of the first page of a new group or folder.
pub const FIRST_PAGE_TITLE: &str = "Nueva página";
const MAX_NAME_CHARS: usize = 120;
const FORBIDDEN_NAME_CHARACTERS: [char; 9] = ['/', '\\', ':', '*', '?', '"', '<', '>', '|'];

/// A file or folder name from what the Owner typed: separators and the
/// characters a file system refuses become `-`, spaces collapse and a
/// leading dot goes. `None` when nothing usable is left or it is too long.
pub fn entry_name(title: &str) -> Option<String> {
    let replaced: String = title
        .chars()
        .map(|character| if FORBIDDEN_NAME_CHARACTERS.contains(&character) || character.is_control() { '-' } else { character })
        .collect();
    let name = replaced.split_whitespace().collect::<Vec<_>>().join(" ");
    let name = name.trim_start_matches('.').trim().trim_end_matches('.').trim().to_string();
    (!name.is_empty() && !name.chars().all(|character| character == '-') && name.chars().count() <= MAX_NAME_CHARS).then_some(name)
}

/// The title as the page's heading: one line, without the characters that
/// would make it something else than a title.
pub fn heading_text(title: &str) -> String {
    title.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A new page: unpublished, with the public context and a heading.
pub fn new_page_source(title: &str, created_at_ms: u64) -> String {
    format!(
        "---\ncreatedAt: {created_at_ms}\nnextPage: N/A\npreviousPage: N/A\ncontexto: \"{PUBLIC_CONTEXT_TAG}\"\n{PUBLISHED_PROPERTY}: false\n---\n# {}\n",
        heading_text(title)
    )
}

/// `source` with `title` as the title the site reads (`document_title`):
/// its `title` property when it has one, or else its first `# ` heading.
/// A page with neither takes its title from its file name, so it stays
/// as it is.
pub fn with_title(source: &str, title: &str) -> String {
    let heading = heading_text(title);
    if heading.is_empty() {
        return source.to_string();
    }
    if frontmatter_value(source, "title").is_some_and(|current| !current.trim().is_empty()) {
        return with_property(source, "title", &heading).unwrap_or_else(|| source.to_string());
    }
    let body = strip_frontmatter(source);
    let mut offset = source.len() - body.len();
    for line in body.split_inclusive('\n') {
        let content = line.trim_end_matches(['\n', '\r']);
        let indent = &content[..content.len() - content.trim_start().len()];
        if content.trim_start().strip_prefix("# ").is_some_and(|text| !text.trim().is_empty()) {
            let ending = &line[content.len()..];
            return format!("{}{indent}# {heading}{ending}{}", &source[..offset], &source[offset + line.len()..]);
        }
        offset += line.len();
    }
    source.to_string()
}

/// The `nextPage` / `previousPage` value that points to `path`.
pub fn page_link(path: &str) -> String {
    format!("[[{path}]]")
}

/// The logical path `key` (`nextPage`, `previousPage`) of the note at
/// `path` points to.
pub fn linked_page(source: &str, path: &str, key: &str) -> Option<String> {
    let reference = extract_link_path(&frontmatter_value(source, key)?)?;
    resolve_link_path(&reference, path)
}

fn folders(items: &[SpaceItem]) -> impl Iterator<Item = &SpaceItem> {
    items.iter().filter(|item| item.kind == ItemKind::Folder)
}

/// Whether the Owner may edit, publish or delete the note at `path` from the
/// space: a note the space publishes, saved or a draft.
pub fn is_editable_page(items: &[SpaceItem], path: &str) -> bool {
    publishable_path(path).as_deref() == Some(path) && path.to_lowercase().ends_with(".md") && in_items(items, path)
}

/// Whether the Owner may add pages and folders inside `folder`: one of the
/// space's folders or a folder inside one.
pub fn is_creatable_folder(items: &[SpaceItem], folder: &str) -> bool {
    if publishable_path(folder).as_deref() != Some(folder) {
        return false;
    }
    let lower = folder.to_lowercase();
    folders(items).any(|item| {
        let root = item.path.to_lowercase();
        lower == root || lower.starts_with(&format!("{root}/"))
    })
}

/// Whether `folder` is one of the space's own folders: its subfolders are
/// the groups of the index.
pub fn is_space_folder(items: &[SpaceItem], folder: &str) -> bool {
    folders(items).any(|item| item.path.eq_ignore_ascii_case(folder))
}

/// Whether the Owner may delete `folder`, with all it holds, from the site:
/// a folder inside one the space publishes, never one of those (they leave
/// the space from Notia's settings).
pub fn is_deletable_folder(items: &[SpaceItem], folder: &str) -> bool {
    is_creatable_folder(items, folder) && !is_space_folder(items, folder)
}

/// Whether `path` is inside `folder`, at any depth, without distinguishing case.
pub fn is_inside(path: &str, folder: &str) -> bool {
    !folder.is_empty() && path.to_lowercase().starts_with(&format!("{}/", folder.to_lowercase()))
}

/// The page to show once the pages for which `gone` holds leave `order`:
/// the first one left after them, or else the last one before them.
pub fn page_after_removal(order: &[String], gone: impl Fn(&str) -> bool) -> Option<&str> {
    let first = order.iter().position(|page| gone(page))?;
    order[first..]
        .iter()
        .find(|page| !gone(page))
        .or_else(|| order[..first].iter().rev().find(|page| !gone(page)))
        .map(String::as_str)
}

/// The folder of the note at `path`; empty at the library root.
pub fn parent_folder(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(folder, _)| folder)
}

/// Where the Owner drops a page in the index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DropTarget {
    /// Right before this page, in its folder.
    BeforePage(String),
    /// Right after this page, in its folder.
    AfterPage(String),
    /// Right before the pages of this folder, in the folder that holds it.
    BeforeFolder(String),
    /// Right after the pages of this folder, in the folder that holds it.
    AfterFolder(String),
    /// At the end of this folder.
    Inside(String),
}

/// A page moved in the index: the folder it goes to and the reading order
/// of the space with it in its new place (its path still the old one).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedMove {
    pub folder: String,
    pub order: Vec<String>,
}

/// Where `page` goes when the Owner drops it on `target`, over the reading
/// order the index shows (`order`, every page of the space). Dropping it on
/// itself, or into the only folder it fills, leaves everything as it is.
pub fn plan_move(order: &[String], page: &str, target: &DropTarget) -> Result<PlannedMove, &'static str> {
    let Some(from) = order.iter().position(|path| path.eq_ignore_ascii_case(page)) else {
        return Err("Esa página no está en el índice.");
    };
    let unchanged = || PlannedMove { folder: parent_folder(&order[from]).to_string(), order: order.to_vec() };
    let mut rest: Vec<String> = order.iter().filter(|path| !path.eq_ignore_ascii_case(page)).cloned().collect();
    let page_at = |target: &str| rest.iter().position(|path| path.eq_ignore_ascii_case(target)).ok_or("Esa página no está en el índice.");
    let (folder, at) = match target {
        DropTarget::BeforePage(target) | DropTarget::AfterPage(target) if target.eq_ignore_ascii_case(page) => return Ok(unchanged()),
        DropTarget::BeforePage(target) => (parent_folder(&rest[page_at(target)?]).to_string(), page_at(target)?),
        DropTarget::AfterPage(target) => (parent_folder(&rest[page_at(target)?]).to_string(), page_at(target)? + 1),
        DropTarget::BeforeFolder(folder) => {
            let first = rest.iter().position(|path| is_inside(path, folder));
            match first {
                Some(first) => (parent_folder(folder).to_string(), first),
                None if is_inside(page, folder) => return Ok(unchanged()),
                None => return Err("Esa carpeta no tiene páginas."),
            }
        }
        DropTarget::AfterFolder(folder) => match rest.iter().rposition(|path| is_inside(path, folder)) {
            Some(last) => (parent_folder(folder).to_string(), last + 1),
            None if is_inside(page, folder) => return Ok(unchanged()),
            None => return Err("Esa carpeta no tiene páginas."),
        },
        DropTarget::Inside(folder) => match rest.iter().rposition(|path| is_inside(path, folder)) {
            Some(last) => (folder.clone(), last + 1),
            None if is_inside(page, folder) => return Ok(unchanged()),
            None => return Err("Esa carpeta no tiene páginas."),
        },
    };
    rest.insert(at, order[from].clone());
    Ok(PlannedMove { folder, order: rest })
}

const NOT_A_SIBLING: &str = "Una carpeta se ordena entre las páginas y carpetas de su mismo nivel.";

/// The reading order of the space with `folder` in a new place among its
/// siblings: its pages, all together and in their order, right before or
/// after `target`, a page or a folder of the folder that holds it. The
/// index shows a folder where its first page is in the reading order, so
/// this is its place; on disk it stays where it is. A group of the index
/// (`group`: a folder right inside one the space publishes) goes only next
/// to another group, since the index always shows the loose pages first.
/// Dropping it on itself leaves everything as it is.
pub fn plan_folder_move(order: &[String], folder: &str, target: &DropTarget, group: bool) -> Result<Vec<String>, &'static str> {
    if !order.iter().any(|path| is_inside(path, folder)) {
        return Err("Esa carpeta no tiene páginas.");
    }
    let parent = parent_folder(folder);
    let mut rest: Vec<String> = order.iter().filter(|path| !is_inside(path, folder)).cloned().collect();
    let at = match target {
        DropTarget::BeforeFolder(other) | DropTarget::AfterFolder(other) if other.eq_ignore_ascii_case(folder) => return Ok(order.to_vec()),
        DropTarget::BeforeFolder(other) | DropTarget::AfterFolder(other) => {
            if !parent_folder(other).eq_ignore_ascii_case(parent) {
                return Err(NOT_A_SIBLING);
            }
            let first = rest.iter().position(|path| is_inside(path, other)).ok_or("Esa carpeta no tiene páginas.")?;
            match target {
                DropTarget::AfterFolder(_) => rest.iter().rposition(|path| is_inside(path, other)).map_or(first, |last| last + 1),
                _ => first,
            }
        }
        DropTarget::BeforePage(page) | DropTarget::AfterPage(page) => {
            if group || !parent_folder(page).eq_ignore_ascii_case(parent) {
                return Err(NOT_A_SIBLING);
            }
            let at = rest.iter().position(|path| path.eq_ignore_ascii_case(page)).ok_or("Esa página no está en el índice.")?;
            if matches!(target, DropTarget::AfterPage(_)) { at + 1 } else { at }
        }
        DropTarget::Inside(_) => return Err(NOT_A_SIBLING),
    };
    let block = order.iter().filter(|path| is_inside(path, folder)).cloned();
    rest.splice(at..at, block);
    Ok(rest)
}

/// The `previousPage` and `nextPage` each page of `order` needs for the
/// reading order to be exactly `order`: one chain from the first page to
/// the last.
pub fn chain_links(order: &[String]) -> Vec<(&str, Option<&str>, Option<&str>)> {
    order
        .iter()
        .enumerate()
        .map(|(index, path)| {
            let previous = index.checked_sub(1).map(|before| order[before].as_str());
            (path.as_str(), previous, order.get(index + 1).map(String::as_str))
        })
        .collect()
}

/// The reading-order properties of a page.
pub const LINK_PROPERTIES: [&str; 2] = ["nextPage", "previousPage"];

/// The revision of a page's pending version (the changes of a published
/// page the Owner has not merged yet): it names its content.
pub fn pending_revision(content: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(content.as_bytes());
    let hex: String = digest.iter().take(16).map(|byte| format!("{byte:02x}")).collect();
    format!("pending-{hex}")
}

/// The reading-order links the pending version of the page at `path`
/// changes against its published note: `(key, published value, pending
/// value)`, with `N/A` for a missing one. Two values that point to the same
/// page are the same link.
pub fn changed_links(published: &str, pending: &str, path: &str) -> Vec<(&'static str, String, String)> {
    LINK_PROPERTIES
        .into_iter()
        .filter_map(|key| {
            let target = |source: &str| linked_page(source, path, key).map(|target| target.to_lowercase());
            if target(published) == target(pending) {
                return None;
            }
            let value = |source: &str| frontmatter_value(source, key).filter(|value| !value.trim().is_empty()).unwrap_or_else(|| "N/A".to_string());
            Some((key, value(published), value(pending)))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_folders_inside_the_published_ones_are_deleted() {
        let items = vec![SpaceItem { path: "Curso".to_string(), kind: ItemKind::Folder }];
        assert!(is_deletable_folder(&items, "Curso/Guias"));
        assert!(is_deletable_folder(&items, "Curso/Guias/Avanzado"));
        assert!(!is_deletable_folder(&items, "Curso"));
        assert!(!is_deletable_folder(&items, "Otra"));
        assert!(!is_deletable_folder(&items, "Curso/../Otra"));
        assert!(is_inside("curso/guias/Uno.md", "Curso/Guias"));
        assert!(!is_inside("Curso/GuiasViejas/Uno.md", "Curso/Guias"));
        assert!(!is_inside("Curso/Uno.md", ""));
    }

    #[test]
    fn after_a_removal_the_next_page_left_is_shown() {
        let order: Vec<String> = ["A.md", "G/B.md", "G/C.md", "D.md"].iter().map(|page| page.to_string()).collect();
        assert_eq!(page_after_removal(&order, |page| is_inside(page, "G")), Some("D.md"));
        assert_eq!(page_after_removal(&order, |page| page == "D.md"), Some("G/C.md"));
        assert_eq!(page_after_removal(&order, |page| page == "A.md"), Some("G/B.md"));
        assert_eq!(page_after_removal(&order, |_| true), None);
        assert_eq!(page_after_removal(&order, |page| page == "X.md"), None);
    }

    #[test]
    fn a_new_title_goes_where_the_site_reads_it() {
        let titled = "---\ntitle: Vieja\nnextPage: N/A\n---\n# Encabezado\n";
        assert_eq!(with_title(titled, "  Nueva   guía "), "---\ntitle: Nueva guía\nnextPage: N/A\n---\n# Encabezado\n");
        let headed = "---\ncontexto: \"#Publico\"\n---\nIntro\r\n\r\n# Vieja\r\nTexto\r\n# Otra\r\n";
        assert_eq!(with_title(headed, "Nueva"), "---\ncontexto: \"#Publico\"\n---\nIntro\r\n\r\n# Nueva\r\nTexto\r\n# Otra\r\n");
        assert_eq!(with_title("# Vieja", "Nueva"), "# Nueva");
        let untitled = "---\nnextPage: N/A\n---\nSolo texto\n## Subtítulo\n";
        assert_eq!(with_title(untitled, "Nueva"), untitled);
        assert_eq!(with_title(headed, "   "), headed);
        for source in [titled, headed, "# Vieja"] {
            assert_eq!(crate::gitbook_blocks::document_title(&with_title(source, "Nueva"), "x/archivo.md"), "Nueva");
        }
    }

    #[test]
    fn a_pending_version_names_its_content() {
        assert_eq!(pending_revision("a"), pending_revision("a"));
        assert_ne!(pending_revision("a"), pending_revision("b"));
        assert!(pending_revision("a").starts_with("pending-"));
    }

    #[test]
    fn only_links_to_another_page_count_as_changed() {
        let published = "---\nnextPage: \"[[Wiki/dos.md]]\"\npreviousPage: N/A\n---\n# Uno\n";
        let same_target = "---\nnextPage: \"[[dos]]\"\npreviousPage: N/A\n---\n# Uno, editada\n";
        assert!(changed_links(published, same_target, "Wiki/uno.md").is_empty());
        let moved = "---\nnextPage: \"[[Wiki/tres.md]]\"\npreviousPage: \"[[Wiki/cero.md]]\"\n---\n# Uno\n";
        assert_eq!(
            changed_links(published, moved, "Wiki/uno.md"),
            vec![
                ("nextPage", "[[Wiki/dos.md]]".to_string(), "[[Wiki/tres.md]]".to_string()),
                ("previousPage", "N/A".to_string(), "[[Wiki/cero.md]]".to_string()),
            ]
        );
    }

    fn items() -> Vec<SpaceItem> {
        vec![SpaceItem { path: "Curso".into(), kind: ItemKind::Folder }, SpaceItem { path: "Notas/guia.md".into(), kind: ItemKind::File }]
    }

    #[test]
    fn names_keep_what_a_file_system_accepts() {
        assert_eq!(entry_name("  Instalación   rápida "), Some("Instalación rápida".into()));
        assert_eq!(entry_name("a/b:c?"), Some("a-b-c-".into()));
        assert_eq!(entry_name("..oculta"), Some("oculta".into()));
        assert_eq!(entry_name("   "), None);
        assert_eq!(entry_name("///"), None);
        assert_eq!(entry_name(&"x".repeat(121)), None);
    }

    #[test]
    fn a_new_page_is_an_unpublished_public_note() {
        let source = new_page_source("  Primeros\npasos ", 7);
        assert!(source.starts_with("---\ncreatedAt: 7\n"));
        assert!(super::super::is_unpublished(&source));
        assert!(super::super::is_public_context(crate::library_graph::frontmatter_context(&source).as_deref()));
        assert!(source.ends_with("---\n# Primeros pasos\n"));
    }

    #[test]
    fn the_owner_only_reaches_what_the_space_publishes() {
        let items = items();
        assert!(is_editable_page(&items, "Curso/tema/uno.md"));
        assert!(is_editable_page(&items, "Notas/guia.md"));
        assert!(!is_editable_page(&items, "Notas/otra.md"));
        assert!(!is_editable_page(&items, "Curso/../secreto.md"));
        assert!(!is_editable_page(&items, "Curso/.agent/x.md"));
        assert!(!is_editable_page(&items, "Curso/imagen.png"));
        assert!(is_creatable_folder(&items, "Curso"));
        assert!(is_creatable_folder(&items, "curso/tema"));
        assert!(!is_creatable_folder(&items, "Notas"));
        assert!(!is_creatable_folder(&items, "Curso2"));
        assert!(!is_creatable_folder(&items, "Curso/../x"));
        assert!(is_space_folder(&items, "curso"));
        assert!(!is_space_folder(&items, "Curso/tema"));
    }

    fn course_order() -> Vec<String> {
        ["Curso/uno.md", "Curso/dos.md", "Curso/tema/tema.md", "Curso/tema/a.md", "Curso/tema/b.md", "Curso/tres.md"].map(String::from).to_vec()
    }

    #[test]
    fn a_page_dropped_next_to_another_takes_its_folder_and_place() {
        let order = course_order();
        let before = plan_move(&order, "Curso/tres.md", &DropTarget::BeforePage("Curso/tema/a.md".into())).expect("before");
        assert_eq!(before.folder, "Curso/tema");
        assert_eq!(before.order, ["Curso/uno.md", "Curso/dos.md", "Curso/tema/tema.md", "Curso/tres.md", "Curso/tema/a.md", "Curso/tema/b.md"]);
        let after = plan_move(&order, "Curso/tema/b.md", &DropTarget::AfterPage("Curso/uno.md".into())).expect("after");
        assert_eq!(after.folder, "Curso");
        assert_eq!(after.order, ["Curso/uno.md", "Curso/tema/b.md", "Curso/dos.md", "Curso/tema/tema.md", "Curso/tema/a.md", "Curso/tres.md"]);
        let up = plan_move(&order, "curso/dos.md", &DropTarget::BeforePage("Curso/uno.md".into())).expect("up");
        assert_eq!(up.order[..2], ["Curso/dos.md", "Curso/uno.md"]);
    }

    #[test]
    fn a_folder_moves_with_its_pages_among_its_siblings() {
        let order: Vec<String> = ["C/intro.md", "C/a/uno.md", "C/a/dos.md", "C/b/tres.md", "C/fin.md", "C/b/x/cuatro.md"]
            .iter()
            .map(|page| page.to_string())
            .collect();
        let moved = |folder: &str, target: DropTarget| plan_folder_move(&order, folder, &target, false);
        // Its pages move together, in their order.
        assert_eq!(moved("C/a", DropTarget::AfterFolder("C/b".into())).unwrap(), ["C/intro.md", "C/b/tres.md", "C/fin.md", "C/b/x/cuatro.md", "C/a/uno.md", "C/a/dos.md"]);
        assert_eq!(moved("C/b", DropTarget::BeforeFolder("c/A".into())).unwrap(), ["C/intro.md", "C/b/tres.md", "C/b/x/cuatro.md", "C/a/uno.md", "C/a/dos.md", "C/fin.md"]);
        assert_eq!(moved("C/a", DropTarget::AfterPage("C/fin.md".into())).unwrap(), ["C/intro.md", "C/b/tres.md", "C/fin.md", "C/a/uno.md", "C/a/dos.md", "C/b/x/cuatro.md"]);
        assert_eq!(moved("C/b", DropTarget::BeforePage("C/intro.md".into())).unwrap()[..3], ["C/b/tres.md", "C/b/x/cuatro.md", "C/intro.md"]);
        assert_eq!(moved("C/a", DropTarget::BeforeFolder("C/a".into())).unwrap(), order);
        // Only among the pages and folders of its own folder.
        assert!(moved("C/a", DropTarget::BeforeFolder("C/b/x".into())).is_err());
        assert!(moved("C/b/x", DropTarget::BeforePage("C/intro.md".into())).is_err());
        assert!(moved("C/a", DropTarget::Inside("C/b".into())).is_err());
        assert!(moved("C/vacia", DropTarget::BeforeFolder("C/a".into())).is_err());
        // A group of the index goes only next to another group.
        assert!(plan_folder_move(&order, "C/a", &DropTarget::BeforePage("C/intro.md".into()), true).is_err());
        assert!(plan_folder_move(&order, "C/a", &DropTarget::AfterFolder("C/b".into()), true).is_ok());
    }

    #[test]
    fn a_page_dropped_after_a_folder_goes_after_its_pages() {
        let order: Vec<String> = ["C/intro.md", "C/a/uno.md", "C/a/dos.md", "C/fin.md"].iter().map(|page| page.to_string()).collect();
        let plan = plan_move(&order, "C/fin.md", &DropTarget::AfterFolder("C/a".into())).unwrap();
        assert_eq!(plan.folder, "C");
        assert_eq!(plan.order, ["C/intro.md", "C/a/uno.md", "C/a/dos.md", "C/fin.md"]);
        let plan = plan_move(&order, "C/intro.md", &DropTarget::AfterFolder("C/a".into())).unwrap();
        assert_eq!(plan.order, ["C/a/uno.md", "C/a/dos.md", "C/intro.md", "C/fin.md"]);
    }

    #[test]
    fn a_page_dropped_on_a_folder_goes_at_its_end_or_before_it() {
        let order = course_order();
        let inside = plan_move(&order, "Curso/uno.md", &DropTarget::Inside("Curso/tema".into())).expect("inside");
        assert_eq!(inside.folder, "Curso/tema");
        assert_eq!(inside.order, ["Curso/dos.md", "Curso/tema/tema.md", "Curso/tema/a.md", "Curso/tema/b.md", "Curso/uno.md", "Curso/tres.md"]);
        let before = plan_move(&order, "Curso/tres.md", &DropTarget::BeforeFolder("Curso/tema".into())).expect("before folder");
        assert_eq!(before.folder, "Curso");
        assert_eq!(before.order, ["Curso/uno.md", "Curso/dos.md", "Curso/tres.md", "Curso/tema/tema.md", "Curso/tema/a.md", "Curso/tema/b.md"]);
    }

    #[test]
    fn a_drop_that_changes_nothing_keeps_the_order() {
        let order = course_order();
        let on_itself = plan_move(&order, "Curso/dos.md", &DropTarget::AfterPage("Curso/dos.md".into())).expect("itself");
        assert_eq!((on_itself.folder.as_str(), on_itself.order), ("Curso", order.clone()));
        let only = ["Curso/uno.md", "Curso/solo/x.md"].map(String::from).to_vec();
        assert_eq!(plan_move(&only, "Curso/solo/x.md", &DropTarget::Inside("Curso/solo".into())).expect("only").order, only);
        assert!(plan_move(&order, "Curso/otra.md", &DropTarget::Inside("Curso".into())).is_err());
        assert!(plan_move(&order, "Curso/uno.md", &DropTarget::BeforePage("Curso/otra.md".into())).is_err());
        assert!(plan_move(&order, "Curso/uno.md", &DropTarget::Inside("Curso/vacia".into())).is_err());
    }

    #[test]
    fn the_chain_follows_the_order() {
        let order = ["a.md", "b.md", "c.md"].map(String::from).to_vec();
        assert_eq!(chain_links(&order), vec![("a.md", None, Some("b.md")), ("b.md", Some("a.md"), Some("c.md")), ("c.md", Some("b.md"), None)]);
    }

    #[test]
    fn page_links_resolve_from_the_note() {
        let source = "---\nnextPage: \"[[Curso/dos.md]]\"\npreviousPage: N/A\n---\n";
        assert_eq!(linked_page(source, "Curso/uno.md", "nextPage").as_deref(), Some("Curso/dos.md"));
        assert_eq!(linked_page(source, "Curso/uno.md", "previousPage"), None);
        assert_eq!(linked_page("---\nnextPage: tres\n---\n", "Curso/uno.md", "nextPage").as_deref(), Some("Curso/tres.md"));
        assert_eq!(page_link("Curso/dos.md"), "[[Curso/dos.md]]");
        assert_eq!(parent_folder("Curso/tema/uno.md"), "Curso/tema");
    }
}
