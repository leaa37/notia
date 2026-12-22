//! A public space ready to serve: its published notes and images, the
//! index, the search and the JSON each route of the site answers. The app
//! only reads the notes from the library and answers HTTP.

use std::collections::{BTreeMap, HashSet};

use serde_json::{json, Value};

use super::index::{build_index, IndexedPage, NavEntry, NavGroup, SpaceIndex};
use super::render::{links, render_page, SpacePages};
use super::search::{plain_text, search, SearchDocument};
use super::{ItemKind, SpaceItem};
use crate::gitbook_blocks::document_title;
use crate::page_links::{extract_link_path, frontmatter_value, resolve_link_path};

/// A published note: it is inside the space and has the `#Publico` context.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SitePage {
    pub path: String,
    pub source: String,
    pub modified_at: Option<i64>,
}

/// Who the site is built for: a reader sees the published pages; the Owner,
/// signed in, also the drafts (`publicado: false`) and what editing needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Audience {
    Reader,
    Owner,
}

struct Page {
    path: String,
    title: String,
    source: String,
    modified_at: Option<i64>,
    draft: bool,
}

/// A page of the site as [`Site::listed_pages`] lists it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ListedPage<'a> {
    pub path: &'a str,
    pub title: &'a str,
    pub source: &'a str,
    pub draft: bool,
}

pub struct Site {
    name: String,
    audience: Audience,
    /// The space's folders: where the Owner adds pages and groups.
    roots: Vec<String>,
    pages: BTreeMap<String, Page>,
    files: BTreeMap<String, String>,
    index: SpaceIndex,
    documents: Vec<SearchDocument>,
}

/// Longest run of drafts a reader's `nextPage` steps over.
const MAX_SKIPPED_DRAFTS: usize = 64;

fn stem(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.rsplit_once('.').map_or(name, |(stem, _)| stem)
}

fn common_prefix(left: &str, right: &str) -> usize {
    left.split('/').zip(right.split('/')).take_while(|(a, b)| a.eq_ignore_ascii_case(b)).count()
}

/// A title as written in Markdown, without its escapes (`Bit\&Byte`).
fn unescaped(title: &str) -> String {
    let mut output = String::with_capacity(title.len());
    let mut characters = title.chars().peekable();
    while let Some(character) = characters.next() {
        if character == '\\' && characters.peek().is_some_and(char::is_ascii_punctuation) {
            continue;
        }
        output.push(character);
    }
    output
}

fn created_at(source: &str) -> Option<i64> {
    frontmatter_value(source, "createdAt").and_then(|value| value.trim().parse().ok())
}

fn next_page(source: &str, path: &str) -> Option<String> {
    let reference = extract_link_path(&frontmatter_value(source, "nextPage")?)?;
    resolve_link_path(&reference, path)
}

/// What waits for the Owner in an entry of the index, its own or in a page
/// inside it: a page not published yet, or changes of a published page
/// waiting for Merge. The index shows them as tags, also on the folders.
#[derive(Debug, Clone, Copy, Default)]
struct Waiting {
    unpublished: bool,
    merge: bool,
}

impl Waiting {
    fn with(self, other: Waiting) -> Waiting {
        Waiting { unpublished: self.unpublished || other.unpublished, merge: self.merge || other.merge }
    }

    fn mark(self, value: &mut Value) {
        value["unpublished"] = json!(self.unpublished);
        value["merge"] = json!(self.merge);
    }
}

/// The entries of the index and what waits in them. `pending` holds the
/// pages with a pending version (lower case); only the Owner's index says it.
fn nav_entries(entries: &[NavEntry], audience: Audience, pending: &HashSet<String>) -> (Vec<Value>, Waiting) {
    let mut all = Waiting::default();
    let values = entries
        .iter()
        .map(|entry| {
            let (children, inside) = nav_entries(&entry.children, audience, pending);
            let mut value = json!({ "url": entry.path.as_deref().map(links::page_url), "title": entry.title, "children": children });
            if audience == Audience::Owner {
                value["draft"] = json!(entry.draft);
                value["folder"] = json!(entry.folder);
                value["path"] = json!(entry.path);
                let own = Waiting { unpublished: entry.draft, merge: entry.path.as_ref().is_some_and(|path| pending.contains(&path.to_lowercase())) };
                let waiting = own.with(inside);
                waiting.mark(&mut value);
                all = all.with(waiting);
            }
            value
        })
        .collect();
    (values, all)
}

