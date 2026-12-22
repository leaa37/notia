import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import {
	ArrowDown, ArrowLeft, ArrowRight, ArrowUp, BookmarkCheck, ChevronDown, ChevronRight, ChevronUp, Eraser, FileDown,
	FileText, FlipHorizontal2, Hand, Highlighter, Image, Menu, MousePointer2, MoveVertical, Palette, Pencil, Plus,
	RotateCw, Search, Settings, Sigma, SquareX, StickyNote, StretchVertical, TextAlignCenter, TextAlignEnd,
	TextAlignJustify, TextAlignStart, TextCursorInput, TextSelect, Trash2, Wand2, type LucideIcon
} from "lucide-react";
import { getIcon, getIconIds } from "../platform/inkmathPlatform";

type MenuItemLike = {
	setIcon: (icon: string) => unknown;
};

const ICON_ALIASES: Record<string, string> = {
	"highlight-glyph": "highlighter",
	"up-and-down-arrows": "move-vertical",
	"hashtag": "sigma",
	"select-all-text": "text-select",
	"image-file": "image",
	documents: "sticky-note",
	"three-horizontal-bars": "menu",
	"down-chevron-glyph": "chevron-down",
	"up-chevron-glyph": "chevron-up",
	gear: "settings",
	"expand-vertically": "stretch-vertical",
	"plus-with-circle": "plus",
	reset: "rotate-cw",
	switch: "flip-horizontal",
	"cross-in-box": "x-square",
	"left-arrow-with-tail": "arrow-left",
	"right-arrow-with-tail": "arrow-right",
	"up-arrow-with-tail": "arrow-up",
	"down-arrow-with-tail": "arrow-down",
	"magnifying-glass": "search",
	"right-triangle": "chevron-right",
	"filled-pin": "bookmark-check"
};

let iconIdsCache: Set<string> | null = null;

/*
 * The Lucide icons InkMath draws, by name. Only these are bundled: looking an
 * icon up in the whole Lucide set would pull every icon into the app.
 */
const LUCIDE_ICONS: Record<string, LucideIcon> = {
	"arrow-down": ArrowDown,
	"arrow-left": ArrowLeft,
	"arrow-right": ArrowRight,
	"arrow-up": ArrowUp,
	"bookmark-check": BookmarkCheck,
	"chevron-down": ChevronDown,
	"chevron-right": ChevronRight,
	"chevron-up": ChevronUp,
	eraser: Eraser,
	"file-down": FileDown,
	"file-text": FileText,
	"flip-horizontal": FlipHorizontal2,
	hand: Hand,
	highlighter: Highlighter,
	image: Image,
	menu: Menu,
	"mouse-pointer-2": MousePointer2,
	"move-vertical": MoveVertical,
	palette: Palette,
	pencil: Pencil,
	plus: Plus,
	"rotate-cw": RotateCw,
	search: Search,
	settings: Settings,
	sigma: Sigma,
	"x-square": SquareX,
	"sticky-note": StickyNote,
	"stretch-vertical": StretchVertical,
	"align-center": TextAlignCenter,
	"align-right": TextAlignEnd,
	"align-justify": TextAlignJustify,
	"align-left": TextAlignStart,
	"text-cursor-input": TextCursorInput,
	"text-select": TextSelect,
	trash: Trash2,
	"wand-2": Wand2
};

const getKnownIconIds = (): Set<string> => {
	if (iconIdsCache) {
		return iconIdsCache;
	}
	iconIdsCache = new Set([...getIconIds(), ...Object.keys(ICON_ALIASES), ...Object.keys(LUCIDE_ICONS)]);
	return iconIdsCache;
};

const createLucideIconSvg = (name: string): SVGSVGElement | null => {
	const IconComponent = LUCIDE_ICONS[resolveCanonicalIconName(name)];
	if (!IconComponent) {
		return null;
	}
	const markup = renderToStaticMarkup(
		React.createElement(IconComponent, {
			size: 24,
			strokeWidth: 2,
			"aria-hidden": "true"
		})
	);
	const template = document.createElement("template");
	template.innerHTML = markup.trim();
	const svg = template.content.firstElementChild;
	return svg instanceof SVGSVGElement ? svg : null;
};

