//! The SVG blocks of a note: a fenced block whose language is `svg` (a
//! static picture) or `svg-animated` (a picture animated with SMIL). A
//! static block is an image (`<img>` with a `data:` address). An animated
//! one is drawn inside the page (in a shadow root), so its controls can
//! pause it, play it once or in a loop: that is why every block keeps only
//! drawing, text and SMIL, without scripts, event handlers or addresses
//! outside the SVG. These rules check the SVG, clean it, complete the
//! namespaces an image needs, measure one pass of its animations and, in
//! a static block, take out the SMIL elements so the picture stays still.

use base64::Engine;
use quick_xml::events::{BytesStart, Event};
use quick_xml::{Reader, Writer};
use serde::{Deserialize, Serialize};

/// Language of the fenced block of a static SVG.
pub const STATIC_LANGUAGE: &str = "svg";
/// Language of the fenced block of an SVG animated with SMIL.
pub const ANIMATED_LANGUAGE: &str = "svg-animated";
/// Largest SVG a block shows.
pub const MAX_SVG_BYTES: usize = 512 * 1024;
/// Longest text of an image's description.
const MAX_ALT_CHARS: usize = 200;
const SVG_NAMESPACE: &str = "http://www.w3.org/2000/svg";
const XLINK_NAMESPACE: &str = "http://www.w3.org/1999/xlink";
/// The SMIL animation elements of SVG.
const SMIL_ELEMENTS: [&str; 6] = ["animate", "animateTransform", "animateMotion", "animateColor", "set", "discard"];
/// The entities XML knows without a DOCTYPE.
const PREDEFINED_ENTITIES: [(&str, &str); 5] = [("lt", "<"), ("gt", ">"), ("amp", "&"), ("quot", "\""), ("apos", "'")];

/// Which SVG block.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SvgKind {
    Static,
    Animated,
}

/// The SVG block of a fence's language, if it is one.
pub fn svg_kind(language: &str) -> Option<SvgKind> {
    let language = language.trim();
    if language.eq_ignore_ascii_case(STATIC_LANGUAGE) {
        Some(SvgKind::Static)
    } else if language.eq_ignore_ascii_case(ANIMATED_LANGUAGE) {
        Some(SvgKind::Animated)
    } else {
        None
    }
}

/// An SVG ready to show as an image.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreparedSvg {
    /// `data:image/svg+xml;base64,…`
    pub src: String,
    /// Its `<title>`, or what it is.
    pub alt: String,
    pub animated: bool,
    /// SMIL elements it had (a static block takes them out).
    pub animations: usize,
    /// Without `width` it takes the width of the page.
    pub fluid: bool,
    /// One pass of an animated block, in milliseconds: until its last
    /// animation ends its first run. `None` when it cannot be known.
    pub duration_ms: Option<u64>,
    /// Whether an animation of the block repeats forever: the block starts
    /// with «Bucle» on.
    pub loops: bool,
}

/// What the editor asks for a block.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SvgPreparePayload {
    pub source: String,
    pub kind: SvgKind,
}

fn local_name(start: &BytesStart<'_>) -> String {
    String::from_utf8_lossy(start.local_name().as_ref()).into_owned()
}

fn is_smil(name: &str) -> bool {
    SMIL_ELEMENTS.iter().any(|element| element.eq_ignore_ascii_case(name))
}

fn invalid(reader: &Reader<&[u8]>) -> String {
    format!("El SVG no es XML válido (cerca del carácter {}).", reader.error_position())
}

// ---------------------------------------------------------------------------
// What a block keeps
// ---------------------------------------------------------------------------