fn nav_groups(groups: &[NavGroup], audience: Audience, pending: &HashSet<String>) -> Value {
    Value::Array(
        groups
            .iter()
            .map(|group| {
                let (entries, waiting) = nav_entries(&group.entries, audience, pending);
                let mut value = json!({ "title": group.title, "entries": entries });
                if audience == Audience::Owner {
                    value["folder"] = json!(group.folder);
                    waiting.mark(&mut value);
                }
                value
            })
            .collect(),
    )
}

impl Site {
    /// The site a reader sees of a space named `name` publishing `items`,
    /// over its public `pages` and image `files` (logical paths).
    pub fn build(name: &str, items: &[SpaceItem], pages: Vec<SitePage>, files: Vec<String>) -> Self {
        Self::build_for(name, items, pages, files, Audience::Reader)
    }

    /// The site for `audience`. A reader's has no drafts, and a `nextPage`
    /// that points to a draft goes on to the page after it.
    pub fn build_for(name: &str, items: &[SpaceItem], pages: Vec<SitePage>, files: Vec<String>, audience: Audience) -> Self {
        let all: BTreeMap<String, Page> = pages
            .into_iter()
            .map(|page| {
                let title = unescaped(&document_title(&page.source, &page.path));
                let draft = super::is_unpublished(&page.source);
                (page.path.to_lowercase(), Page { title, path: page.path, source: page.source, modified_at: page.modified_at, draft })
            })
            .collect();
        let next_shown = |page: &Page| -> Option<String> {
            let mut next = next_page(&page.source, &page.path);
            for _ in 0..MAX_SKIPPED_DRAFTS {
                match next.as_ref().and_then(|path| all.get(&path.to_lowercase())) {
                    Some(target) if target.draft && audience == Audience::Reader => next = next_page(&target.source, &target.path),
                    _ => break,
                }
            }
            next
        };
        let indexed: Vec<IndexedPage> = all
            .values()
            .filter(|page| audience == Audience::Owner || !page.draft)
            .map(|page| IndexedPage { path: page.path.clone(), title: page.title.clone(), created_at: created_at(&page.source), next: next_shown(page), draft: page.draft })
            .collect();
        let mut pages = all;
        // `publicado: false` keeps a note out of a reader's site.
        if audience == Audience::Reader {
            pages.retain(|_, page| !page.draft);
        }
        let index = build_index(items, &indexed);
        let documents = index
            .order
            .iter()
            .filter_map(|path| pages.get(&path.to_lowercase()))
            .map(|page| SearchDocument { path: page.path.clone(), title: page.title.clone(), text: plain_text(&page.source) })
            .collect();
        let roots = items.iter().filter(|item| item.kind == ItemKind::Folder).map(|item| item.path.clone()).collect();
        Self { name: name.to_string(), audience, roots, pages, files: files.into_iter().map(|path| (path.to_lowercase(), path)).collect(), index, documents }
    }

    pub fn page_count(&self) -> usize {
        self.index.order.len()
    }

    /// Every page in the order the index shows them.
    pub fn order(&self) -> &[String] {
        &self.index.order
    }

