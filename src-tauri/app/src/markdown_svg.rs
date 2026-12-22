//! The SVG blocks of the Markdown editor (`svg` and `svg-animated` fences):
//! the editor sends the block's text and shows the figure Rust prepares,
//! the same one the public wiki writes (with the editor's classes). The
//! rules are in `backend-core::svg_blocks`.

use serde::Serialize;

use crate::backend::svg_blocks::{figure_html, prepare_svg, PreparedSvg, SvgPreparePayload};
use crate::backend::BackendError;

/// What the editor shows of a block.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SvgFigure {
    #[serde(flatten)]
    svg: PreparedSvg,
    /// The figure, with its controls when animated.
    html: String,
}

/// `markdown_svg_prepare`: the figure of an SVG block, or what to fix.
pub(crate) fn markdown_svg_prepare(payload: SvgPreparePayload) -> Result<SvgFigure, BackendError> {
    let svg = prepare_svg(&payload.source, payload.kind).map_err(BackendError::invalid_input)?;
    Ok(SvgFigure { html: figure_html(&svg, "notia"), svg })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::svg_blocks::SvgKind;

    #[test]
    fn the_editor_gets_the_figure_or_what_to_fix() {
        let payload = |source: &str| SvgPreparePayload { source: source.into(), kind: SvgKind::Animated };
        let prepared = markdown_svg_prepare(payload("<svg><animate dur=\"1s\"/></svg>")).expect("svg");
        assert!(prepared.svg.src.starts_with("data:image/svg+xml;base64,") && prepared.svg.animated && prepared.svg.animations == 1);
        assert!(prepared.html.starts_with("<figure class=\"notia-svg\"") && prepared.html.contains("data-svg-action=\"once\""));
        let json = serde_json::to_value(&prepared).expect("json");
        assert_eq!((json["durationMs"].as_u64(), json["loops"].as_bool()), (Some(1_000), Some(false)));
        let error = markdown_svg_prepare(payload("<p/>")).expect_err("not svg");
        assert!(error.message.contains("<svg>"));
    }
}