/// The elements a block keeps: drawing, text, paint servers, filters and
/// SMIL. Anything else (`<script>`, `<foreignObject>`, editors' metadata…)
/// goes with what it holds.
const DRAWING_ELEMENTS: &[&str] = &[
    "g", "defs", "symbol", "use", "title", "desc", "switch", "path", "rect", "circle", "ellipse", "line", "polyline", "polygon", "text", "tspan",
    "textPath", "image", "marker", "pattern", "clipPath", "mask", "linearGradient", "radialGradient", "stop", "filter", "style", "view", "mpath",
    "feBlend", "feColorMatrix", "feComponentTransfer", "feComposite", "feConvolveMatrix", "feDiffuseLighting", "feDisplacementMap",
    "feDistantLight", "feDropShadow", "feFlood", "feFuncA", "feFuncB", "feFuncG", "feFuncR", "feGaussianBlur", "feImage", "feMerge",
    "feMergeNode", "feMorphology", "feOffset", "fePointLight", "feSpecularLighting", "feSpotLight", "feTile", "feTurbulence",
];
/// Pictures an `<image>` may hold: only inside the SVG, as `data:`.
const DATA_IMAGES: [&str; 5] = ["data:image/png", "data:image/jpeg", "data:image/jpg", "data:image/gif", "data:image/webp"];

/// What happens to an element.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Keep {
    Write,
    /// A link: its content stays, without the link.
    Unwrap,
    /// It goes with what it holds.
    Drop,
}

fn element_keep(name: &str, kind: SvgKind) -> Keep {
    if is_smil(name) {
        return if kind == SvgKind::Static { Keep::Drop } else { Keep::Write };
    }
    if name == "a" {
        return Keep::Unwrap;
    }
    if DRAWING_ELEMENTS.contains(&name) { Keep::Write } else { Keep::Drop }
}

/// The value without spaces or control characters, in lower case, as a
/// browser reads a scheme.
fn compact(value: &str) -> String {
    value.chars().filter(|character| !character.is_whitespace() && !character.is_control()).flat_map(char::to_lowercase).collect()
}

/// Whether a `url(` of `css` points outside the SVG (only `url(#…)` stays).
fn has_outside_url(css: &str) -> bool {
    let compacted = compact(css);
    compacted.match_indices("url(").any(|(index, found)| {
        let rest = compacted[index + found.len()..].trim_start_matches(['"', '\'']);
        !rest.starts_with('#')
    })
}

/// CSS a block keeps: nothing that loads from outside, runs code or
/// escapes the picture.
fn is_safe_css(css: &str) -> bool {
    let compacted = compact(css);
    let refused = ["\\", "@import", "javascript:", "expression(", "-moz-binding", ":host", "image-set(", "image("];
    !refused.iter().any(|piece| compacted.contains(piece)) && !has_outside_url(css)
}

fn is_data_image(value: &str) -> bool {
    let compacted = compact(value);
    DATA_IMAGES.iter().any(|prefix| compacted.starts_with(prefix))
}

/// Whether the attribute `key` of the element `element` stays: no event
/// handlers, references only inside the SVG (or `data:` pictures) and no
/// code or outside addresses in values.
fn is_kept_attribute(element: &str, key: &str, value: &str) -> bool {
    let key = key.to_ascii_lowercase();
    let local = key.rsplit(':').next().unwrap_or(&key);
    if local.starts_with("on") || key == "xml:base" {
        return false;
    }
    if local == "href" || local == "src" {
        return value.trim_start().starts_with('#') || (element == "image" && is_data_image(value));
    }
    if local == "style" {
        return is_safe_css(value);
    }
    let compacted = compact(value);
    !["javascript:", "vbscript:", "data:text"].iter().any(|scheme| compacted.contains(scheme)) && !has_outside_url(value)
}

/// The element with the attributes it keeps, and their decoded values.
fn kept_start(start: &BytesStart<'_>, element: &str) -> Result<(BytesStart<'static>, Vec<(String, String)>), String> {
    let mut kept = BytesStart::new(String::from_utf8_lossy(start.name().as_ref()).into_owned());
    let mut values = Vec::new();
    for attribute in start.attributes().with_checks(true) {
        let attribute = attribute.map_err(|_| format!("El SVG tiene un atributo mal escrito en <{element}>."))?;
        let key = String::from_utf8_lossy(attribute.key.as_ref()).into_owned();
        // A value with an entity XML does not know is left out.
        let Ok(value) = attribute.unescape_value().map(|value| value.into_owned()) else { continue };
        if is_kept_attribute(element, &key, &value) {
            kept.push_attribute(attribute.clone());
            values.push((key, value));
        }
    }
    Ok((kept, values))
}

