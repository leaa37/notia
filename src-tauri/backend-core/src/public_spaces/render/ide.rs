//! `{% ide %}`: an example of code in several files, as the editor shows it
//! (`codeIde.ts`). Each file is a `{% code title="ruta" %}` frame with one
//! fenced block. The block may hold variants of the example in other
//! languages (`{% variant title="Java" %}`), each one with its files: the page
//! gets a tab per variant, like a multicode, and for each variant the tree of
//! its folders and files (folders first, then by name) and the code of every
//! file, the first one shown. The page script switches variants and files and
//! draws the open file in Monaco; without it the code is still there. An IDE
//! that holds anything but files, or variants of files, shows what it holds.

use super::code::{plain_code_block, CodeView};
use super::{attribute, escape_attribute, escape_text, markdown, write_nodes, Node, PageContext};

/// The name the tree shows for a file without a path.
const UNNAMED_FILE: &str = "Sin nombre";

/// The label of a fence's language, as the editor's selector names it.
pub(crate) fn language_label(fence: &str) -> String {
    let lower = fence.trim().to_lowercase();
    let id = match lower.as_str() {
        "c++" | "cc" => "cpp",
        "cs" | "c#" => "csharp",
        "kt" => "kotlin",
        "py" => "python",
        "js" | "jsx" => "javascript",
        "ts" | "tsx" => "typescript",
        "golang" => "go",
        "rs" => "rust",
        "rb" => "ruby",
        "htm" => "html",
        "yml" => "yaml",
        "md" => "markdown",
        "sh" | "shell" | "zsh" => "bash",
        "ps1" => "powershell",
        "docker" => "dockerfile",
        "text" | "txt" | "plaintext" => "",
        other => other,
    };
    let label = match id {
        "c" => "C",
        "cpp" => "C++",
        "csharp" => "C#",
        "java" => "Java",
        "kotlin" => "Kotlin",
        "php" => "PHP",
        "python" => "Python",
        "javascript" => "JavaScript",
        "typescript" => "TypeScript",
        "go" => "Go",
        "rust" => "Rust",
        "swift" => "Swift",
        "ruby" => "Ruby",
        "dart" => "Dart",
        "scala" => "Scala",
        "sql" => "SQL",
        "html" => "HTML",
        "css" => "CSS",
        "scss" => "SCSS",
        "json" => "JSON",
        "yaml" => "YAML",
        "xml" => "XML",
        "markdown" => "Markdown",
        "bash" => "Shell",
        "powershell" => "PowerShell",
        "dockerfile" => "Dockerfile",
        "ini" => "INI",
        "" => "Texto",
        _ => return fence.trim().to_string(),
    };
    label.to_string()
}

/// One file of the example.
#[derive(Debug, Clone, PartialEq)]
struct IdeFile {
    path: String,
    language: String,
    code: String,
}

/// The folders and name of a path: `src\main//App.java` is `src`, `main` and `App.java`.
fn path_segments(path: &str) -> Vec<&str> {
    path.split(['/', '\\']).map(str::trim).filter(|segment| !segment.is_empty()).collect()
}

#[derive(Debug, Clone, PartialEq)]
enum Entry {
    Folder { name: String, path: String, children: Vec<Entry> },
    File { name: String, index: usize },
}

impl Entry {
    fn name(&self) -> &str {
        match self {
            Entry::Folder { name, .. } | Entry::File { name, .. } => name,
        }
    }
}

/// Folders first, then files, each by name without case (then with it).
fn sort_entries(entries: &mut [Entry]) {
    entries.sort_by(|left, right| {
        let kind = |entry: &Entry| matches!(entry, Entry::File { .. });
        kind(left)
            .cmp(&kind(right))
            .then_with(|| left.name().to_lowercase().cmp(&right.name().to_lowercase()))
            .then_with(|| left.name().cmp(right.name()))
    });
    for entry in entries {
        if let Entry::Folder { children, .. } = entry {
            sort_entries(children);
        }
    }
}

