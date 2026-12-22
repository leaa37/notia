//! Deterministic semantic Markdown plans.
//!
//! This module deliberately operates on source text and ports only. Building a
//! preview never calls a write port; applying one validates the captured source
//! and delegates the final revision check to the atomic document port.

use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};

use super::error::{BackendError, BackendErrorCode};
use super::library_tools::{
    compute_document_revision, AtomicWriteRequest, DocumentContent, DocumentLocatorDto,
    LibraryDocumentPort, LibraryDocumentReadPort, RecoverableAtomicWritePort, RevisionRequest,
    WriteReceipt, MAX_DOCUMENT_CHARS,
};

pub const MAX_MARKDOWN_HUNKS: usize = 200;
/// Operations of one multi-document edit; a document may take several.
pub const MAX_MULTI_DOCUMENT_EDITS: usize = 60;
/// Documents one multi-document edit may change.
pub const MAX_MULTI_DOCUMENT_DOCUMENTS: usize = 20;
pub const MAX_MARKDOWN_TAG_CHARS: usize = 128;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MarkdownEditRequest {
    pub operation_id: String,
    pub locator: DocumentLocatorDto,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_revision: Option<u64>,
    pub operation: MarkdownOperation,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MarkdownDocumentEdit {
    pub locator: DocumentLocatorDto,
    pub operation: MarkdownOperation,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "payload", rename_all = "camelCase")]