fn value_of<'a>(values: &'a [(String, String)], key: &str) -> Option<&'a str> {
    values.iter().find(|(name, _)| name.eq_ignore_ascii_case(key)).map(|(_, value)| value.as_str())
}

/// Whether an animation may stay: it does not change a link or a handler.
fn is_safe_animation(values: &[(String, String)]) -> bool {
    let target = value_of(values, "attributeName").unwrap_or_default().trim().to_ascii_lowercase();
    let local = target.rsplit(':').next().unwrap_or(&target);
    !(local == "href" || local == "src" || local.starts_with("on") || local == "style")
}

// ---------------------------------------------------------------------------
// How long the animation lasts
// ---------------------------------------------------------------------------

/// A SMIL clock value in milliseconds: `2s`, `500ms`, `1.5min`, `1h`,
/// `0:01.5`, `00:00:02` or seconds.
fn clock_ms(value: &str) -> Option<f64> {
    let value = value.trim();
    let number = |text: &str| text.trim().parse::<f64>().ok().filter(|number| number.is_finite());
    let milliseconds = if let Some(text) = value.strip_suffix("ms") {
        number(text)?
    } else if let Some(text) = value.strip_suffix("min") {
        number(text)? * 60_000.0
    } else if let Some(text) = value.strip_suffix('h') {
        number(text)? * 3_600_000.0
    } else if let Some(text) = value.strip_suffix('s') {
        number(text)? * 1_000.0
    } else if value.contains(':') {
        let parts: Vec<f64> = value.split(':').map(number).collect::<Option<_>>()?;
        match parts.as_slice() {
            [minutes, seconds] => (minutes * 60.0 + seconds) * 1_000.0,
            [hours, minutes, seconds] => (hours * 3_600.0 + minutes * 60.0 + seconds) * 1_000.0,
            _ => return None,
        }
    } else {
        number(value)? * 1_000.0
    };
    Some(milliseconds)
}

/// One pass of the animations: until the last one ends its first run (or
/// all its runs, when it repeats a number of times), and whether any of
/// them repeats forever.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
struct Timing {
    pass_ms: f64,
    loops: bool,
}

impl Timing {
    /// Adds an animation. A `begin` that waits for an event counts as 0.
    fn add(&mut self, values: &[(String, String)]) {
        let begin = value_of(values, "begin").and_then(|begin| begin.split(';').next()).and_then(clock_ms).unwrap_or(0.0).max(0.0);
        let duration = value_of(values, "dur").and_then(clock_ms).filter(|duration| *duration > 0.0);
        let count = value_of(values, "repeatCount").map(str::trim);
        let repeat_duration = value_of(values, "repeatDur").map(str::trim);
        self.loops |= count == Some("indefinite") || repeat_duration == Some("indefinite");
        let count = count.and_then(|count| count.parse::<f64>().ok()).filter(|count| count.is_finite() && *count > 0.0);
        let repeat_duration = repeat_duration.and_then(clock_ms).filter(|duration| *duration > 0.0);
        let active = match (duration, count, repeat_duration) {
            (Some(duration), Some(count), Some(limit)) => (duration * count).min(limit),
            (Some(duration), Some(count), None) => duration * count,
            (_, None, Some(limit)) => limit,
            (Some(duration), None, None) => duration,
            (None, _, limit) => limit.unwrap_or(0.0),
        };
        self.pass_ms = self.pass_ms.max(begin + active);
    }
}

// ---------------------------------------------------------------------------
// The block
// ---------------------------------------------------------------------------

/// The root `<svg>` with what it keeps and the namespaces an image needs
/// to be drawn, and whether it has a width.
fn root_start(start: &BytesStart<'_>, source: &str) -> Result<(BytesStart<'static>, bool), String> {
    let (mut root, values) = kept_start(start, "svg")?;
    let has = |key: &str| values.iter().any(|(name, _)| name == key);
    let has_width = has("width");
    if !has("xmlns") {
        root.push_attribute(("xmlns", SVG_NAMESPACE));
    }
    if !has("xmlns:xlink") && source.contains("xlink:") {
        root.push_attribute(("xmlns:xlink", XLINK_NAMESPACE));
    }
    Ok((root, has_width))
}