fn tree(files: &[IdeFile]) -> Vec<Entry> {
    let mut root = Vec::new();
    for (index, file) in files.iter().enumerate() {
        let mut segments = path_segments(&file.path);
        let name = segments.pop().unwrap_or(UNNAMED_FILE).to_string();
        let mut level = &mut root;
        let mut folder_path = String::new();
        for segment in segments {
            if !folder_path.is_empty() {
                folder_path.push('/');
            }
            folder_path.push_str(segment);
            let position = level.iter().position(|entry| matches!(entry, Entry::Folder { name, .. } if name == segment));
            let position = position.unwrap_or_else(|| {
                level.push(Entry::Folder { name: segment.to_string(), path: folder_path.clone(), children: Vec::new() });
                level.len() - 1
            });
            let Entry::Folder { children, .. } = &mut level[position] else { unreachable!("a folder") };
            level = children;
        }
        level.push(Entry::File { name, index });
    }
    sort_entries(&mut root);
    root
}

/// One variant of the example: its name (empty without variants) and files.
#[derive(Debug, Clone, PartialEq)]
struct IdeProject {
    name: String,
    files: Vec<IdeFile>,
}

/// The variants of the block (one without a name when it holds files
/// directly), or `None` when it holds anything else.
fn projects_of(children: &[Node]) -> Option<Vec<IdeProject>> {
    let blocks: Vec<&Node> = children.iter().filter(|child| !matches!(child, Node::Markdown(text) if text.trim().is_empty())).collect();
    let is_variant = |node: &&Node| matches!(node, Node::Block { name, .. } if name == "variant");
    if !blocks.is_empty() && blocks.iter().all(is_variant) {
        return blocks
            .into_iter()
            .map(|block| match block {
                Node::Block { attributes, children, .. } => {
                    Some(IdeProject { name: attribute(attributes, "title").trim().to_string(), files: files_of(children)? })
                }
                Node::Markdown(_) => None,
            })
            .collect();
    }
    files_of(children).map(|files| vec![IdeProject { name: String::new(), files }])
}

/// The tab of a variant: its name, or its number when it has none.
fn project_label(project: &IdeProject, index: usize) -> String {
    if project.name.is_empty() {
        format!("Variante {}", index + 1)
    } else {
        project.name.clone()
    }
}

/// The files of a list of code frames, or `None` when it holds anything else.
fn files_of(children: &[Node]) -> Option<Vec<IdeFile>> {
    let mut files = Vec::new();
    for child in children {
        match child {
            Node::Markdown(text) if text.trim().is_empty() => {}
            Node::Block { name, attributes, children, .. } if name == "code" => {
                let source: String = children
                    .iter()
                    .map(|child| match child {
                        Node::Markdown(text) => Some(text.as_str()),
                        Node::Block { .. } => None,
                    })
                    .collect::<Option<String>>()?;
                let mut blocks = markdown::fenced_code(&source);
                let ranges = markdown::fenced_blocks(&source);
                let mut rest = source.clone();
                for (_, range) in ranges.iter().rev() {
                    rest.replace_range(range.clone(), "");
                }
                if blocks.len() != 1 || !rest.trim().is_empty() {
                    return None;
                }
                let (language, code) = blocks.remove(0);
                files.push(IdeFile { path: path_segments(attribute(attributes, "title")).join("/"), language, code });
            }
            _ => return None,
        }
    }
    (!files.is_empty()).then_some(files)
}

fn write_entries(entries: &[Entry], files: &[IdeFile], output: &mut String) {
    for entry in entries {
        match entry {
            Entry::Folder { name, path, children } => {
                output.push_str(&format!(
                    "<li role=\"treeitem\" aria-expanded=\"true\"><button type=\"button\" class=\"ps-ide-folder\" data-folder=\"{}\" aria-expanded=\"true\">{}</button><ul role=\"group\">",
                    escape_attribute(path),
                    escape_text(name)
                ));
                write_entries(children, files, output);
                output.push_str("</ul></li>");
            }
            Entry::File { name, index } => {
                let current = *index == 0;
                let path = files.get(*index).map(|file| file.path.as_str()).filter(|path| !path.is_empty()).unwrap_or(UNNAMED_FILE);
                output.push_str(&format!(
                    "<li role=\"treeitem\" aria-selected=\"{current}\"><button type=\"button\" class=\"ps-ide-file\" data-file=\"{index}\" title=\"{}\"{}>{}</button></li>",
                    escape_attribute(path),
                    if current { " aria-current=\"true\"" } else { "" },
                    escape_text(name)
                ));
            }
        }
    }
}