    /// Every page in the order the index shows them, with what the wiki's
    /// assistant reads of it.
    pub fn listed_pages(&self) -> Vec<ListedPage<'_>> {
        self.index
            .order
            .iter()
            .filter_map(|path| self.pages.get(&path.to_lowercase()))
            .map(|page| ListedPage { path: &page.path, title: &page.title, source: &page.source, draft: page.draft })
            .collect()
    }

    /// The space's name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The space's folders: where pages are created.
    pub fn roots(&self) -> &[String] {
        &self.roots
    }

    /// `/api/space`: the name, the index and the first page; for the Owner,
    /// also the space's folders.
    pub fn space_view(&self) -> Value {
        self.space_view_with(&HashSet::new())
    }

    /// `/api/space` for the Owner, whose pages in `pending` (lower case
    /// paths) have changes waiting for Merge: the index tags them, and the
    /// folders that hold them or an unpublished page. A reader's index
    /// says neither.
    pub fn space_view_with(&self, pending: &HashSet<String>) -> Value {
        let mut view = json!({
            "name": self.name,
            "groups": nav_groups(&self.index.groups, self.audience, pending),
            "home": self.index.order.first().map(|path| links::page_url(path)),
            "pageCount": self.page_count(),
        });
        if self.audience == Audience::Owner {
            view["roots"] = json!(self.roots);
        }
        view
    }

    fn link(&self, path: &str) -> Option<Value> {
        Some(json!({ "url": links::page_url(path), "title": self.title(path)? }))
    }

    /// The note behind `url_path`, if the site shows it.
    pub fn page_path(&self, url_path: &str) -> Option<String> {
        let path = links::page_path_of_url(url_path)?;
        self.pages.get(&path.to_lowercase()).map(|page| page.path.clone())
    }

    /// `/api/page`: the page behind `url_path`; `None` when not published.
    pub fn page_view(&self, url_path: &str) -> Option<Value> {
        self.page_view_with(url_path, None)
    }

    /// `/api/page` for the Owner of a page with a pending version: the page
    /// shows `pending` instead of its published text, and says so. A
    /// reader's site ignores it.
    pub fn page_view_with(&self, url_path: &str, pending: Option<&str>) -> Option<Value> {
        let path = links::page_path_of_url(url_path)?;
        let page = self.pages.get(&path.to_lowercase())?;
        let pending = pending.filter(|_| self.audience == Audience::Owner);
        let rendered = render_page(pending.unwrap_or(&page.source), &page.path, self);
        let (previous, next) = self.index.neighbours(&page.path);
        let mut view = json!({
            "url": links::page_url(&page.path),
            "title": rendered.title,
            "description": rendered.description,
            "html": rendered.html,
            "outline": rendered.outline,
            "trail": self.index.trail.get(&page.path).cloned().unwrap_or_default(),
            "previous": previous.and_then(|path| self.link(path)),
            "next": next.and_then(|path| self.link(path)),
            "modifiedAt": page.modified_at,
        });
        if self.audience == Audience::Owner {
            view["path"] = json!(page.path);
            view["draft"] = json!(page.draft);
            view["folder"] = json!(super::editing::parent_folder(&page.path));
            view["pending"] = json!(pending.is_some());
        }
        Some(view)
    }

    /// `/api/search`.
    pub fn search_view(&self, query: &str) -> Value {
        let results: Vec<Value> = search(&self.documents, query)
            .into_iter()
            .map(|hit| json!({ "url": links::page_url(&hit.path), "title": hit.title, "snippet": hit.snippet, "trail": self.index.trail.get(&hit.path) }))
            .collect();
        json!({ "results": results })
    }

    /// The published image behind `/files/...`.
    pub fn file_for_url(&self, url_path: &str) -> Option<String> {
        self.file(&links::file_path_of_url(url_path)?)
    }
}

impl SpacePages for Site {
    fn page(&self, path: &str) -> Option<String> {
        self.pages.get(&path.to_lowercase()).map(|page| page.path.clone())
    }

    fn page_named(&self, name: &str, near: &str) -> Option<String> {
        self.pages
            .values()
            .filter(|page| stem(&page.path).eq_ignore_ascii_case(name))
            .max_by_key(|page| common_prefix(&page.path, near))
            .map(|page| page.path.clone())
    }

    fn title(&self, path: &str) -> Option<String> {
        self.pages.get(&path.to_lowercase()).map(|page| page.title.clone())
    }

    fn file(&self, path: &str) -> Option<String> {
        self.files.get(&path.to_lowercase()).cloned()
    }