/// The first element, which has to be `<svg>`.
fn checked_root(start: &BytesStart<'_>, source: &str) -> Result<(BytesStart<'static>, bool), String> {
    if local_name(start) != "svg" {
        return Err("El bloque tiene que empezar con <svg>.".to_string());
    }
    root_start(start, source)
}

/// What a block keeps of an element: `None` when it goes (with what it
/// holds, unless it is a link), counting the SMIL ones and their timing.
fn kept_element(start: &BytesStart<'_>, kind: SvgKind, animations: &mut usize, timing: &mut Timing) -> Result<(Keep, Option<BytesStart<'static>>), String> {
    let name = local_name(start);
    let smil = is_smil(&name);
    if smil {
        *animations += 1;
    }
    let keep = element_keep(&name, kind);
    if keep != Keep::Write {
        return Ok((keep, None));
    }
    let (kept, values) = kept_start(start, &name)?;
    if smil {
        if !is_safe_animation(&values) {
            return Ok((Keep::Drop, None));
        }
        timing.add(&values);
    }
    Ok((Keep::Write, Some(kept)))
}

/// Checks `source` and gets it ready to show: one `<svg>` with only
/// drawing, text and SMIL, no scripts, event handlers or addresses outside
/// the SVG. A static block loses its SMIL elements. The error says what to
/// fix.
pub fn prepare_svg(source: &str, kind: SvgKind) -> Result<PreparedSvg, String> {
    let source = source.trim();
    if source.is_empty() {
        return Err("El bloque SVG está vacío: escribí un <svg>…</svg>.".to_string());
    }
    if source.len() > MAX_SVG_BYTES {
        return Err("El SVG supera el límite de 512 KB.".to_string());
    }
    let mut reader = Reader::from_str(source);
    let mut writer = Writer::new(Vec::with_capacity(source.len() + 64));
    // For each open element: whether it was written.
    let mut open: Vec<bool> = Vec::new();
    let mut root_seen = false;
    let mut root_closed = false;
    let mut fluid = false;
    let mut skipping = 0usize;
    let mut animations = 0usize;
    let mut timing = Timing::default();
    let mut title: Option<String> = None;
    let mut in_title = false;
    let mut in_style = false;
    loop {
        let event = reader.read_event().map_err(|_| invalid(&reader))?;
        let start_like = matches!(event, Event::Start(_) | Event::Empty(_));
        if start_like && root_closed {
            return Err("Hay contenido después de </svg>: el bloque tiene un solo <svg>.".to_string());
        }
        match event {
            Event::Eof => break,
            Event::DocType(_) => return Err("El SVG no puede tener <!DOCTYPE>.".to_string()),
            Event::Start(start) if !root_seen => {
                let (root, has_width) = checked_root(&start, source)?;
                (root_seen, fluid) = (true, !has_width);
                open.push(true);
                writer.write_event(Event::Start(root)).map_err(|_| invalid(&reader))?;
            }
            // An empty `<svg/>` is the whole picture.
            Event::Empty(start) if !root_seen => {
                let (root, has_width) = checked_root(&start, source)?;
                (root_seen, fluid, root_closed) = (true, !has_width, true);
                writer.write_event(Event::Empty(root)).map_err(|_| invalid(&reader))?;
            }
            Event::Start(start) => {
                if skipping > 0 {
                    skipping += 1;
                    continue;
                }
                match kept_element(&start, kind, &mut animations, &mut timing)? {
                    (Keep::Write, Some(kept)) => {
                        let name = local_name(&start);
                        in_title = title.is_none() && name == "title";
                        if in_title {
                            title = Some(String::new());
                        }
                        in_style = name == "style";
                        open.push(true);
                        writer.write_event(Event::Start(kept)).map_err(|_| invalid(&reader))?;
                    }
                    (Keep::Unwrap, _) => open.push(false),
                    _ => skipping = 1,
                }
            }
            Event::Empty(start) => {
                if skipping > 0 {
                    continue;
                }
                if let (Keep::Write, Some(kept)) = kept_element(&start, kind, &mut animations, &mut timing)? {
                    writer.write_event(Event::Empty(kept)).map_err(|_| invalid(&reader))?;
                }
            }
            Event::End(end) => {
                if skipping > 0 {
                    skipping -= 1;
                    continue;
                }
                (in_title, in_style) = (false, false);
                let written = open.pop().unwrap_or(true);
                if open.is_empty() {
                    root_closed = true;
                }
                if written {
                    writer.write_event(Event::End(end)).map_err(|_| invalid(&reader))?;
                }
            }
            Event::GeneralRef(reference) => {
                if skipping > 0 {
                    continue;
                }
                let name = String::from_utf8_lossy(&reference).into_owned();
                let character = if reference.is_char_ref() {
                    reference.resolve_char_ref().ok().flatten().map(String::from)
                } else {
                    PREDEFINED_ENTITIES.iter().find(|(entity, _)| *entity == name).map(|(_, text)| text.to_string())
                };
                let Some(character) = character else {
                    return Err(format!("El SVG usa «&{name};», que no existe en SVG: escribí el carácter o su código («&#…;»)."));
                };
                if in_title {
                    if let Some(title) = title.as_mut() {
                        title.push_str(&character);
                    }
                }
                if !in_style {
                    writer.write_event(Event::GeneralRef(reference)).map_err(|_| invalid(&reader))?;
                }
            }
            Event::Text(text) => {
                if skipping > 0 {
                    continue;
                }
                if !root_seen && !text.iter().all(u8::is_ascii_whitespace) {
                    return Err("El bloque tiene que empezar con <svg>.".to_string());
                }
                if in_title {
                    if let Some(title) = title.as_mut() {
                        title.push_str(&String::from_utf8_lossy(&text));
                    }
                }
                if in_style && !is_safe_css(&String::from_utf8_lossy(&text)) {
                    continue;
                }
                writer.write_event(Event::Text(text)).map_err(|_| invalid(&reader))?;
            }
            Event::CData(text) => {
                if skipping > 0 || (in_style && !is_safe_css(&String::from_utf8_lossy(&text))) {
                    continue;
                }
                writer.write_event(Event::CData(text)).map_err(|_| invalid(&reader))?;
            }
            // The declaration and processing instructions (an outside
            // stylesheet) are not part of the picture.
            Event::Decl(_) | Event::PI(_) => {}
            other => {
                if skipping == 0 {
                    writer.write_event(other).map_err(|_| invalid(&reader))?;
                }
            }
        }
    }
    if !root_seen {
        return Err("El bloque tiene que empezar con <svg>.".to_string());
    }
    if !root_closed {
        return Err("Falta cerrar alguna etiqueta del SVG, como </svg>.".to_string());
    }
    let svg = writer.into_inner();
    let alt = title
        .map(|title| title.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|title| !title.is_empty())
        .map(|title| title.chars().take(MAX_ALT_CHARS).collect())
        .unwrap_or_else(|| if kind == SvgKind::Animated { "Animación SVG" } else { "Imagen SVG" }.to_string());
    let animated = kind == SvgKind::Animated;
    Ok(PreparedSvg {
        src: format!("data:image/svg+xml;base64,{}", base64::engine::general_purpose::STANDARD.encode(svg)),
        alt,
        animated,
        animations,
        fluid,
        duration_ms: (animated && timing.pass_ms >= 1.0).then(|| timing.pass_ms.round() as u64),
        loops: animated && timing.loops,
    })
}