const pushIconCandidateVariants = (target: string[], id: string): void => {
	if (!id || target.includes(id)) {
		return;
	}
	target.push(id);
	if (id.startsWith("lucide-")) {
		const withoutPrefix = id.slice("lucide-".length);
		if (withoutPrefix && !target.includes(withoutPrefix)) {
			target.push(withoutPrefix);
		}
		return;
	}
	const lucideName = `lucide-${id}`;
	if (!target.includes(lucideName)) {
		target.push(lucideName);
	}
};

const resolveCanonicalIconName = (name: string): string => ICON_ALIASES[name] ?? name;

const resolveIconCandidates = (name: string): string[] => {
	const candidates: string[] = [];
	// Keep icon choice deterministic across platforms:
	// always prefer the canonical cross-platform icon first.
	const canonical = resolveCanonicalIconName(name);
	pushIconCandidateVariants(candidates, canonical);
	if (canonical !== name) {
		pushIconCandidateVariants(candidates, name);
	}
	return candidates;
};

const hasRenderableVector = (svg: SVGSVGElement): boolean =>
	Boolean(svg.querySelector("path, circle, rect, line, polyline, polygon, ellipse, g, use"));

const normalizeSvgIcon = (icon: SVGSVGElement): void => {
	icon.classList.add("svg-icon");
	icon.setAttribute("aria-hidden", "true");
	if (!icon.hasAttribute("stroke")) {
		icon.setAttribute("stroke", "currentColor");
	}
	if (!icon.hasAttribute("fill")) {
		icon.setAttribute("fill", "none");
	}
	if (!icon.hasAttribute("stroke-width")) {
		icon.setAttribute("stroke-width", "2");
	}
	if (!icon.hasAttribute("stroke-linecap")) {
		icon.setAttribute("stroke-linecap", "round");
	}
	if (!icon.hasAttribute("stroke-linejoin")) {
		icon.setAttribute("stroke-linejoin", "round");
	}
};

const clearTextFallback = (element: HTMLElement): void => {
	const host = element.querySelector<HTMLElement>(".inkmath-icon-render-host");
	if (host) {
		host.remove();
	}
	const fallback = element.querySelector<HTMLElement>(".inkmath-icon-text-fallback");
	if (fallback) {
		fallback.remove();
	}
	element.removeClass("is-icon-text-fallback");
};

const setTextFallbackText = (element: HTMLElement, value: string): void => {
	element.empty();
	element.addClass("is-icon-text-fallback");
	element.createSpan({ cls: "inkmath-icon-text-fallback", text: value });
};

const getRenderHost = (element: HTMLElement): HTMLElement => {
	if (element.tagName !== "BUTTON") {
		return element;
	}
	const existing = element.querySelector<HTMLElement>(".inkmath-icon-render-host");
	if (existing) {
		existing.empty();
		return existing;
	}
	return element.createSpan({ cls: "inkmath-icon-render-host" });
};

const resolveSvgIcon = (name: string): SVGSVGElement | null => {
	const known = getKnownIconIds();
	const candidates = resolveIconCandidates(name);
	for (const id of candidates) {
		const icon = createLucideIconSvg(id) ?? (known.has(id) ? getIcon(id) : null);
		if (icon && hasRenderableVector(icon)) {
			return icon;
		}
	}
	return null;
};

export const setInkMathIcon = (element: HTMLElement, name: string, textFallback = "?"): void => {
	clearTextFallback(element);
	const icon = resolveSvgIcon(name);
	if (!icon) {
		setTextFallbackText(element, textFallback);
		return;
	}
	const host = getRenderHost(element);
	if (host === element) {
		element.empty();
	}
	const cloned = icon.cloneNode(true);
	if (cloned instanceof SVGSVGElement) {
		normalizeSvgIcon(cloned);
		host.appendChild(cloned);
		return;
	}
	setTextFallbackText(element, textFallback);
};

export const setInkMathMenuItemIcon = (item: MenuItemLike, name: string): void => {
	const known = getKnownIconIds();
	const candidates = resolveIconCandidates(name);
	for (const id of candidates) {
		if (known.has(id)) {
			item.setIcon(id);
			return;
		}
	}
	if (candidates[0]) {
		item.setIcon(candidates[0]);
	}
};