    fn source(&self, path: &str) -> Option<String> {
        self.pages.get(&path.to_lowercase()).map(|page| page.source.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::public_spaces::ItemKind;

    fn note(path: &str, body: &str) -> SitePage {
        SitePage { path: path.into(), source: format!("---\ncontexto: \"#Publico\"\n{body}"), modified_at: Some(1_790_000_000_000) }
    }

    fn site() -> Site {
        Site::build(
            "Curso",
            &[SpaceItem { path: "Curso".into(), kind: ItemKind::Folder }],
            vec![
                note("Curso/Indice.md", "createdAt: 1\nnextPage: \"[[uno.md]]\"\n---\n# Índice\n"),
                note("Curso/uno.md", "createdAt: 2\n---\n# Primera\n\n## Parte\nTexto con memoria.\n\n![Diagrama](img/a.png)\n"),
            ],
            vec!["Curso/img/a.png".into()],
        )
    }

    #[test]
    fn a_note_with_publicado_false_is_left_out() {
        let site = Site::build(
            "Curso",
            &[SpaceItem { path: "Curso".into(), kind: ItemKind::Folder }],
            vec![note("Curso/uno.md", "publicado: true\n---\n# Uno\n"), note("Curso/borrador.md", "publicado: false\n---\n# Borrador\n[uno](uno.md)\n")],
            vec![],
        );
        assert_eq!(site.page_count(), 1);
        assert!(site.page_view("/Curso/borrador").is_none());
        assert_eq!(site.search_view("borrador")["results"], json!([]));
    }

    #[test]
    fn the_owner_sees_drafts_and_readers_step_over_them() {
        let pages = || {
            vec![
                note("Curso/uno.md", "createdAt: 1\nnextPage: \"[[Curso/borrador.md]]\"\n---\n# Uno\n"),
                note("Curso/borrador.md", "createdAt: 2\npublicado: false\nnextPage: \"[[Curso/dos.md]]\"\n---\n# Borrador\n"),
                note("Curso/dos.md", "createdAt: 3\n---\n# Dos\n"),
                note("Curso/tres.md", "createdAt: 0\n---\n# Tres\n"),
            ]
        };
        let items = [SpaceItem { path: "Curso".into(), kind: ItemKind::Folder }];
        let reader = Site::build("Curso", &items, pages(), vec![]);
        assert_eq!(reader.page_view("/Curso/uno").expect("page")["next"]["url"], "/Curso/dos");
        assert!(reader.page_view("/Curso/borrador").is_none());
        assert!(reader.space_view().get("roots").is_none());
        assert!(reader.page_view("/Curso/uno").expect("page").get("path").is_none());
        let owner = Site::build_for("Curso", &items, pages(), vec![], Audience::Owner);
        let page = owner.page_view("/Curso/borrador").expect("draft");
        assert_eq!(page["draft"], true);
        assert_eq!(page["path"], "Curso/borrador.md");
        assert_eq!(page["folder"], "Curso");
        assert_eq!(owner.page_view("/Curso/uno").expect("page")["next"]["url"], "/Curso/borrador");
        let view = owner.space_view();
        assert_eq!(view["roots"], json!(["Curso"]));
        let entries = view["groups"][0]["entries"].as_array().expect("entries");
        assert!(entries.iter().any(|entry| entry["url"] == "/Curso/borrador" && entry["draft"] == true));
        assert_eq!(owner.page_count(), 4);
        assert_eq!(reader.page_count(), 3);
        assert!(reader.space_view()["groups"][0]["entries"][0].get("merge").is_none());

        // The Owner reads a page's pending version; a reader never does.
        let pending = "---\ncontexto: \"#Publico\"\n---\n# Uno\n\nTexto sin publicar.\n";
        let mine = owner.page_view_with("/Curso/uno", Some(pending)).expect("pending");
        assert_eq!(mine["pending"], true);
        assert!(mine["html"].as_str().expect("html").contains("Texto sin publicar."));
        assert_eq!(owner.page_view("/Curso/uno").expect("page")["pending"], false);
        let theirs = reader.page_view_with("/Curso/uno", Some(pending)).expect("page");
        assert!(!theirs["html"].as_str().expect("html").contains("Texto sin publicar."));
        assert!(theirs.get("pending").is_none());
        assert_eq!(owner.page_path("/Curso/borrador").as_deref(), Some("Curso/borrador.md"));
        assert!(reader.page_path("/Curso/borrador").is_none());
    }

    #[test]
    fn the_owner_index_tags_what_waits_and_the_folders_that_hold_it() {
        let pages = vec![
            note("Curso/uno.md", "createdAt: 1\nnextPage: \"[[Curso/guias/a.md]]\"\n---\n# Uno\n"),
            note("Curso/guias/a.md", "createdAt: 2\nnextPage: \"[[Curso/guias/sub/b.md]]\"\n---\n# A\n"),
            note("Curso/guias/sub/b.md", "createdAt: 3\npublicado: false\nnextPage: \"[[Curso/temas/c.md]]\"\n---\n# B\n"),
            note("Curso/temas/c.md", "createdAt: 4\n---\n# C\n"),
        ];
        let items = [SpaceItem { path: "Curso".into(), kind: ItemKind::Folder }];
        let owner = Site::build_for("Curso", &items, pages, vec![], Audience::Owner);
        let pending: HashSet<String> = ["curso/guias/a.md".to_string(), "curso/temas/c.md".to_string()].into();
        let view = owner.space_view_with(&pending);
        let tags = |value: &Value| (value["unpublished"].as_bool().expect("unpublished"), value["merge"].as_bool().expect("merge"));
        let groups = view["groups"].as_array().expect("groups");
        // The loose page waits for nothing.
        assert_eq!(tags(&groups[0]), (false, false));
        assert_eq!(tags(&groups[0]["entries"][0]), (false, false));
        // «guias»: a page to merge and, inside «sub», one to publish.
        let guides = &groups[1];
        assert_eq!(guides["folder"], "Curso/guias");
        assert_eq!(tags(guides), (true, true));
        let entries = guides["entries"].as_array().expect("entries");
        let entry = |title: &str| entries.iter().find(|entry| entry["title"] == title).expect(title);
        assert_eq!(tags(entry("A")), (false, true));
        assert_eq!(tags(entry("Sub")), (true, false));
        assert_eq!(tags(&entry("Sub")["children"][0]), (true, false));
        assert_eq!(tags(&groups[2]), (false, true));
    }

    #[test]
    fn the_space_lists_its_pages_with_their_urls() {
        let view = site().space_view();
        assert_eq!(view["name"], "Curso");
        assert_eq!(view["home"], "/Curso/Indice");
        assert_eq!(view["groups"][0]["entries"][1], json!({ "url": "/Curso/uno", "title": "Primera", "children": [] }));
    }

    #[test]
    fn a_page_has_its_neighbours_outline_and_images() {
        let site = site();
        let page = site.page_view("/Curso/uno").expect("page");
        assert_eq!(page["title"], "Primera");
        assert_eq!(page["previous"], json!({ "url": "/Curso/Indice", "title": "Índice" }));
        assert_eq!(page["next"], Value::Null);
        assert_eq!(page["outline"][0]["id"], "parte");
        assert_eq!(unescaped("Bit\\&Byte \\[x\\] a\\b"), "Bit&Byte [x] a\\b");
        assert!(page["html"].as_str().unwrap().contains("<img src=\"/files/Curso/img/a.png\""));
        assert_eq!(site.file_for_url("/files/Curso/img/a.png").as_deref(), Some("Curso/img/a.png"));
        assert!(site.page_view("/Curso/secreta").is_none());
        assert_eq!(site.search_view("memoria")["results"][0]["url"], "/Curso/uno");
    }

    /// Writes the site of a library folder as JSON (`space` and every page
    /// by URL) for the visual preview of the public site:
    /// `NOTIA_PUBLIC_SPACE_LIBRARY=<library root> NOTIA_PUBLIC_SPACE_FOLDER=<logical folder>
    /// NOTIA_PUBLIC_SPACE_OUT=<file.json> cargo test -p notia-backend-core writes_a_library_folder -- --ignored`
    #[test]
    #[ignore]
    fn writes_a_library_folder_for_the_preview() {
        use std::path::Path;
        let library = std::env::var("NOTIA_PUBLIC_SPACE_LIBRARY").expect("NOTIA_PUBLIC_SPACE_LIBRARY");
        let folder = std::env::var("NOTIA_PUBLIC_SPACE_FOLDER").expect("NOTIA_PUBLIC_SPACE_FOLDER");
        let out = std::env::var("NOTIA_PUBLIC_SPACE_OUT").expect("NOTIA_PUBLIC_SPACE_OUT");
        let root = Path::new(&library);
        let contexts = std::fs::read_to_string(root.join(".notia/folderContexts.json"))
            .map(|text| crate::folder_contexts::FolderContexts::parse(&text))
            .unwrap_or_default();
        fn walk(root: &Path, directory: &Path, found: &mut Vec<String>) {
            for entry in std::fs::read_dir(directory).expect("folder").flatten() {
                let path = entry.path();
                if path.is_dir() {
                    walk(root, &path, found);
                } else if let Ok(relative) = path.strip_prefix(root) {
                    found.push(relative.to_string_lossy().replace('\\', "/"));
                }
            }
        }
        let mut files = Vec::new();
        walk(root, &root.join(&folder), &mut files);
        let pages: Vec<SitePage> = files
            .iter()
            .filter(|path| path.to_lowercase().ends_with(".md"))
            .filter_map(|path| {
                let source = std::fs::read_to_string(root.join(path)).ok()?;
                let public = crate::public_spaces::is_public_context(crate::library_graph::frontmatter_context(&source).as_deref())
                    || crate::public_spaces::is_public_context(contexts.effective(path));
                public.then(|| SitePage { path: path.clone(), source, modified_at: Some(1_790_000_000_000) })
            })
            .collect();
        let images = files.iter().filter(|path| !path.to_lowercase().ends_with(".md")).cloned().collect();
        let site = Site::build("Curso de programación", &[SpaceItem { path: folder.clone(), kind: ItemKind::Folder }], pages, images);
        let pages: serde_json::Map<String, Value> = site
            .index
            .order
            .iter()
            .map(|path| (links::page_url(path), site.page_view(&links::page_url(path)).expect("page")))
            .collect();
        let output = json!({ "space": site.space_view(), "pages": pages, "search": { "memoria": site.search_view("memoria"), "puntero": site.search_view("puntero") } });
        std::fs::write(out, serde_json::to_string_pretty(&output).expect("json")).expect("write");
    }
}