// ---------------------------------------------------------------------------
// The figure the editor and the wiki show
// ---------------------------------------------------------------------------

const RESTART_ICON: &str = "<svg viewBox=\"0 0 16 16\" aria-hidden=\"true\"><path d=\"M3 8a5 5 0 105-5H5.5M7 1L5 3l2 2\"/></svg>";
const PAUSE_ICON: &str = "<svg viewBox=\"0 0 16 16\" aria-hidden=\"true\"><path d=\"M5.5 3.5v9M10.5 3.5v9\"/></svg>";
const PLAY_ICON: &str = "<svg viewBox=\"0 0 16 16\" aria-hidden=\"true\"><path d=\"M5 3.2l7.5 4.8L5 12.8z\"/></svg>";
const LOOP_ICON: &str = "<svg viewBox=\"0 0 16 16\" aria-hidden=\"true\"><path d=\"M2.5 7.5V7a3 3 0 013-3h8M11 1.5L13.5 4 11 6.5M13.5 8.5V9a3 3 0 01-3 3h-8M5 14.5L2.5 12 5 9.5\"/></svg>";
const ONCE_ICON: &str = "<svg viewBox=\"0 0 16 16\" aria-hidden=\"true\"><path d=\"M3.5 3.2l6.5 4.8-6.5 4.8zM12.5 3.5v9\"/></svg>";