/// Writes the block, or what it holds when it is not only files or variants.
pub(super) fn write_ide(attributes: &std::collections::BTreeMap<String, String>, children: &[Node], context: &mut PageContext<'_>, output: &mut String) {
    let Some(projects) = projects_of(children) else {
        write_nodes(children, context, output);
        return;
    };
    let title = attribute(attributes, "title").trim();
    let label = if title.is_empty() { "Ejemplo de código" } else { title };
    output.push_str(&format!("<div class=\"ps-ide\" role=\"group\" aria-label=\"{}\">", escape_attribute(label)));
    if !title.is_empty() {
        output.push_str(&format!("<div class=\"ps-ide-head\"><span class=\"ps-ide-title\">{}</span></div>", escape_text(title)));
    }
    match projects.as_slice() {
        [only] if only.name.is_empty() => write_body(&only.files, output),
        _ => {
            // The page's tabs (the page script switches them), one per variant.
            output.push_str("<div class=\"ps-tabs ps-ide-variants\"><div class=\"ps-tabs-list\" role=\"tablist\" aria-label=\"Variantes\">");
            for (index, project) in projects.iter().enumerate() {
                output.push_str(&format!(
                    "<button type=\"button\" role=\"tab\" class=\"ps-tab\" data-tab=\"{index}\" aria-selected=\"{}\">{}</button>",
                    index == 0,
                    escape_text(&project_label(project, index))
                ));
            }
            output.push_str("</div>");
            for (index, project) in projects.iter().enumerate() {
                let hidden = if index == 0 { "" } else { " hidden" };
                output.push_str(&format!("<div class=\"ps-tab-panel\" role=\"tabpanel\" data-tab=\"{index}\"{hidden}>"));
                write_body(&project.files, output);
                output.push_str("</div>");
            }
            output.push_str("</div>");
        }
    }
    output.push_str("</div>\n");
}

/// The tree and the files of one variant.
fn write_body(files: &[IdeFile], output: &mut String) {
    output.push_str("<div class=\"ps-ide-body\"><nav class=\"ps-ide-files\" aria-label=\"Archivos\"><ul class=\"ps-ide-tree\" role=\"tree\">");
    write_entries(&tree(files), files, output);
    output.push_str("</ul></nav><div class=\"ps-ide-main\">");
    for (index, file) in files.iter().enumerate() {
        let path = if file.path.is_empty() { UNNAMED_FILE } else { file.path.as_str() };
        output.push_str(&format!(
            "<div class=\"ps-ide-panel\" data-file=\"{index}\" data-language=\"{}\"{}><div class=\"ps-ide-bar\"><span class=\"ps-ide-path\">{}</span><span class=\"ps-ide-language\">{}</span><button type=\"button\" class=\"ps-ide-copy\" title=\"Copiar el código\"><span>Copiar</span></button></div>",
            escape_attribute(&file.language),
            if index == 0 { "" } else { " hidden" },
            escape_text(path),
            escape_text(&language_label(&file.language))
        ));
        output.push_str(&plain_code_block(&file.language, &file.code, CodeView::default()));
        output.push_str("</div>");
    }
    output.push_str("</div></div>");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str) -> IdeFile {
        IdeFile { path: path.into(), language: String::new(), code: String::new() }
    }

    fn names(entries: &[Entry]) -> Vec<String> {
        entries
            .iter()
            .map(|entry| match entry {
                Entry::Folder { name, children, .. } => format!("{name}/[{}]", names(children).join(",")),
                Entry::File { name, index } => format!("{name}#{index}"),
            })
            .collect()
    }

    #[test]
    fn the_tree_puts_folders_first_and_sorts_by_name() {
        let files = [file("src/Main.java"), file("README.md"), file("src/util/Texto.java"), file("build.gradle"), file("src/App.java"), file("")];
        assert_eq!(
            names(&tree(&files)),
            vec!["src/[util/[Texto.java#2],App.java#4,Main.java#0]", "build.gradle#3", "README.md#1", "Sin nombre#5"]
        );
    }

    #[test]
    fn paths_drop_empty_segments_and_backslashes() {
        assert_eq!(path_segments(" src\\main//App.java "), vec!["src", "main", "App.java"]);
    }

    #[test]
    fn languages_are_named_like_the_selector() {
        assert_eq!(language_label("cpp"), "C++");
        assert_eq!(language_label("C#"), "C#");
        assert_eq!(language_label("php"), "PHP");
        assert_eq!(language_label(""), "Texto");
        assert_eq!(language_label("cobol"), "cobol");
    }
}