pub enum MarkdownOperation {
    SetFrontmatter {
        key: String,
        value: String,
    },
    RemoveFrontmatter {
        key: String,
    },
    AddWikilink {
        target: String,
        alias: Option<String>,
    },
    ReplaceWikilink {
        anchor_id: String,
        target: String,
        alias: Option<String>,
    },
    AddTag {
        tag: String,
    },
    RemoveTag {
        tag: String,
    },
    SetFact {
        key: String,
        value: String,
    },
    RemoveFact {
        key: String,
    },
    InsertTemplate {
        name: String,
        body: String,
    },
    ReplaceTemplate {
        anchor_id: String,
        body: String,
    },
    InsertBlock {
        language: String,
        content: String,
    },
    ReplaceBlock {
        anchor_id: String,
        language: String,
        content: String,
    },
    /// Changes a piece of the note's text: `find` must appear exactly once.
    ReplaceText {
        find: String,
        replace: String,
    },
    /// Replaces what is under a heading (its text without `#`), up to the
    /// next heading of the same or a higher level; the heading stays.
    ReplaceSection {
        heading: String,
        content: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MarkdownAnchorKind {
    Document,
    Frontmatter,
    Wikilink,
    Tag,
    Fact,
    Template,
    Block,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MarkdownAnchor {
    pub id: String,
    pub kind: MarkdownAnchorKind,
    pub label: String,
    pub ordinal: usize,
    pub start_byte: usize,
    pub end_byte: usize,
    pub start_line: u32,
    pub end_line: u32,
    pub fingerprint: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MarkdownHunk {
    pub id: String,
    pub anchor: MarkdownAnchor,
    pub old_text: String,
    pub new_text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MarkdownFormatValidation {
    pub valid: bool,
    pub diagnostics: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MarkdownEditPreview {
    pub operation_id: String,
    pub document_id: String,
    pub locator: DocumentLocatorDto,
    pub expected_revision: u64,
    pub current_revision: u64,
    pub old_content: String,
    pub new_content: String,
    pub anchors: Vec<MarkdownAnchor>,
    pub hunks: Vec<MarkdownHunk>,
    pub format: MarkdownFormatValidation,
}

pub type SemanticMarkdownPreview = MarkdownEditPreview;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MultiDocumentMarkdownEditRequest {
    pub operation_id: String,
    pub edits: Vec<MarkdownDocumentEdit>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MultiDocumentMarkdownPreview {
    pub operation_id: String,
    pub previews: Vec<MarkdownEditPreview>,
    pub documents: Vec<MarkdownPreviewDocument>,
    pub hunks: Vec<MarkdownHunk>,
    pub format: MarkdownFormatValidation,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MarkdownPreviewDocument {
    pub document_id: String,
    pub path: String,
    pub expected_revision: u64,
    pub current_revision: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MarkdownApplyResult {
    pub changed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receipt: Option<WriteReceipt>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MultiDocumentMarkdownApplyResult {
    pub changed: bool,
    pub receipts: Vec<WriteReceipt>,
}

#[derive(Debug, Clone)]
struct LineSpan {
    start: usize,
    end: usize,
    text_end: usize,
    text: String,
}

#[derive(Debug, Clone)]
struct FrontmatterField {
    key: String,
    /// The whole entry: its key line and, for a block value, the indented or
    /// `- item` lines under it.
    line: LineSpan,
    value_start: usize,
    value_end: usize,
    /// A block list reads as `[a, b]`; an indented value as its lines joined.
    value: String,
    /// The value is written on the lines under the key: a replacement of
    /// `value_start..value_end` needs a space after the colon.
    block: bool,
}

impl FrontmatterField {
    /// `value` as it replaces the field's value range.
    fn replacement(&self, value: &str) -> String {
        if self.block { format!(" {value}") } else { value.to_string() }
    }
}

#[derive(Debug, Clone)]
struct Frontmatter {
    close_start: usize,
    fields: Vec<FrontmatterField>,
}

#[derive(Debug, Clone)]
struct MarkupSpan {
    start: usize,
    end: usize,
    label: String,
    ordinal: usize,
}

#[derive(Debug, Clone)]
struct BlockSpan {
    start: usize,
    end: usize,
    language: String,
    ordinal: usize,
}

#[derive(Debug, Clone)]
struct EditPlan {
    kind: MarkdownAnchorKind,
    label: String,
    ordinal: usize,
    start: usize,
    end: usize,
    replacement: String,
}

pub fn validate_markdown_format(source: &str) -> Result<MarkdownFormatValidation, BackendError> {
    if source.chars().count() > MAX_DOCUMENT_CHARS {
        return Err(BackendError::invalid_input(
            "El documento Markdown supera el límite de tamaño.",
        ));
    }
    let mut diagnostics = Vec::new();
    let lines = line_spans(source);
    let mut in_fence: Option<(char, usize)> = None;
    for line in &lines {
        if let Some((character, length)) = fence_marker(&line.text) {
            match in_fence {
                Some((open_character, open_length))
                    if character == open_character && length >= open_length =>
                {
                    in_fence = None;
                }
                None => in_fence = Some((character, length)),
                _ => {}
            }
        }
    }
    if let Some((character, _)) = in_fence {
        diagnostics.push(format!("Bloque fenced sin cierre ({character})."));
    }
    if frontmatter(source).is_err() {
        diagnostics.push("Frontmatter sin cierre o con una entrada inválida.".into());
    }
    if semantic_ranges(source, "[[", "]]", MarkdownAnchorKind::Wikilink).is_err()
        || semantic_ranges(source, "{{", "}}", MarkdownAnchorKind::Template).is_err()
    {
        diagnostics.push("Markdown con delimitador semántico sin cierre.".into());
    }
    let result = MarkdownFormatValidation {
        valid: diagnostics.is_empty(),
        diagnostics,
    };
    if result.valid {
        Ok(result)
    } else {
        Err(BackendError::invalid_input(result.diagnostics.join(" ")))
    }
}

pub fn preview_markdown_edit(
    source: &str,
    request: &MarkdownEditRequest,
) -> Result<MarkdownEditPreview, BackendError> {
    request.locator.validate()?;
    validate_operation_id(&request.operation_id)?;
    validate_markdown_format(source)?;
    let current_revision = compute_document_revision(source);
    if let Some(expected_revision) = request.expected_revision {
        if expected_revision != current_revision {
            return Err(revision_conflict(
                &request.operation_id,
                expected_revision,
                current_revision,
            ));
        }
    }
    let plan = plan_operation(source, &request.locator, &request.operation)?;
    let new_content = replace_range(source, plan.start, plan.end, &plan.replacement)?;
    if new_content.chars().count() > MAX_DOCUMENT_CHARS {
        return Err(BackendError::invalid_input(
            "El documento Markdown supera el límite de tamaño.",
        ));
    }
    let new_format = validate_markdown_format(&new_content)?;
    let anchor = make_anchor(
        &request.locator,
        &plan.kind,
        &plan.label,
        plan.ordinal,
        source,
        plan.start,
        plan.end,
    );
    let old_text = source[plan.start..plan.end].to_string();
    let new_text = plan.replacement;
    let hunk = MarkdownHunk {
        id: hunk_id(&anchor, &new_text),
        anchor: anchor.clone(),
        old_text,
        new_text,
    };
    Ok(MarkdownEditPreview {
        operation_id: request.operation_id.clone(),
        document_id: document_id_from_locator(&request.locator),
        locator: request.locator.clone(),
        expected_revision: current_revision,
        current_revision,
        old_content: source.to_string(),
        new_content,
        anchors: vec![anchor],
        hunks: vec![hunk],
        format: new_format,
    })
}

pub fn preview_markdown_edit_from_port(
    port: &dyn LibraryDocumentReadPort,
    request: &MarkdownEditRequest,
) -> Result<MarkdownEditPreview, BackendError> {
    let document = port.read_document(&request.locator)?;
    preview_document_edit(&document, request)
}

pub fn preview_multi_document_markdown_edit(
    port: &dyn LibraryDocumentReadPort,
    request: &MultiDocumentMarkdownEditRequest,
) -> Result<MultiDocumentMarkdownPreview, BackendError> {
    validate_operation_id(&request.operation_id)?;
    if request.edits.is_empty() || request.edits.len() > MAX_MULTI_DOCUMENT_EDITS {
        return Err(BackendError::invalid_input(
            "La operación multi-documento no tiene un tamaño válido.",
        ));
    }
    // Edits of the same document run in the order given, one after another.
    let mut documents: Vec<(&DocumentLocatorDto, Vec<&MarkdownOperation>)> = Vec::new();
    for edit in &request.edits {
        if edit.locator.library_id != request.edits[0].locator.library_id {
            return Err(scope_error(
                "Una operación multi-documento no puede cruzar bibliotecas.",
            ));
        }
        match documents.iter_mut().find(|(locator, _)| locator.path() == edit.locator.path()) {
            Some((_, operations)) => operations.push(&edit.operation),
            None => documents.push((&edit.locator, vec![&edit.operation])),
        }
    }
    if documents.len() > MAX_MULTI_DOCUMENT_DOCUMENTS {
        return Err(BackendError::invalid_input(format!(
            "Una operación multi-documento cambia hasta {MAX_MULTI_DOCUMENT_DOCUMENTS} documentos; dividila en tandas."
        )));
    }
    // Every document is checked before answering, so one missing page in a
    // long batch names all the edits to fix instead of only the first.
    let total = documents.len();
    let mut previews = Vec::with_capacity(total);
    let mut failures = Vec::new();
    for (index, (locator, operations)) in documents.into_iter().enumerate() {
        let operation_id = child_operation_id(&request.operation_id, index, locator.path());
        match port
            .read_document(locator)
            .and_then(|document| preview_chained_edits(&document, &operation_id, &operations))
        {
            Ok(preview) => previews.push(preview),
            Err(error) if matches!(error.code, BackendErrorCode::Cancelled | BackendErrorCode::Timeout) => return Err(error),
            Err(error) => failures.push((locator.path().to_string(), error)),
        }
    }
    if !failures.is_empty() {
        return Err(batch_failure(&failures, total));
    }
    let documents = previews
        .iter()
        .map(|preview| MarkdownPreviewDocument {
            document_id: preview.document_id.clone(),
            path: preview.locator.path().to_string(),
            expected_revision: preview.expected_revision,
            current_revision: preview.current_revision,
        })
        .collect::<Vec<_>>();
    let hunks = previews
        .iter()
        .flat_map(|preview| preview.hunks.clone())
        .collect::<Vec<_>>();
    if hunks.len() > MAX_MARKDOWN_HUNKS {
        return Err(BackendError::invalid_input(
            "El preview Markdown supera el límite de hunks.",
        ));
    }
    Ok(MultiDocumentMarkdownPreview {
        operation_id: request.operation_id.clone(),
        previews,
        documents,
        hunks,
        format: MarkdownFormatValidation {
            valid: true,
            diagnostics: Vec::new(),
        },
    })
}

pub fn apply_markdown_preview(
    port: &dyn RecoverableAtomicWritePort,
    preview: &MarkdownEditPreview,
    selected_hunk_ids: &[String],
) -> Result<MarkdownApplyResult, BackendError> {
    validate_preview(preview)?;
    let selected = selected_hunks(&preview.hunks, selected_hunk_ids)?;
    if selected.is_empty() {
        return Ok(MarkdownApplyResult {
            changed: false,
            receipt: None,
        });
    }
    let content = apply_hunks(&preview.old_content, selected)?;
    validate_markdown_format(&content)?;
    let receipt = port.write_atomic(&AtomicWriteRequest {
        operation_id: preview.operation_id.clone(),
        locator: preview.locator.clone(),
        content,
        expected_revision: preview.expected_revision,
    })?;
    Ok(MarkdownApplyResult {
        changed: true,
        receipt: Some(receipt),
    })
}

/// Materializes a previously reviewed preview without touching storage.
/// Adapters use this helper when their native write port is not expressed as a
/// `RecoverableAtomicWritePort`; the caller must still enforce the current
/// revision immediately before persisting the returned source.
pub fn materialize_markdown_preview(
    preview: &MarkdownEditPreview,
    selected_hunk_ids: &[String],
) -> Result<Option<String>, BackendError> {
    validate_preview(preview)?;
    let selected = selected_hunks(&preview.hunks, selected_hunk_ids)?;
    if selected.is_empty() {
        return Ok(None);
    }
    let content = apply_hunks(&preview.old_content, selected)?;
    validate_markdown_format(&content)?;
    Ok(Some(content))
}

pub fn apply_multi_document_markdown_preview(
    port: &dyn LibraryDocumentPort,
    preview: &MultiDocumentMarkdownPreview,
    selected_hunk_ids: &[String],
) -> Result<MultiDocumentMarkdownApplyResult, BackendError> {
    if preview.previews.is_empty() || preview.previews.len() > MAX_MULTI_DOCUMENT_DOCUMENTS {
        return Err(BackendError::invalid_input(
            "El preview multi-document no tiene un tamaño válido.",
        ));
    }
    let selected = selected_hunk_set(&preview.hunks, selected_hunk_ids)?;
    if selected.is_empty() {
        return Ok(MultiDocumentMarkdownApplyResult {
            changed: false,
            receipts: Vec::new(),
        });
    }
    // Preflight every document before the first write. This prevents a known
    // stale sibling from allowing a partial multi-document mutation.
    for document in &preview.previews {
        if document
            .hunks
            .iter()
            .any(|hunk| selected.contains(&hunk.id))
        {
            let check = port.check_revision(&RevisionRequest {
                locator: document.locator.clone(),
                expected_revision: document.expected_revision,
            })?;
            if !check.matches {
                return Err(revision_conflict(
                    &document.operation_id,
                    document.expected_revision,
                    check.current_revision,
                ));
            }
        }
    }
    let mut receipts = Vec::new();
    for document in &preview.previews {
        let ids = document
            .hunks
            .iter()
            .filter(|hunk| selected.contains(&hunk.id))
            .map(|hunk| hunk.id.clone())
            .collect::<Vec<_>>();
        if !ids.is_empty() {
            receipts.push(
                apply_markdown_preview(port, document, &ids)?
                    .receipt
                    .ok_or_else(|| {
                        BackendError::new(
                            BackendErrorCode::Internal,
                            "La aplicación Markdown no devolvió un receipt.",
                            true,
                        )
                    })?,
            );
        }
    }
    Ok(MultiDocumentMarkdownApplyResult {
        changed: !receipts.is_empty(),
        receipts,
    })
}

fn preview_document_edit(
    document: &DocumentContent,
    request: &MarkdownEditRequest,
) -> Result<MarkdownEditPreview, BackendError> {
    if document.locator != request.locator {
        return Err(scope_error(
            "El documento leído no coincide con el locator solicitado.",
        ));
    }
    if let Some(expected_revision) = request.expected_revision {
        if expected_revision != document.revision {
            return Err(revision_conflict(
                &request.operation_id,
                expected_revision,
                document.revision,
            ));
        }
    }
    let mut source_request = request.clone();
    source_request.expected_revision = None;
    let preview = preview_markdown_edit(&document.content, &source_request)?;
    Ok(MarkdownEditPreview {
        document_id: document.document_id.clone(),
        current_revision: document.revision,
        expected_revision: document.revision,
        ..preview
    })
}

/// The error of a batch with documents that failed: each one with its
/// reason and what to do; nothing was written.
fn batch_failure(failures: &[(String, BackendError)], total: usize) -> BackendError {
    let code = if failures.iter().all(|(_, error)| error.code == failures[0].1.code) {
        failures[0].1.code
    } else {
        BackendErrorCode::InvalidInput
    };
    let listed = failures
        .iter()
        .map(|(path, error)| format!("- {path}: {}", error.message))
        .collect::<Vec<_>>()
        .join("\n");
    let ready = total - failures.len();
    BackendError::new(
        code,
        format!(
            "No se aplicó ningún cambio: {} de {total} documentos de la tanda fallaron.\n{listed}\nCorregí o sacá esas ediciones y volvé a mandar la tanda; los otros {ready} documentos están bien.",
            failures.len()
        ),
        failures.iter().all(|(_, error)| error.retryable),
    )
}

/// The frontmatter keys an edit changed, with their new value (`None` when
/// it removed the key), so the result of a batch says where it left a chain.
pub fn frontmatter_changes(before: &str, after: &str) -> BTreeMap<String, Option<String>> {
    let (before, _) = crate::library_tools::parse_frontmatter(before);
    let (after, _) = crate::library_tools::parse_frontmatter(after);
    let mut changes = BTreeMap::new();
    for (key, value) in &after {
        if before.get(key) != Some(value) {
            changes.insert(key.clone(), Some(value.clone()));
        }
    }
    for key in before.keys().filter(|key| !after.contains_key(*key)) {
        changes.insert(key.clone(), None);
    }
    changes
}

/// The preview of one or more operations on a document. Several operations
/// run one after another on the previous result and leave a single hunk with
/// the span of the original text that changed.
fn preview_chained_edits(
    document: &DocumentContent,
    operation_id: &str,
    operations: &[&MarkdownOperation],
) -> Result<MarkdownEditPreview, BackendError> {
    let request = |operation: &MarkdownOperation| MarkdownEditRequest {
        operation_id: operation_id.to_string(),
        locator: document.locator.clone(),
        expected_revision: None,
        operation: operation.clone(),
    };
    let first = preview_document_edit(document, &request(operations[0]))?;
    if operations.len() == 1 {
        return Ok(first);
    }
    let mut content = first.new_content.clone();
    for operation in &operations[1..] {
        content = preview_markdown_edit(&content, &request(operation))?.new_content;
    }
    let (start, old_end, new_end) = changed_span(&document.content, &content);
    let anchor = make_anchor(
        &document.locator,
        &MarkdownAnchorKind::Document,
        "documento",
        0,
        &document.content,
        start,
        old_end,
    );
    let new_text = content[start..new_end].to_string();
    let hunk = MarkdownHunk {
        id: hunk_id(&anchor, &new_text),
        anchor: anchor.clone(),
        old_text: document.content[start..old_end].to_string(),
        new_text,
    };
    Ok(MarkdownEditPreview {
        format: validate_markdown_format(&content)?,
        new_content: content,
        anchors: vec![anchor],
        hunks: vec![hunk],
        ..first
    })
}

/// Byte span that differs between two texts: where it starts and where it
/// ends in each one.
fn changed_span(old: &str, new: &str) -> (usize, usize, usize) {
    let prefix = old
        .char_indices()
        .zip(new.chars())
        .take_while(|((_, old_char), new_char)| old_char == new_char)
        .last()
        .map_or(0, |((index, character), _)| index + character.len_utf8());
    let suffix = old[prefix..]
        .chars()
        .rev()
        .zip(new[prefix..].chars().rev())
        .take_while(|(old_char, new_char)| old_char == new_char)
        .map(|(character, _)| character.len_utf8())
        .sum::<usize>();
    (prefix, old.len() - suffix, new.len() - suffix)
}

fn plan_operation(
    source: &str,
    locator: &DocumentLocatorDto,
    operation: &MarkdownOperation,
) -> Result<EditPlan, BackendError> {
    match operation {
        MarkdownOperation::SetFrontmatter { key, value } => {
            let key = valid_key(key)?;
            valid_value(value)?;
            let newline = newline_for(source);
            if let Some(metadata) = frontmatter(source)? {
                if let Some(field) = metadata.fields.iter().find(|field| field.key == key) {
                    return Ok(EditPlan {
                        kind: MarkdownAnchorKind::Frontmatter,
                        label: key.clone(),
                        ordinal: field_ordinal(&metadata.fields, &key),
                        start: field.line.start,
                        end: field.line.end,
                        replacement: format!("{}: {}{}", key, serialize_value(value), newline),
                    });
                }
                return Ok(EditPlan {
                    kind: MarkdownAnchorKind::Frontmatter,
                    label: key.clone(),
                    ordinal: metadata.fields.len(),
                    start: metadata.close_start,
                    end: metadata.close_start,
                    replacement: format!("{}: {}{}", key, serialize_value(value), newline),
                });
            }
            Ok(EditPlan {
                kind: MarkdownAnchorKind::Frontmatter,
                label: key.clone(),
                ordinal: 0,
                start: 0,
                end: 0,
                replacement: format!(
                    "---{newline}{key}: {}{newline}---{newline}",
                    serialize_value(value)
                ),
            })
        }
        MarkdownOperation::RemoveFrontmatter { key } => {
            let key = valid_key(key)?;
            let metadata = frontmatter(source)?.ok_or_else(|| {
                BackendError::invalid_input("La propiedad de frontmatter no existe.")
            })?;
            let field = metadata
                .fields
                .iter()
                .find(|field| field.key == key)
                .ok_or_else(|| {
                    BackendError::invalid_input("La propiedad de frontmatter no existe.")
                })?;
            Ok(EditPlan {
                kind: MarkdownAnchorKind::Frontmatter,
                label: key.clone(),
                ordinal: field_ordinal(&metadata.fields, &key),
                start: field.line.start,
                end: field.line.end,
                replacement: String::new(),
            })
        }
        MarkdownOperation::AddTag { tag } => edit_tag(source, tag, true),
        MarkdownOperation::RemoveTag { tag } => edit_tag(source, tag, false),
        MarkdownOperation::SetFact { key, value } => edit_fact(source, key, Some(value)),
        MarkdownOperation::RemoveFact { key } => edit_fact(source, key, None),
        MarkdownOperation::AddWikilink { target, alias } => {
            let target = valid_wikilink_target(target)?;
            let text = wikilink_text(&target, alias.as_deref())?;
            append_plan(source, MarkdownAnchorKind::Wikilink, target, text)
        }
        MarkdownOperation::ReplaceWikilink {
            anchor_id,
            target,
            alias,
        } => {
            let target = valid_wikilink_target(target)?;
            let spans = wikilinks(source)?;
            let (span, anchor) = find_markup_anchor(
                locator,
                source,
                &spans,
                MarkdownAnchorKind::Wikilink,
                anchor_id,
            )?;
            Ok(EditPlan {
                kind: MarkdownAnchorKind::Wikilink,
                label: target.clone(),
                ordinal: anchor.ordinal,
                start: span.start,
                end: span.end,
                replacement: wikilink_text(&target, alias.as_deref())?,
            })
        }
        MarkdownOperation::InsertTemplate { name, body } => {
            let name = valid_name(name)?;
            valid_value(body)?;
            append_plan(
                source,
                MarkdownAnchorKind::Template,
                name.clone(),
                template_text(&name, body),
            )
        }
        MarkdownOperation::ReplaceTemplate { anchor_id, body } => {
            valid_value(body)?;
            let spans = templates(source)?;
            let (span, anchor) = find_markup_anchor(
                locator,
                source,
                &spans,
                MarkdownAnchorKind::Template,
                anchor_id,
            )?;
            Ok(EditPlan {
                kind: MarkdownAnchorKind::Template,
                label: span.label.clone(),
                ordinal: anchor.ordinal,
                start: span.start,
                end: span.end,
                replacement: template_text(&span.label, body),
            })
        }
        MarkdownOperation::InsertBlock { language, content } => {
            let language = valid_name(language)?;
            valid_value(content)?;
            append_plan(
                source,
                MarkdownAnchorKind::Block,
                language.clone(),
                block_text(&language, content),
            )
        }
        MarkdownOperation::ReplaceBlock {
            anchor_id,
            language,
            content,
        } => {
            let language = valid_name(language)?;
            valid_value(content)?;
            let blocks = blocks(source);
            let (span, anchor) = find_block_anchor(locator, source, &blocks, anchor_id)?;
            Ok(EditPlan {
                kind: MarkdownAnchorKind::Block,
                label: language.clone(),
                ordinal: anchor.ordinal,
                start: span.start,
                end: span.end,
                replacement: block_text(&language, content),
            })
        }
        MarkdownOperation::ReplaceText { find, replace } => edit_text(source, find, replace),
        MarkdownOperation::ReplaceSection { heading, content } => edit_section(source, heading, content),
    }
}

/// Replaces the only occurrence of `find`. The model writes `\n`; a note
/// with `\r\n` line ends keeps them.
fn edit_text(source: &str, find: &str, replace: &str) -> Result<EditPlan, BackendError> {
    valid_value(find)?;
    valid_value(replace)?;
    if find.trim().is_empty() {
        return Err(BackendError::invalid_input(
            "replaceText necesita en find el texto exacto que se cambia.",
        ));
    }
    let newline = newline_for(source);
    let exact = find.replace('\n', newline);
    let found = source.match_indices(&exact).map(|(start, _)| (start, start + exact.len())).collect::<Vec<_>>();
    // Copied from a reading, a table may differ in its padding, trailing
    // spaces or `<br />`: those are compared loosely when nothing matches.
    let found = if found.is_empty() { loose_matches(source, find) } else { found };
    let Some(&(start, end)) = found.first() else {
        return Err(BackendError::invalid_input(
            "El texto de find no está en el documento: copialo tal cual de la última lectura, con sus mayúsculas, acentos y signos. Para cambiar una tabla o una sección entera usá replaceSection {heading, content}.",
        ));
    };
    if found.len() > 1 {
        return Err(BackendError::invalid_input(format!(
            "El texto de find aparece {} veces en el documento: agregá las palabras de alrededor para que aparezca una sola vez.",
            found.len()
        )));
    }
    Ok(EditPlan {
        kind: MarkdownAnchorKind::Document,
        label: "texto".to_string(),
        ordinal: line_number_at(source, start),
        start,
        end,
        replacement: replace.replace('\n', newline),
    })
}

/// `text` with runs of spaces and tabs as one space, no spaces at the end of
/// a line, `\r\n` as `\n` and every `<br>`, `<br/>` or `<br />` as `<br>`;
/// with, for each byte, the range of `text` it comes from.
fn loose_text(text: &str) -> (String, Vec<(usize, usize)>) {
    let mut out = String::new();
    let mut spans = Vec::new();
    let bytes = text.as_bytes();
    let mut index = 0;
    while index < text.len() {
        let rest = &text[index..];
        if let Some(length) = line_break_tag(rest) {
            out.push_str("<br>");
            spans.extend(std::iter::repeat_n((index, index + length), 4));
            index += length;
            continue;
        }
        if bytes[index] == b' ' || bytes[index] == b'\t' {
            let run = rest.bytes().take_while(|byte| *byte == b' ' || *byte == b'\t').count();
            let next = bytes.get(index + run).copied();
            if !matches!(next, None | Some(b'\n') | Some(b'\r')) {
                out.push(' ');
                spans.push((index, index + run));
            }
            index += run;
            continue;
        }
        if rest.starts_with("\r\n") {
            index += 1;
            continue;
        }
        let character = rest.chars().next().expect("not at the end");
        out.push(character);
        spans.extend(std::iter::repeat_n((index, index + character.len_utf8()), character.len_utf8()));
        index += character.len_utf8();
    }
    (out, spans)
}

/// The length of a `<br>`, `<br/>` or `<br />` at the start of `text`.
fn line_break_tag(text: &str) -> Option<usize> {
    let head = text.get(..3)?;
    if !head.eq_ignore_ascii_case("<br") {
        return None;
    }
    let after = &text[3..];
    let spaces = after.bytes().take_while(|byte| *byte == b' ').count();
    let after = &after[spaces..];
    let close = if after.starts_with("/>") { 2 } else if after.starts_with('>') { 1 } else { return None };
    Some(3 + spaces + close)
}

/// The ranges of `source` that match `find` compared loosely (`loose_text`).
fn loose_matches(source: &str, find: &str) -> Vec<(usize, usize)> {
    let (find, _) = loose_text(find.trim_matches([' ', '\t']));
    if find.trim().is_empty() {
        return Vec::new();
    }
    let (text, spans) = loose_text(source);
    text.match_indices(&find).map(|(start, _)| (spans[start].0, spans[start + find.len() - 1].1)).collect()
}

/// The heading lines of `source` outside fenced blocks: (line, level, text).
fn headings(source: &str) -> Vec<(LineSpan, usize, String)> {
    let mut in_fence: Option<(char, usize)> = None;
    let mut found = Vec::new();
    for line in line_spans(source) {
        if let Some((character, length)) = fence_marker(&line.text) {
            match in_fence {
                Some((open, open_length)) if character == open && length >= open_length => in_fence = None,
                None => in_fence = Some((character, length)),
                _ => {}
            }
            continue;
        }
        if in_fence.is_some() {
            continue;
        }
        let level = line.text.bytes().take_while(|byte| *byte == b'#').count();
        if (1..=6).contains(&level) && line.text[level..].starts_with(' ') {
            let text = line.text[level..].trim().trim_end_matches('#').trim().to_string();
            found.push((line, level, text));
        }
    }
    found
}

fn edit_section(source: &str, heading: &str, content: &str) -> Result<EditPlan, BackendError> {
    valid_value(content)?;
    let wanted = heading.trim().trim_start_matches('#').trim();
    if wanted.is_empty() {
        return Err(BackendError::invalid_input("replaceSection necesita en heading el texto del encabezado."));
    }
    let same = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase() == wanted.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
    let all = headings(source);
    let matching = all.iter().enumerate().filter(|(_, (_, _, text))| same(text)).collect::<Vec<_>>();
    let [(index, (line, level, text))] = matching.as_slice() else {
        if matching.is_empty() {
            let names = all.iter().take(30).map(|(_, _, text)| format!("«{text}»")).collect::<Vec<_>>().join(", ");
            return Err(BackendError::invalid_input(format!("No hay un encabezado «{wanted}» en el documento. Encabezados: {names}.")));
        }
        return Err(BackendError::invalid_input(format!(
            "Hay {} encabezados «{wanted}»: cambiá la sección con replaceText.",
            matching.len()
        )));
    };
    let end = all[index + 1..].iter().find(|(_, other, _)| other <= level).map(|(next, _, _)| next.start);
    let newline = newline_for(source);
    let body = content.trim_matches(['\n', '\r']).replace("\r\n", "\n").replace('\n', newline);
    let replacement = match (body.is_empty(), end) {
        (true, Some(_)) => newline.to_string(),
        (true, None) => String::new(),
        (false, Some(_)) => format!("{newline}{body}{newline}{newline}"),
        (false, None) => format!("{newline}{body}{newline}"),
    };
    Ok(EditPlan {
        kind: MarkdownAnchorKind::Document,
        label: text.clone(),
        ordinal: line_number_at(source, line.start),
        start: line.end,
        end: end.unwrap_or(source.len()),
        replacement,
    })
}

fn edit_tag(source: &str, tag: &str, add: bool) -> Result<EditPlan, BackendError> {
    let tag = valid_tag(tag)?;
    let Some(metadata) = frontmatter(source)? else {
        if !add {
            return Err(BackendError::invalid_input("El tag no existe."));
        }
        let newline = newline_for(source);
        return Ok(EditPlan {
            kind: MarkdownAnchorKind::Tag,
            label: tag.clone(),
            ordinal: 0,
            start: 0,
            end: 0,
            replacement: format!("---{newline}tags: [{tag}]{newline}---{newline}"),
        });
    };
    let field = metadata.fields.iter().find(|field| field.key == "tags");
    let (mut tags, field) = match field {
        Some(field) => (parse_tags(&field.value)?, Some(field)),
        None => (Vec::new(), None),
    };
    let existing = tags.iter().any(|value| value.eq_ignore_ascii_case(&tag));
    if add && existing {
        return Err(BackendError::invalid_input("El tag ya existe."));
    }
    if !add && !existing {
        return Err(BackendError::invalid_input("El tag no existe."));
    }
    if add {
        tags.push(tag.clone());
    } else {
        tags.retain(|value| !value.eq_ignore_ascii_case(&tag));
    }
    tags.sort();
    tags.dedup();
    let value = format!("[{}]", tags.join(", "));
    if let Some(field) = field {
        Ok(EditPlan {
            kind: MarkdownAnchorKind::Tag,
            label: tag,
            ordinal: 0,
            start: field.value_start,
            end: field.value_end,
            replacement: field.replacement(&value),
        })
    } else {
        let newline = newline_for(source);
        Ok(EditPlan {
            kind: MarkdownAnchorKind::Tag,
            label: tag,
            ordinal: 0,
            start: metadata.close_start,
            end: metadata.close_start,
            replacement: format!("tags: {}{}", value, newline),
        })
    }
}

fn edit_fact(source: &str, key: &str, value: Option<&String>) -> Result<EditPlan, BackendError> {
    let key = valid_fact_key(key)?;
    let lines = line_spans(source);
    let mut found = None;
    let mut ordinal = 0;
    for line in &lines {
        if let Some((candidate, value_start)) = fact_parts(line, source) {
            if candidate == key {
                found = Some((line.clone(), value_start));
                break;
            }
            ordinal += 1;
        }
    }
    match (found, value) {
        (Some((line, value_start)), Some(value)) => {
            valid_value(value)?;
            Ok(EditPlan {
                kind: MarkdownAnchorKind::Fact,
                label: key,
                ordinal,
                start: value_start,
                end: line.text_end,
                replacement: value.clone(),
            })
        }
        (Some((line, _)), None) => Ok(EditPlan {
            kind: MarkdownAnchorKind::Fact,
            label: key,
            ordinal,
            start: line.start,
            end: line.end,
            replacement: String::new(),
        }),
        (None, Some(value)) => {
            valid_value(value)?;
            append_plan(
                source,
                MarkdownAnchorKind::Fact,
                key.clone(),
                format!("{key}:: {value}"),
            )
        }
        (None, None) => Err(BackendError::invalid_input("El fact no existe.")),
    }
}

fn append_plan(
    source: &str,
    kind: MarkdownAnchorKind,
    label: String,
    text: String,
) -> Result<EditPlan, BackendError> {
    let prefix = if source.is_empty() || source.ends_with('\n') {
        String::new()
    } else {
        newline_for(source).to_string()
    };
    let suffix = if text.ends_with('\n') {
        String::new()
    } else {
        newline_for(source).to_string()
    };
    Ok(EditPlan {
        kind,
        label,
        ordinal: 0,
        start: source.len(),
        end: source.len(),
        replacement: format!("{prefix}{text}{suffix}"),
    })
}

fn find_markup_anchor(
    locator: &DocumentLocatorDto,
    source: &str,
    spans: &[MarkupSpan],
    kind: MarkdownAnchorKind,
    anchor_id: &str,
) -> Result<(MarkupSpan, MarkdownAnchor), BackendError> {
    for span in spans {
        let anchor = make_anchor(
            locator,
            &kind,
            &span.label,
            span.ordinal,
            source,
            span.start,
            span.end,
        );
        if anchor.id == anchor_id {
            return Ok((span.clone(), anchor));
        }
    }
    Err(BackendError::invalid_input("El anchor Markdown no existe."))
}

fn find_block_anchor(
    locator: &DocumentLocatorDto,
    source: &str,
    spans: &[BlockSpan],
    anchor_id: &str,
) -> Result<(BlockSpan, MarkdownAnchor), BackendError> {
    for span in spans {
        let anchor = make_anchor(
            locator,
            &MarkdownAnchorKind::Block,
            &span.language,
            span.ordinal,
            source,
            span.start,
            span.end,
        );
        if anchor.id == anchor_id {
            return Ok((span.clone(), anchor));
        }
    }
    Err(BackendError::invalid_input("El anchor Markdown no existe."))
}

fn validate_preview(preview: &MarkdownEditPreview) -> Result<(), BackendError> {
    if preview.hunks.is_empty() || preview.hunks.len() > MAX_MARKDOWN_HUNKS {
        return Err(BackendError::invalid_input(
            "El preview Markdown no tiene un tamaño válido.",
        ));
    }
    validate_markdown_format(&preview.old_content)?;
    validate_markdown_format(&preview.new_content)?;
    preview.locator.validate()
}

fn selected_hunks<'a>(
    hunks: &'a [MarkdownHunk],
    selected_ids: &[String],
) -> Result<Vec<&'a MarkdownHunk>, BackendError> {
    let selected = selected_hunk_set(hunks, selected_ids)?;
    Ok(hunks
        .iter()
        .filter(|hunk| selected.contains(&hunk.id))
        .collect())
}

fn selected_hunk_set(
    hunks: &[MarkdownHunk],
    selected_ids: &[String],
) -> Result<HashSet<String>, BackendError> {
    let known = hunks
        .iter()
        .map(|hunk| hunk.id.clone())
        .collect::<HashSet<_>>();
    let selected = selected_ids.iter().cloned().collect::<HashSet<_>>();
    if selected.len() != selected_ids.len() || selected.iter().any(|id| !known.contains(id)) {
        return Err(BackendError::invalid_input(
            "La selección contiene un hunk desconocido o repetido.",
        ));
    }
    if selected_ids.is_empty() {
        return Ok(known);
    }
    Ok(selected)
}

fn apply_hunks(source: &str, hunks: Vec<&MarkdownHunk>) -> Result<String, BackendError> {
    let mut ranges = hunks
        .into_iter()
        .map(|hunk| {
            let start = hunk.anchor.start_byte;
            let end = hunk.anchor.end_byte;
            if start > end || end > source.len() || &source[start..end] != hunk.old_text {
                return Err(BackendError::new(
                    BackendErrorCode::Conflict,
                    "El anchor del preview ya no coincide con el documento.",
                    true,
                ));
            }
            Ok((start, end, hunk.new_text.as_str()))
        })
        .collect::<Result<Vec<_>, BackendError>>()?;
    ranges.sort_by_key(|range| range.0);
    if ranges.windows(2).any(|pair| pair[0].1 > pair[1].0) {
        return Err(BackendError::invalid_input(
            "Los hunks seleccionados se superponen.",
        ));
    }
    let mut result = source.to_string();
    for (start, end, replacement) in ranges.into_iter().rev() {
        result.replace_range(start..end, replacement);
    }
    Ok(result)
}

fn make_anchor(
    locator: &DocumentLocatorDto,
    kind: &MarkdownAnchorKind,
    label: &str,
    ordinal: usize,
    source: &str,
    start: usize,
    end: usize,
) -> MarkdownAnchor {
    let text = &source[start.min(source.len())..end.min(source.len())];
    let kind_name = format!("{kind:?}").to_lowercase();
    let identity = format!("{}|{}|{}|{}", locator.path(), kind_name, label, ordinal);
    let id = format!("anchor-{:016x}", stable_hash(&identity));
    MarkdownAnchor {
        id,
        kind: kind.clone(),
        label: label.to_string(),
        ordinal,
        start_byte: start,
        end_byte: end,
        start_line: line_number_at(source, start) as u32,
        end_line: line_number_at(source, end.max(start)) as u32,
        fingerprint: stable_hash(text),
    }
}

fn hunk_id(anchor: &MarkdownAnchor, new_text: &str) -> String {
    format!(
        "hunk-{:016x}",
        stable_hash(&format!("{}|{}", anchor.id, new_text))
    )
}

/// Adds the frontmatter properties every library note carries when they are
/// missing (`createdAt`, `nextPage`, `previousPage`, `contexto`). Returns
/// `None` when nothing changes, for empty documents and for malformed
/// frontmatter, which is never rewritten implicitly. A ColdPass vault is not
/// a note: a frontmatter in front of its header broke the vault.
pub fn ensure_markdown_defaults(source: &str, created_at_ms: u64) -> Option<String> {
    if source.is_empty() || crate::coldpass::is_coldpass_vault(source) {
        return None;
    }
    let metadata = frontmatter(source).ok()?;
    let newline = newline_for(source);
    let present = metadata
        .as_ref()
        .map(|metadata| {
            metadata
                .fields
                .iter()
                .map(|field| field.key.clone())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let defaults = [
        ("createdAt", created_at_ms.to_string()),
        ("nextPage", "N/A".to_string()),
        ("previousPage", "N/A".to_string()),
        (
            "contexto",
            crate::library_config::DEFAULT_CONTEXT_TAG.to_string(),
        ),
    ];
    let missing = defaults
        .iter()
        .filter(|(key, _)| !present.iter().any(|existing| existing == key))
        .map(|(key, value)| format!("{key}: {}{newline}", serialize_value(value)))
        .collect::<String>();
    if missing.is_empty() {
        return None;
    }
    match metadata {
        Some(metadata) => {
            replace_range(source, metadata.close_start, metadata.close_start, &missing).ok()
        }
        None => Some(format!("---{newline}{missing}---{newline}{source}")),
    }
}

/// The text after a closed frontmatter block, or all of `source` without one.
pub fn without_frontmatter(source: &str) -> &str {
    let lines = line_spans(source);
    match frontmatter_lines(source) {
        Ok(Some((_, close_start))) => lines
            .iter()
            .find(|line| line.start == close_start)
            .map_or(source, |line| &source[line.end..]),
        _ => source,
    }
}

/// Frontmatter property that shows a note on pages. Notes without it open in
/// the normal, continuous editor.
pub const PAGE_MODE_PROPERTY: &str = "pageMode";

/// Lines between the frontmatter fences and where the closing fence starts;
/// `None` without frontmatter. An opening fence without a closing one is an
/// error, so a malformed note is never rewritten.
fn frontmatter_lines(source: &str) -> Result<Option<(Vec<LineSpan>, usize)>, BackendError> {
    let lines = line_spans(source);
    if lines.first().is_none_or(|line| line.text != "---") {
        return Ok(None);
    }
    let close = lines
        .iter()
        .skip(1)
        .position(|line| line.text == "---" || line.text == "...")
        .map(|index| index + 1)
        .ok_or_else(|| BackendError::invalid_input("El frontmatter no tiene cierre."))?;
    Ok(Some((lines[1..close].to_vec(), lines[close].start)))
}

/// Value of a top-level `key: value` line. Indented lines belong to lists
/// or maps (`tags:`, `vars:`) and are skipped.
fn top_level_value<'a>(line: &'a LineSpan, key: &str) -> Option<&'a str> {
    if line.text.starts_with([' ', '\t']) {
        return None;
    }
    let (name, value) = line.text.split_once(':')?;
    (name.trim() == key).then(|| value.trim())
}

/// Whether the note asks to be shown on pages (`pageMode: true`).
pub fn note_page_mode(source: &str) -> bool {
    let Ok(Some((lines, _))) = frontmatter_lines(source) else {
        return false;
    };
    lines
        .iter()
        .filter_map(|line| top_level_value(line, PAGE_MODE_PROPERTY))
        .last()
        .is_some_and(|value| value.trim_matches(['"', '\'']).eq_ignore_ascii_case("true"))
}

/// The note with page mode turned on (`pageMode: true`) or off (the
/// property removed, so the note goes back to the normal editor).
pub fn set_note_page_mode(source: &str, enabled: bool) -> Result<String, BackendError> {
    let newline = newline_for(source);
    let property = format!("{PAGE_MODE_PROPERTY}: true");
    let Some((lines, close_start)) = frontmatter_lines(source)? else {
        return Ok(if enabled {
            format!("---{newline}{property}{newline}---{newline}{source}")
        } else {
            source.to_string()
        });
    };
    let existing = lines
        .iter()
        .filter(|line| top_level_value(line, PAGE_MODE_PROPERTY).is_some())
        .collect::<Vec<_>>();
    if enabled {
        return match existing.first() {
            Some(line) => replace_range(source, line.start, line.text_end, &property),
            None => replace_range(source, close_start, close_start, &format!("{property}{newline}")),
        };
    }
    let mut result = source.to_string();
    for line in existing.iter().rev() {
        result.replace_range(line.start..line.end, "");
    }
    Ok(result)
}

/// The note with `contexto` set to `tag`: the value is replaced, or the key
/// added (with a frontmatter when there is none). `None` when it already has
/// that context, for ColdPass vaults and for malformed frontmatter, which is
/// never rewritten implicitly.
pub fn with_context(source: &str, tag: &str) -> Option<String> {
    if crate::coldpass::is_coldpass_vault(source) {
        return None;
    }
    let metadata = frontmatter(source).ok()?;
    let newline = newline_for(source);
    let value = serialize_value(tag);
    match metadata {
        Some(metadata) => match metadata.fields.iter().find(|field| field.key == "contexto") {
            Some(field) if field.value.trim().trim_matches('"').eq_ignore_ascii_case(tag) => None,
            Some(field) => replace_range(source, field.value_start, field.value_end, &field.replacement(&value)).ok(),
            None => replace_range(source, metadata.close_start, metadata.close_start, &format!("contexto: {value}{newline}")).ok(),
        },
        None => Some(format!("---{newline}contexto: {value}{newline}---{newline}{source}")),
    }
}

/// The note with the top-level `key` set to `value`: the value is replaced,
/// or the key added (with a frontmatter when there is none). `None` when it
/// already has that value, for ColdPass vaults and for malformed frontmatter,
/// which is never rewritten implicitly.
pub fn with_property(source: &str, key: &str, value: &str) -> Option<String> {
    if crate::coldpass::is_coldpass_vault(source) {
        return None;
    }
    let metadata = frontmatter(source).ok()?;
    let newline = newline_for(source);
    let serialized = serialize_value(value);
    match metadata {
        Some(metadata) => match metadata.fields.iter().find(|field| field.key == key) {
            Some(field) if field.value.trim().trim_matches(['"', '\'']) == value => None,
            Some(field) => replace_range(source, field.value_start, field.value_end, &field.replacement(&serialized)).ok(),
            None => replace_range(source, metadata.close_start, metadata.close_start, &format!("{key}: {serialized}{newline}")).ok(),
        },
        None => Some(format!("---{newline}{key}: {serialized}{newline}---{newline}{source}")),
    }
}

/// The note with `key: value` (written as is, e.g. `true`) added when it
/// does not have the key yet; `None` when it has it, for ColdPass vaults
/// and for malformed frontmatter.
pub fn with_missing_property(source: &str, key: &str, value: &str) -> Option<String> {
    if crate::coldpass::is_coldpass_vault(source) {
        return None;
    }
    let metadata = frontmatter(source).ok()?;
    let newline = newline_for(source);
    match metadata {
        Some(metadata) if metadata.fields.iter().any(|field| field.key == key) => None,
        Some(metadata) => replace_range(source, metadata.close_start, metadata.close_start, &format!("{key}: {value}{newline}")).ok(),
        None => Some(format!("---{newline}{key}: {value}{newline}---{newline}{source}")),
    }
}

fn replace_range(
    source: &str,
    start: usize,
    end: usize,
    replacement: &str,
) -> Result<String, BackendError> {
    if start > end
        || end > source.len()
        || !source.is_char_boundary(start)
        || !source.is_char_boundary(end)
    {
        return Err(BackendError::invalid_input(
            "El rango Markdown no es válido.",
        ));
    }
    let mut result = source.to_string();
    result.replace_range(start..end, replacement);
    Ok(result)
}

fn frontmatter(source: &str) -> Result<Option<Frontmatter>, BackendError> {
    let lines = line_spans(source);
    if lines.first().is_none_or(|line| line.text != "---") {
        return Ok(None);
    }
    let close = lines
        .iter()
        .skip(1)
        .find(|line| line.text == "---" || line.text == "...")
        .ok_or_else(|| BackendError::invalid_input("El frontmatter no tiene cierre."))?;
    let mut fields: Vec<FrontmatterField> = Vec::new();
    let mut block_items: Vec<String> = Vec::new();
    for line in lines
        .iter()
        .skip(1)
        .take_while(|line| line.start < close.start)
    {
        if line.text.trim().is_empty() || line.text.trim_start().starts_with('#') {
            continue;
        }
        // A block value (`tags:` and then `  - a`): the line belongs to the
        // entry above, which must have had no value on its own line.
        let continues = line.text.starts_with([' ', '\t']) || line.text.starts_with("- ") || line.text == "-";
        if continues {
            let Some(field) = fields.last_mut().filter(|field| field.block) else {
                return Err(BackendError::invalid_input(
                    "El frontmatter contiene una entrada inválida.",
                ));
            };
            field.line.end = line.end;
            field.line.text_end = line.text_end;
            field.value_end = line.text_end;
            block_items.push(line.text.trim().to_string());
            field.value = block_value(&block_items);
            continue;
        }
        block_items.clear();
        let Some((key, value)) = line.text.split_once(':') else {
            return Err(BackendError::invalid_input(
                "El frontmatter contiene una entrada inválida.",
            ));
        };
        let key = valid_key(key)?;
        let value_start = line.start + line.text.find(':').unwrap_or(0) + 1;
        let value_start = value_start
            + source[value_start..]
                .bytes()
                .take_while(|byte| *byte == b' ' || *byte == b'\t')
                .count();
        let value = value.trim();
        // `key:` alone, or a folded/literal scalar (`>`, `|-`…), takes the
        // lines under it.
        let block = value.is_empty() || value.starts_with(['>', '|']);
        fields.push(FrontmatterField {
            key,
            line: line.clone(),
            value_start: if block { line.start + line.text.find(':').unwrap_or(0) + 1 } else { value_start },
            value_end: line.text_end,
            value: if block { String::new() } else { value.trim_matches('"').to_string() },
            block,
        });
    }
    Ok(Some(Frontmatter {
        close_start: close.start,
        fields,
    }))
}

/// The value of a block entry: `[a, b]` when its lines are `- item`, or
/// else its lines joined with spaces (a folded scalar).
fn block_value(items: &[String]) -> String {
    if items.iter().all(|item| item.starts_with('-')) {
        let values = items.iter().map(|item| item.trim_start_matches('-').trim().trim_matches(['"', '\'']).to_string()).collect::<Vec<_>>();
        return format!("[{}]", values.join(", "));
    }
    items.join(" ")
}

fn wikilinks(source: &str) -> Result<Vec<MarkupSpan>, BackendError> {
    let ranges = semantic_ranges(source, "[[", "]]", MarkdownAnchorKind::Wikilink)?;
    Ok(ranges
        .into_iter()
        .filter_map(|(start, end, value)| {
            let label = value
                .split('|')
                .next()
                .unwrap_or_default()
                .split('#')
                .next()
                .unwrap_or_default()
                .trim()
                .to_string();
            (!label.is_empty()).then_some((start, end, label))
        })
        .enumerate()
        .map(|(ordinal, (start, end, label))| MarkupSpan {
            start,
            end,
            label,
            ordinal,
        })
        .collect::<Vec<_>>())
}

fn templates(source: &str) -> Result<Vec<MarkupSpan>, BackendError> {
    let ranges = semantic_ranges(source, "{{", "}}", MarkdownAnchorKind::Template)?;
    Ok(ranges
        .into_iter()
        .filter_map(|(start, end, value)| {
            let label = value.trim().trim_start_matches('/').trim().to_string();
            (!label.is_empty()).then_some((start, end, label))
        })
        .enumerate()
        .map(|(ordinal, (start, end, label))| MarkupSpan {
            start,
            end,
            label,
            ordinal,
        })
        .collect())
}

fn semantic_ranges(
    source: &str,
    open: &str,
    close: &str,
    _kind: MarkdownAnchorKind,
) -> Result<Vec<(usize, usize, String)>, BackendError> {
    let mut ranges = Vec::new();
    let mut cursor: usize = 0;
    let mut in_fence: Option<(char, usize)> = None;
    for line in line_spans(source) {
        if let Some((character, length)) = fence_marker(&line.text) {
            match in_fence {
                Some((open_character, open_length))
                    if character == open_character && length >= open_length =>
                {
                    in_fence = None;
                }
                None => in_fence = Some((character, length)),
                _ => {}
            }
            continue;
        }
        if in_fence.is_some() {
            continue;
        }
        let mut position = line.start;
        while let Some(relative) = source[position..line.text_end].find(open) {
            let start = position + relative;
            let value_start = start + open.len();
            let Some(relative_end) = source[value_start..line.text_end].find(close) else {
                return Err(BackendError::invalid_input(
                    "Markdown con delimitador semántico sin cierre.",
                ));
            };
            let end = value_start + relative_end + close.len();
            ranges.push((
                start,
                end,
                source[value_start..end - close.len()].to_string(),
            ));
            position = end;
            cursor = cursor.saturating_add(1);
            if cursor > MAX_MARKDOWN_HUNKS {
                return Err(BackendError::invalid_input(
                    "El documento contiene demasiados elementos semánticos.",
                ));
            }
        }
    }
    Ok(ranges)
}

fn blocks(source: &str) -> Vec<BlockSpan> {
    let lines = line_spans(source);
    let mut result = Vec::new();
    let mut opening: Option<(LineSpan, char, usize, String)> = None;
    for line in lines {
        if let Some((open_line, character, length, language)) = &opening {
            if fence_marker(&line.text).is_some_and(|(close_character, close_length)| {
                close_character == *character && close_length >= *length
            }) {
                result.push(BlockSpan {
                    start: open_line.start,
                    end: line.end,
                    language: language.clone(),
                    ordinal: result.len(),
                });
                opening = None;
            }
        } else if let Some((character, length)) = fence_marker(&line.text) {
            let trimmed = line.text.trim_start();
            let language = trimmed[length..].trim().to_string();
            opening = Some((line, character, length, language));
        }
    }
    result
}

fn fact_parts(line: &LineSpan, source: &str) -> Option<(String, usize)> {
    let trimmed_start = line.text.len() - line.text.trim_start().len();
    let value = &line.text[trimmed_start..];
    let (key, _) = value.split_once("::")?;
    let key = key.trim();
    if key.is_empty() {
        return None;
    }
    let delimiter = line.start + trimmed_start + value.find("::")? + 2;
    let value_start = delimiter
        + source[delimiter..line.text_end]
            .bytes()
            .take_while(|byte| *byte == b' ' || *byte == b'\t')
            .count();
    Some((key.to_string(), value_start))
}

fn parse_tags(value: &str) -> Result<Vec<String>, BackendError> {
    let value = value.trim();
    let body = value
        .strip_prefix('[')
        .and_then(|body| body.strip_suffix(']'))
        .unwrap_or(value);
    body.split(',')
        .filter(|tag| !tag.trim().is_empty())
        .map(|tag| valid_tag(tag.trim().trim_matches(['\'', '"'])))
        .collect()
}

fn line_spans(source: &str) -> Vec<LineSpan> {
    let mut lines = Vec::new();
    let mut start = 0;
    for (index, character) in source.char_indices() {
        if character == '\n' {
            let end = index + 1;
            let text_end =
                index - usize::from(index > start && source.as_bytes()[index - 1] == b'\r');
            lines.push(LineSpan {
                start,
                end,
                text_end,
                text: source[start..text_end].to_string(),
            });
            start = end;
        }
    }
    if start < source.len() || source.is_empty() {
        lines.push(LineSpan {
            start,
            end: source.len(),
            text_end: source.len(),
            text: source[start..].to_string(),
        });
    }
    lines
}

fn fence_marker(line: &str) -> Option<(char, usize)> {
    let trimmed = line.trim_start_matches(' ');
    if line.len() - trimmed.len() > 3 {
        return None;
    }
    let character = trimmed.chars().next()?;
    if character != '`' && character != '~' {
        return None;
    }
    let length = trimmed
        .chars()
        .take_while(|value| *value == character)
        .count();
    (length >= 3).then_some((character, length))
}

fn newline_for(source: &str) -> &'static str {
    if source.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    }
}

fn serialize_value(value: &str) -> String {
    if value.contains('#') || value.contains(':') || value.contains('[') || value.contains(']') {
        format!("\"{}\"", value.replace('"', "\\\""))
    } else {
        value.to_string()
    }
}

fn template_text(name: &str, body: &str) -> String {
    format!("{{{{{name}}}}}\n{body}\n{{{{/{name}}}}}")
}

fn block_text(language: &str, content: &str) -> String {
    let mut fence_length = 3;
    for line in content.lines() {
        let run = line
            .chars()
            .take_while(|character| *character == '`')
            .count();
        fence_length = fence_length.max(run + 1);
    }
    let fence = "`".repeat(fence_length);
    format!("{fence}{language}\n{content}\n{fence}")
}

fn wikilink_text(target: &str, alias: Option<&str>) -> Result<String, BackendError> {
    if let Some(alias) = alias {
        valid_value(alias)?;
        Ok(format!("[[{target}|{alias}]]"))
    } else {
        Ok(format!("[[{target}]]"))
    }
}

fn valid_key(value: &str) -> Result<String, BackendError> {
    let value = value.trim();
    if value.is_empty()
        || value
            .chars()
            .any(|character| character.is_control() || character == ':')
    {
        return Err(BackendError::invalid_input(
            "La clave Markdown no es válida.",
        ));
    }
    Ok(value.to_string())
}

fn valid_fact_key(value: &str) -> Result<String, BackendError> {
    let value = valid_key(value)?;
    if value.contains('\n') {
        return Err(BackendError::invalid_input(
            "La clave del fact no es válida.",
        ));
    }
    Ok(value)
}

fn valid_name(value: &str) -> Result<String, BackendError> {
    let value = valid_key(value)?;
    if value.contains("{{") || value.contains("}}") {
        return Err(BackendError::invalid_input(
            "El nombre Markdown no es válido.",
        ));
    }
    Ok(value)
}

fn valid_value(value: &str) -> Result<(), BackendError> {
    if value
        .chars()
        .any(|character| character == '\0' || character == '\r')
    {
        return Err(BackendError::invalid_input(
            "El contenido Markdown no es válido.",
        ));
    }
    Ok(())
}

fn valid_tag(value: &str) -> Result<String, BackendError> {
    let value = value.trim().trim_start_matches('#');
    if value.is_empty()
        || value.chars().count() > MAX_MARKDOWN_TAG_CHARS
        || value
            .chars()
            .any(|character| character.is_whitespace() || character.is_control())
        || value.contains('/')
        || value.contains("..")
    {
        return Err(BackendError::invalid_input("El tag Markdown no es válido."));
    }
    Ok(value.to_string())
}

fn valid_wikilink_target(value: &str) -> Result<String, BackendError> {
    let value = value.trim();
    if value.is_empty()
        || value.chars().any(char::is_control)
        || value.starts_with('/')
        || value.starts_with('\\')
        || value.contains('\\')
        || value.contains("://")
        || value.split('/').any(|part| part == "." || part == "..")
    {
        return Err(BackendError::invalid_input(
            "El destino del wikilink no es válido.",
        ));
    }
    Ok(value.to_string())
}

fn document_id_from_locator(locator: &DocumentLocatorDto) -> String {
    locator.path().to_string()
}

fn field_ordinal(fields: &[FrontmatterField], key: &str) -> usize {
    fields
        .iter()
        .position(|field| field.key == key)
        .unwrap_or(0)
}

fn child_operation_id(parent: &str, index: usize, path: &str) -> String {
    format!("{parent}:{index}-{:016x}", stable_hash(path))
}

fn validate_operation_id(operation_id: &str) -> Result<(), BackendError> {
    if operation_id.trim().is_empty()
        || operation_id.chars().count() > 200
        || operation_id.chars().any(char::is_control)
    {
        return Err(BackendError::invalid_input("operationId no es válido."));
    }
    Ok(())
}

fn revision_conflict(operation_id: &str, expected: u64, current: u64) -> BackendError {
    let mut error = BackendError::new(
        BackendErrorCode::Conflict,
        format!("La revisión cambió: se esperaba {expected} y se encontró {current}."),
        true,
    );
    error.operation_id = Some(operation_id.to_string());
    error
}

fn scope_error(message: &'static str) -> BackendError {
    BackendError::new(BackendErrorCode::Forbidden, message, false)
}

fn stable_hash(value: &str) -> u64 {
    compute_document_revision(value)
}

fn line_number_at(source: &str, byte_offset: usize) -> usize {
    source[..byte_offset.min(source.len())]
        .bytes()
        .filter(|byte| *byte == b'\n')
        .count()
        + 1
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library_tools::{DocumentKind, InMemoryLibrary, SeedDocument};

    fn locator(path: &str) -> DocumentLocatorDto {
        DocumentLocatorDto::new("library-a", path, None, None).expect("locator")
    }

    fn request(path: &str, operation: MarkdownOperation) -> MarkdownEditRequest {
        MarkdownEditRequest {
            operation_id: "markdown-op".into(),
            locator: locator(path),
            expected_revision: None,
            operation,
        }
    }

    fn library() -> InMemoryLibrary {
        let library = InMemoryLibrary::new("library-a").expect("library");
        library
            .add_document(SeedDocument {
                document_id: "doc-a".into(),
                locator: locator("notes/a.md"),
                title: "A".into(),
                kind: DocumentKind::Markdown,
                content: "---\ntags: [one]\npriority: low\n---\n# A\n\nSee [[B]].\n\nstatus:: draft\n\n```rust\n[[not-a-link]]\n```\n".into(),
                modified_at: None,
            })
            .expect("document");
        library
            .add_document(SeedDocument {
                document_id: "doc-b".into(),
                locator: locator("notes/b.md"),
                title: "B".into(),
                kind: DocumentKind::Markdown,
                content: "# B\n".into(),
                modified_at: None,
            })
            .expect("document");
        library
    }

    #[test]
    fn replace_text_changes_the_only_occurrence() {
        let source = "# Meet\n\n- La extensión del horario de remesas de 0 a 3.\n- Otro punto.\n";
        let preview = preview_markdown_edit(
            source,
            &request(
                "notes/a.md",
                MarkdownOperation::ReplaceText {
                    find: "La extensión del horario de remesas de 0 a 3.".into(),
                    replace: "Restringir el horario de operatoria de 0 a 1, en corresponsalías y remesas.".into(),
                },
            ),
        )
        .expect("preview");
        assert_eq!(
            preview.new_content,
            "# Meet\n\n- Restringir el horario de operatoria de 0 a 1, en corresponsalías y remesas.\n- Otro punto.\n"
        );
        assert_eq!(preview.hunks.len(), 1);

        let replace = |find: &str| MarkdownOperation::ReplaceText { find: find.into(), replace: "x".into() };
        assert!(preview_markdown_edit(source, &request("notes/a.md", replace("no está"))).is_err());
        assert!(preview_markdown_edit(source, &request("notes/a.md", replace("- "))).is_err());
        assert!(preview_markdown_edit(source, &request("notes/a.md", replace("  "))).is_err());
    }

    #[test]
    fn replace_text_keeps_windows_line_ends() {
        let source = "uno\r\ndos\r\ntres\r\n";
        let preview = preview_markdown_edit(
            source,
            &request(
                "notes/a.md",
                MarkdownOperation::ReplaceText { find: "uno\ndos".into(), replace: "uno\nDOS".into() },
            ),
        )
        .expect("preview");
        assert_eq!(preview.new_content, "uno\r\nDOS\r\ntres\r\n");
    }

    #[test]
    fn anchors_are_stable_and_preview_does_not_mutate() {
        let library = library();
        let request = request(
            "notes/a.md",
            MarkdownOperation::SetFrontmatter {
                key: "priority".into(),
                value: "high".into(),
            },
        );
        let first = preview_markdown_edit_from_port(&library, &request).expect("preview");
        let second = preview_markdown_edit_from_port(&library, &request).expect("preview");
        assert_eq!(first.anchors, second.anchors);
        assert_eq!(first.hunks, second.hunks);
        assert_eq!(
            library
                .read_document(&locator("notes/a.md"))
                .unwrap()
                .content,
            first.old_content
        );
    }

    #[test]
    fn malformed_markdown_is_rejected_before_preview() {
        let result = preview_markdown_edit(
            "# title\n```rust\nmissing close",
            &request("notes/a.md", MarkdownOperation::AddTag { tag: "x".into() }),
        );
        assert_eq!(result.unwrap_err().code, BackendErrorCode::InvalidInput);
    }

    #[test]
    fn semantic_targets_reject_traversal() {
        let result = preview_markdown_edit(
            "# title\n",
            &request(
                "notes/a.md",
                MarkdownOperation::AddWikilink {
                    target: "../secret".into(),
                    alias: None,
                },
            ),
        );
        assert!(result.is_err());
        let tag = preview_markdown_edit(
            "# title\n",
            &request(
                "notes/a.md",
                MarkdownOperation::AddTag {
                    tag: "../secret".into(),
                },
            ),
        );
        assert!(tag.is_err());
    }

    #[test]
    fn fenced_semantics_are_not_treated_as_document_markup() {
        let preview = preview_markdown_edit(
            "```md\n[[code-only]]\n```\n",
            &request(
                "notes/a.md",
                MarkdownOperation::AddWikilink {
                    target: "real-note".into(),
                    alias: None,
                },
            ),
        )
        .expect("preview");
        assert!(preview
            .anchors
            .iter()
            .all(|anchor| anchor.label != "code-only"));
    }

    #[test]
    fn a_missing_property_is_added_and_an_existing_one_kept() {
        assert_eq!(
            with_missing_property("---\ncontexto: \"#Publico\"\n---\nTexto\n", "publicado", "true").as_deref(),
            Some("---\ncontexto: \"#Publico\"\npublicado: true\n---\nTexto\n")
        );
        assert_eq!(with_missing_property("---\npublicado: false\n---\n", "publicado", "true"), None);
        assert_eq!(with_missing_property("Sin propiedades", "publicado", "true").as_deref(), Some("---\npublicado: true\n---\nSin propiedades"));
    }

    #[test]
    fn a_property_is_replaced_or_added() {
        assert_eq!(
            with_property("---\npublicado: false\ncreatedAt: 1\n---\nCuerpo\n", "publicado", "true").as_deref(),
            Some("---\npublicado: true\ncreatedAt: 1\n---\nCuerpo\n")
        );
        assert_eq!(
            with_property("---\ncreatedAt: 1\n---\nCuerpo\n", "nextPage", "[[Curso/dos.md]]").as_deref(),
            Some("---\ncreatedAt: 1\nnextPage: \"[[Curso/dos.md]]\"\n---\nCuerpo\n")
        );
        assert_eq!(with_property("---\nnextPage: \"[[a.md]]\"\n---\n", "nextPage", "[[a.md]]"), None);
        assert_eq!(with_property("Sin propiedades", "publicado", "false").as_deref(), Some("---\npublicado: false\n---\nSin propiedades"));
        assert_eq!(with_property("---\npublicado: true\n", "publicado", "false"), None);
    }

    #[test]
    fn a_note_takes_the_context_of_its_folder() {
        assert_eq!(
            with_context("---\ncreatedAt: 1\ncontexto: \"#Personal\"\n---\nCuerpo\n", "#Laboral").as_deref(),
            Some("---\ncreatedAt: 1\ncontexto: \"#Laboral\"\n---\nCuerpo\n")
        );
        assert_eq!(
            with_context("---\r\ncreatedAt: 1\r\n---\r\nHola", "#Laboral").as_deref(),
            Some("---\r\ncreatedAt: 1\r\ncontexto: \"#Laboral\"\r\n---\r\nHola")
        );
        assert_eq!(
            with_context("# Sin propiedades\n", "#Laboral").as_deref(),
            Some("---\ncontexto: \"#Laboral\"\n---\n# Sin propiedades\n")
        );
        assert_eq!(with_context("---\ncontexto: \"#laboral\"\n---\n", "#Laboral"), None);
        assert_eq!(with_context("<!-- NOTIA_COLDPASS_OWNER_V1 -->\nnonce: a\n", "#Laboral"), None);
    }

    #[test]
    fn markdown_defaults_fill_only_missing_properties() {
        let source = "---\ncontexto: \"#Laboral\"\n---\nCuerpo\n";
        assert_eq!(ensure_markdown_defaults("<!-- NOTIA_COLDPASS_OWNER_V1 -->\nnonce: a\n", 1), None);
        assert_eq!(without_frontmatter("---\ncreatedAt: 1\n---\n<!-- x -->\n"), "<!-- x -->\n");
        assert_eq!(without_frontmatter("---\r\na: 1\r\n---\r\nCuerpo"), "Cuerpo");
        assert_eq!(without_frontmatter("Sin frontmatter"), "Sin frontmatter");
        assert_eq!(without_frontmatter("---\nsin cierre\n"), "---\nsin cierre\n");
        let updated = ensure_markdown_defaults(source, 42).expect("defaults");
        assert_eq!(
            updated,
            "---\ncontexto: \"#Laboral\"\ncreatedAt: 42\nnextPage: N/A\npreviousPage: N/A\n---\nCuerpo\n"
        );
        assert_eq!(ensure_markdown_defaults(&updated, 7), None);
    }

    #[test]
    fn markdown_defaults_create_frontmatter_and_skip_empty_or_malformed_documents() {
        assert_eq!(
            ensure_markdown_defaults("Hola\r\n", 1).expect("created"),
            "---\r\ncreatedAt: 1\r\nnextPage: N/A\r\npreviousPage: N/A\r\ncontexto: \"#Personal\"\r\n---\r\nHola\r\n"
        );
        assert_eq!(ensure_markdown_defaults("", 1), None);
        assert_eq!(ensure_markdown_defaults("---\nsin cierre\n", 1), None);
    }

    #[test]
    fn page_mode_is_a_note_property_and_off_by_default() {
        assert!(!note_page_mode("# Nota
"));
        assert!(!note_page_mode("---
contexto: \"#Personal\"
---
Hola
"));
        assert!(note_page_mode("---
tags:
  - a
pageMode: true
---
Hola
"));
        assert!(note_page_mode("---
pageMode: \"True\"
---
"));
        assert!(!note_page_mode("---
pageMode: false
---
"));
        assert!(!note_page_mode("---
vars:
  pageMode: true
---
"));
        assert!(!note_page_mode("---
pageMode: true
"));
    }

    #[test]
    fn page_mode_is_written_and_removed_without_touching_the_rest() {
        let note = "---
tags:
  - a
contexto: \"#Personal\"
---
Hola
";
        let paged = set_note_page_mode(note, true).expect("on");
        assert_eq!(paged, "---
tags:
  - a
contexto: \"#Personal\"
pageMode: true
---
Hola
");
        assert!(note_page_mode(&paged));
        assert_eq!(set_note_page_mode(&paged, true).expect("again"), paged);
        assert_eq!(set_note_page_mode(&paged, false).expect("off"), note);
        assert_eq!(
            set_note_page_mode("---
pageMode: false
---
", true).expect("flip"),
            "---
pageMode: true
---
"
        );
        assert_eq!(set_note_page_mode("Hola
", true).expect("new"), "---
pageMode: true
---
Hola
");
        assert_eq!(set_note_page_mode("Hola
", false).expect("same"), "Hola
");
        assert!(set_note_page_mode("---
sin cierre
", true).is_err());
    }

    #[test]
    fn adding_a_tag_creates_list_frontmatter_without_mutation() {
        let preview = preview_markdown_edit(
            "# title\n",
            &request(
                "notes/a.md",
                MarkdownOperation::AddTag { tag: "work".into() },
            ),
        )
        .expect("preview");
        assert!(preview.new_content.starts_with("---\ntags: [work]"));
        assert_eq!(preview.old_content, "# title\n");
    }

    #[test]
    fn tables_and_sections_can_be_replaced() {
        let source = "# Doc\n\n## 18. Pagos\n\n| Paso | Detalle |\n|------|---------|\n| 1    | uno<br />dos   |\n\n### 18.1 Nota\n\ntexto\n\n## 19. Cierre\n\nfin\n";
        // Copied with other padding and `<br>`: it still matches, once.
        let loose = preview_markdown_edit(source, &request("notes/a.md", MarkdownOperation::ReplaceText { find: "| 1 | uno<br>dos |".into(), replace: "| 1 | tres |".into() })).expect("loose");
        assert!(loose.new_content.contains("|------|---------|\n| 1 | tres |\n\n### 18.1"), "{}", loose.new_content);
        let section = preview_markdown_edit(source, &request("notes/a.md", MarkdownOperation::ReplaceSection { heading: "## 18. pagos".into(), content: "| A | B |\n|---|---|\n| 1 | 2 |".into() })).expect("section");
        assert_eq!(section.new_content, "# Doc\n\n## 18. Pagos\n\n| A | B |\n|---|---|\n| 1 | 2 |\n\n## 19. Cierre\n\nfin\n");
        let last = preview_markdown_edit(source, &request("notes/a.md", MarkdownOperation::ReplaceSection { heading: "19. Cierre".into(), content: "nuevo".into() })).expect("last");
        assert!(last.new_content.ends_with("## 19. Cierre\n\nnuevo\n"));
        let missing = preview_markdown_edit(source, &request("notes/a.md", MarkdownOperation::ReplaceSection { heading: "20".into(), content: "x".into() })).expect_err("missing");
        assert!(missing.message.contains("«18. Pagos»"), "{}", missing.message);
    }

    #[test]
    fn a_block_list_in_the_frontmatter_does_not_block_editing() {
        let source = "---\ntitle: Nota\ntags:\n  - uno\n  - dos\nresumen: >\n  linea larga\n---\n# A\n\nfrase vieja\n";
        assert!(validate_markdown_format(source).is_ok());
        let tag = preview_markdown_edit(source, &request("notes/a.md", MarkdownOperation::AddTag { tag: "tres".into() })).expect("tag");
        assert!(tag.new_content.starts_with("---\ntitle: Nota\ntags: [dos, tres, uno]\nresumen: >\n  linea larga\n---\n"), "{}", tag.new_content);
        let set = preview_markdown_edit(source, &request("notes/a.md", MarkdownOperation::SetFrontmatter { key: "tags".into(), value: "x".into() })).expect("set");
        assert!(set.new_content.starts_with("---\ntitle: Nota\ntags: x\nresumen:"), "{}", set.new_content);
        let removed = preview_markdown_edit(source, &request("notes/a.md", MarkdownOperation::RemoveFrontmatter { key: "tags".into() })).expect("remove");
        assert!(removed.new_content.starts_with("---\ntitle: Nota\nresumen:"), "{}", removed.new_content);
        assert_eq!(with_context(source, "#System").as_deref().map(|text| text.contains("contexto: ")), Some(true));
        // A list line with no key above it is still invalid.
        assert!(validate_markdown_format("---\n  - suelto\n---\n").is_err());
    }

    #[test]
    fn materializing_a_preview_is_bounded_to_selected_hunks() {
        let preview = preview_markdown_edit(
            "# title\n",
            &request(
                "notes/a.md",
                MarkdownOperation::AddTag { tag: "work".into() },
            ),
        )
        .expect("preview");
        let selected = materialize_markdown_preview(
            &preview,
            &[preview.hunks[0].id.clone()],
        )
        .expect("materialized")
        .expect("selected hunk");
        assert_eq!(selected, preview.new_content);
        // Without an explicit selection every hunk of the preview applies.
        assert_eq!(
            materialize_markdown_preview(&preview, &[]).expect("empty selection"),
            Some(preview.new_content.clone())
        );
        assert!(materialize_markdown_preview(&preview, &["desconocido".to_string()]).is_err());
    }

    #[test]
    fn stale_revision_and_selected_hunk_are_safe() {
        let library = library();
        let mut request = request(
            "notes/a.md",
            MarkdownOperation::SetFact {
                key: "status".into(),
                value: "ready".into(),
            },
        );
        let preview = preview_markdown_edit_from_port(&library, &request).expect("preview");
        library
            .write_atomic(&AtomicWriteRequest {
                operation_id: "other".into(),
                locator: locator("notes/a.md"),
                content: "# changed\n".into(),
                expected_revision: preview.expected_revision,
            })
            .expect("other write");
        let error = apply_markdown_preview(&library, &preview, &[]).expect_err("stale");
        assert_eq!(error.code, BackendErrorCode::Conflict);
        request.expected_revision = Some(preview.expected_revision);
        assert!(preview_markdown_edit_from_port(&library, &request).is_err());
    }

    #[test]
    fn multi_document_preview_and_apply_are_isolated() {
        let library = library();
        let preview = preview_multi_document_markdown_edit(
            &library,
            &MultiDocumentMarkdownEditRequest {
                operation_id: "multi".into(),
                edits: vec![
                    MarkdownDocumentEdit {
                        locator: locator("notes/a.md"),
                        operation: MarkdownOperation::AddTag { tag: "two".into() },
                    },
                    MarkdownDocumentEdit {
                        locator: locator("notes/b.md"),
                        operation: MarkdownOperation::SetFrontmatter {
                            key: "title".into(),
                            value: "B".into(),
                        },
                    },
                ],
            },
        )
        .expect("multi preview");
        assert_eq!(preview.previews.len(), 2);
        assert_eq!(
            library
                .read_document(&locator("notes/b.md"))
                .unwrap()
                .content,
            "# B\n"
        );
        let result = apply_multi_document_markdown_preview(&library, &preview, &[]).expect("apply");
        assert!(result.changed);
        assert!(library
            .read_document(&locator("notes/a.md"))
            .unwrap()
            .content
            .contains("two"));
        assert!(library
            .read_document(&locator("notes/b.md"))
            .unwrap()
            .content
            .starts_with("---"));
    }

    #[test]
    fn multi_document_edits_of_the_same_document_run_in_order() {
        let library = library();
        let set = |path: &str, key: &str, value: &str| MarkdownDocumentEdit {
            locator: locator(path),
            operation: MarkdownOperation::SetFrontmatter { key: key.into(), value: value.into() },
        };
        let preview = preview_multi_document_markdown_edit(
            &library,
            &MultiDocumentMarkdownEditRequest {
                operation_id: "multi".into(),
                edits: vec![
                    set("notes/a.md", "nextPage", "[[notes/b.md]]"),
                    set("notes/b.md", "previousPage", "[[notes/a.md]]"),
                    set("notes/a.md", "previousPage", "N/A"),
                    set("notes/a.md", "priority", "high"),
                ],
            },
        )
        .expect("multi preview");
        assert_eq!(preview.previews.len(), 2);
        assert_eq!(preview.previews[0].hunks.len(), 1);
        let result = apply_multi_document_markdown_preview(&library, &preview, &[]).expect("apply");
        assert!(result.changed);
        let a = library.read_document(&locator("notes/a.md")).unwrap().content;
        assert!(a.starts_with("---\ntags: [one]\npriority: high\nnextPage: "), "{a}");
        assert!(a.contains("previousPage: N/A\n---\n# A\n"), "{a}");
        assert!(library.read_document(&locator("notes/b.md")).unwrap().content.contains("previousPage: "));

        let too_many = (0..=MAX_MULTI_DOCUMENT_DOCUMENTS)
            .map(|index| set(&format!("notes/{index}.md"), "nextPage", "x"))
            .collect::<Vec<_>>();
        let error = preview_multi_document_markdown_edit(
            &library,
            &MultiDocumentMarkdownEditRequest { operation_id: "multi".into(), edits: too_many },
        )
        .expect_err("too many documents");
        assert!(error.message.contains("tandas"), "{}", error.message);
    }

    #[test]
    fn a_batch_with_missing_documents_names_them_all_and_writes_nothing() {
        let library = library();
        let set = |path: &str| MarkdownDocumentEdit {
            locator: locator(path),
            operation: MarkdownOperation::SetFrontmatter { key: "nextPage".into(), value: "N/A".into() },
        };
        let before = library.read_document(&locator("notes/a.md")).unwrap().content;
        let error = preview_multi_document_markdown_edit(
            &library,
            &MultiDocumentMarkdownEditRequest {
                operation_id: "multi".into(),
                edits: vec![set("notes/a.md"), set("notes/falta.md"), set("notes/b.md"), set("notes/otra.md")],
            },
        )
        .expect_err("missing documents");
        assert_eq!(error.code, BackendErrorCode::NotFound);
        assert!(error.message.starts_with("No se aplicó ningún cambio: 2 de 4 documentos"), "{}", error.message);
        assert!(error.message.contains("- notes/falta.md: ") && error.message.contains("- notes/otra.md: "), "{}", error.message);
        assert!(error.message.contains("los otros 2 documentos están bien"), "{}", error.message);
        assert_eq!(library.read_document(&locator("notes/a.md")).unwrap().content, before);
    }

    #[test]
    fn frontmatter_changes_say_what_a_batch_set() {
        let changes = frontmatter_changes(
            "---\nnextPage: \"[[a.md]]\"\ntitle: X\nold: 1\n---\n# X\n",
            "---\nnextPage: \"[[b.md]]\"\ntitle: X\npreviousPage: N/A\n---\n# X\n",
        );
        assert_eq!(changes.get("nextPage"), Some(&Some("[[b.md]]".to_string())));
        assert_eq!(changes.get("previousPage"), Some(&Some("N/A".to_string())));
        assert_eq!(changes.get("old"), Some(&None));
        assert!(!changes.contains_key("title"));
    }

    #[test]
    fn changed_span_keeps_the_common_prefix_and_suffix_on_char_boundaries() {
        assert_eq!(changed_span("año: 1\n", "año: 22\n"), (6, 7, 8));
        assert_eq!(changed_span("igual", "igual"), (5, 5, 5));
        assert_eq!(changed_span("", "nuevo"), (0, 0, 5));
    }
}