fn escape_html(value: &str) -> String {
    value.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// The figure of a block, with the classes of `prefix` (`notia` in the
/// editor, `ps` in the wiki). An animated block has its controls:
/// «Reiniciar», «Pausar»/«Reproducir», «Bucle» (on or off) and «Una vez»
/// (from the beginning, pausing at the end). The page's script draws the
/// SVG inside the page and runs them; without a known pass, «Bucle» and
/// «Una vez» are off.
pub fn figure_html(svg: &PreparedSvg, prefix: &str) -> String {
    let image = format!("<img src=\"{}\" alt=\"{}\" data-fluid=\"{}\" decoding=\"async\">", escape_html(&svg.src), escape_html(&svg.alt), svg.fluid);
    if !svg.animated {
        return format!("<figure class=\"{prefix}-svg\" data-svg-block data-animated=\"false\">{image}</figure>");
    }
    let timed = if svg.duration_ms.is_some() { "" } else { " disabled" };
    let duration = svg.duration_ms.map(|duration| format!(" data-duration=\"{duration}\"")).unwrap_or_default();
    let button = |action: &str, label: &str, extra: &str, content: String| {
        format!("<button type=\"button\" class=\"{prefix}-svg-control\" data-svg-action=\"{action}\" aria-label=\"{label}\" title=\"{label}\"{extra}>{content}</button>")
    };
    let controls = [
        button("restart", "Reiniciar", "", format!("{RESTART_ICON}<span>Reiniciar</span>")),
        button(
            "toggle",
            "Pausar",
            "",
            format!("<span data-svg-when=\"playing\">{PAUSE_ICON}<span>Pausar</span></span><span data-svg-when=\"paused\">{PLAY_ICON}<span>Reproducir</span></span>"),
        ),
        button("loop", "Bucle", &format!(" aria-pressed=\"{}\"{timed}", svg.loops && svg.duration_ms.is_some()), format!("{LOOP_ICON}<span>Bucle</span>")),
        button("once", "Reproducir una vez", timed, format!("{ONCE_ICON}<span>Una vez</span>")),
    ]
    .concat();
    format!(
        "<figure class=\"{prefix}-svg\" data-svg-block data-animated=\"true\"{duration} data-loops=\"{}\" data-svg-state=\"playing\">{image}<div class=\"{prefix}-svg-controls\" role=\"group\" aria-label=\"Controles de la animación\">{controls}</div></figure>",
        svg.loops && svg.duration_ms.is_some()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decoded(prepared: &PreparedSvg) -> String {
        let data = prepared.src.strip_prefix("data:image/svg+xml;base64,").expect("data address");
        String::from_utf8(base64::engine::general_purpose::STANDARD.decode(data).expect("base64")).expect("utf-8")
    }

    const ANIMATED: &str = "<svg viewBox=\"0 0 10 10\"><title>Punto  que &lt;late&gt;</title><circle r=\"2\" cx=\"5\" cy=\"5\"><animate attributeName=\"r\" values=\"2;4;2\" dur=\"1s\" repeatCount=\"indefinite\"/></circle><set attributeName=\"opacity\" to=\"1\"></set><animateTransform attributeName=\"transform\" type=\"rotate\"><desc>dentro</desc></animateTransform></svg>";

    #[test]
    fn the_languages_name_the_blocks() {
        assert_eq!(svg_kind("SVG"), Some(SvgKind::Static));
        assert_eq!(svg_kind(" svg-animated "), Some(SvgKind::Animated));
        assert_eq!(svg_kind("xml"), None);
    }

    #[test]
    fn an_animated_block_keeps_its_smil_and_a_static_one_loses_it() {
        let animated = prepare_svg(ANIMATED, SvgKind::Animated).expect("animated");
        let svg = decoded(&animated);
        assert!(svg.starts_with("<svg viewBox=\"0 0 10 10\" xmlns=\"http://www.w3.org/2000/svg\">"), "{svg}");
        assert!(svg.contains("<animate attributeName=\"r\"") && svg.contains("<set ") && svg.contains("<desc>dentro</desc>"));
        assert_eq!((animated.animations, animated.animated, animated.fluid), (3, true, true));
        assert_eq!(animated.alt, "Punto que <late>");

        let still = prepare_svg(ANIMATED, SvgKind::Static).expect("static");
        let svg = decoded(&still);
        assert!(!svg.contains("animate") && !svg.contains("<set") && !svg.contains("dentro"), "{svg}");
        assert!(svg.contains("<circle r=\"2\" cx=\"5\" cy=\"5\"></circle>"), "{svg}");
        assert_eq!((still.animations, still.animated), (3, false));
    }

    #[test]
    fn namespaces_and_size_come_from_the_root() {
        let prepared = prepare_svg("<?xml version=\"1.0\"?>\n<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"40\" height=\"20\"><use xlink:href=\"#a\"/></svg>\n", SvgKind::Static).expect("svg");
        let svg = decoded(&prepared);
        assert!(svg.contains("xmlns:xlink=\"http://www.w3.org/1999/xlink\"") && svg.matches("xmlns=").count() == 1, "{svg}");
        assert!(!prepared.fluid);
        assert_eq!(prepared.alt, "Imagen SVG");
        assert!(prepare_svg("<svg viewBox=\"0 0 1 1\"/>", SvgKind::Animated).expect("empty root").alt == "Animación SVG");
        assert!(decoded(&prepare_svg("<svg><text>&#8364; &amp;</text></svg>", SvgKind::Static).expect("refs")).contains("&#8364; &amp;"));
    }

    #[test]
    fn what_is_not_one_svg_goes_back_with_what_to_fix() {
        let error = |source: &str| prepare_svg(source, SvgKind::Static).expect_err("refused");
        assert!(error("  ").contains("vacío"));
        assert!(error("<div></div>").contains("empezar con <svg>"));
        assert!(error("hola <svg></svg>").contains("empezar con <svg>"));
        assert!(error("<svg><g></svg>").contains("no es XML válido"));
        assert!(error("<svg><g>").contains("Falta cerrar") || error("<svg><g>").contains("no es XML válido"));
        assert!(error("<svg></svg><svg></svg>").contains("un solo <svg>"));
        assert!(error("<!DOCTYPE svg [<!ENTITY a \"b\">]><svg>&a;</svg>").contains("DOCTYPE"));
        assert!(error("<svg><text>&nbsp;</text></svg>").contains("&nbsp;"));
        assert!(error(&format!("<svg>{}</svg>", "x".repeat(MAX_SVG_BYTES))).contains("512 KB"));
    }

    #[test]
    fn a_block_keeps_only_the_drawing_and_its_animations() {
        let source = concat!(
            "<?xml-stylesheet href=\"https://x.test/a.css\"?>",
            "<svg viewBox=\"0 0 10 10\" onload=\"alert(1)\">",
            "<script>alert(2)</script>",
            "<foreignObject><div>html</div></foreignObject>",
            "<sodipodi:namedview xmlns:sodipodi=\"s\"/>",
            "<a href=\"javascript:alert(3)\"><rect width=\"1\" onclick=\"x()\" fill=\"url(#g)\"/></a>",
            "<image href=\"https://x.test/p.png\"/><image href=\"data:image/png;base64,AAAA\"/>",
            "<use href=\"#r\"/><use xlink:href=\"other.svg#r\"/>",
            "<circle style=\"fill:url(https://x.test/a)\" stroke=\"url( 'https://x.test/b' )\"/>",
            "<style>@import url(https://x.test/c.css);</style><style>.a{fill:red}</style>",
            "<set attributeName=\"href\" to=\"javascript:alert(4)\"/>",
            "<animate attributeName=\"onclick\" to=\"alert(5)\"/>",
            "<rect><set attributeName=\"fill\" to=\"&#106;avascript:x\"/></rect>",
            "</svg>",
        );
        let svg = decoded(&prepare_svg(source, SvgKind::Animated).expect("cleaned"));
        for gone in ["onload", "alert", "script", "foreignObject", "html", "namedview", "javascript", "x.test", "other.svg", "xml-stylesheet", "@import"] {
            assert!(!svg.contains(gone), "{gone} in {svg}");
        }
        for kept in ["<rect width=\"1\" fill=\"url(#g)\"/>", "<image href=\"data:image/png;base64,AAAA\"/>", "<use href=\"#r\"/>", "<style>.a{fill:red}</style>", "<circle/>"] {
            assert!(svg.contains(kept), "{kept} not in {svg}");
        }
        assert!(svg.contains("<rect><set attributeName=\"fill\"/></rect>"), "{svg}");
    }

    #[test]
    fn an_animated_block_knows_how_long_one_pass_lasts() {
        let prepared = |body: &str| prepare_svg(&format!("<svg>{body}</svg>"), SvgKind::Animated).expect("svg");
        let looping = prepared("<animate dur=\"2s\" repeatCount=\"indefinite\"/><animate begin=\"500ms\" dur=\"1.5s\"/>");
        assert_eq!((looping.duration_ms, looping.loops), (Some(2_000), true));
        let counted = prepared("<animate begin=\"1s;click\" dur=\"0:00:01.5\" repeatCount=\"2\"/><set begin=\"0.25min\" to=\"1\"/>");
        assert_eq!((counted.duration_ms, counted.loops), (Some(15_000), false));
        let limited = prepared("<animateTransform dur=\"1s\" repeatDur=\"2500ms\"/><animate begin=\"click\" dur=\"1h\" repeatCount=\"2\" repeatDur=\"3s\"/>");
        assert_eq!(limited.duration_ms, Some(3_000));
        assert_eq!(prepared("<animate dur=\"indefinite\" repeatDur=\"indefinite\"/>").duration_ms, None);
        assert!(prepared("<animate dur=\"indefinite\" repeatDur=\"indefinite\"/>").loops);
        assert_eq!(prepared("<rect/>").duration_ms, None);
        let still = prepare_svg("<svg><animate dur=\"2s\" repeatCount=\"indefinite\"/></svg>", SvgKind::Static).expect("static");
        assert_eq!((still.duration_ms, still.loops), (None, false));
    }

    #[test]
    fn an_animated_figure_has_its_controls() {
        let animated = prepare_svg("<svg><title>A \"b\"</title><animate dur=\"2s\" repeatCount=\"indefinite\"/></svg>", SvgKind::Animated).expect("svg");
        let html = figure_html(&animated, "ps");
        assert!(html.starts_with("<figure class=\"ps-svg\" data-svg-block data-animated=\"true\" data-duration=\"2000\" data-loops=\"true\" data-svg-state=\"playing\"><img src=\"data:image/svg+xml;base64,"), "{html}");
        assert!(html.contains("alt=\"A &quot;b&quot;\""));
        for action in ["restart", "toggle", "loop", "once"] {
            assert!(html.contains(&format!("class=\"ps-svg-control\" data-svg-action=\"{action}\"")), "{action}");
        }
        assert!(html.contains("aria-pressed=\"true\"") && !html.contains("disabled"));
        // Without a known pass there is no loop nor once.
        let untimed = figure_html(&prepare_svg("<svg><set to=\"1\"/></svg>", SvgKind::Animated).expect("svg"), "notia");
        assert!(untimed.contains("class=\"notia-svg-controls\"") && untimed.contains("aria-pressed=\"false\" disabled") && !untimed.contains("data-duration"), "{untimed}");
        let still = figure_html(&prepare_svg("<svg/>", SvgKind::Static).expect("svg"), "ps");
        assert!(still.starts_with("<figure class=\"ps-svg\" data-svg-block data-animated=\"false\"><img") && !still.contains("button"), "{still}");
    }
}
