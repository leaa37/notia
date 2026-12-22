import { App, Modal, requestUrl } from "../platform/inkmathPlatform";
import {
	INKMATH_OCR_DEBOUNCE_MAX_MS,
	INKMATH_OCR_DEBOUNCE_MIN_MS,
	clampOcrDebounceMs,
	normalizeServiceUrl
} from "settings";
import type { InkMathStroke as DocumentStroke } from "../types";
import { BrushRegistry } from "./brushRegistry";
import { renderInkMathLatexPreview } from "./inkmath/latexPreview";
import { renderStrokeWithBrush } from "./strokeRenderers";
import { resolveInkMathStrokeStyle } from "./strokeStyles";
import { stabilizePoint } from "./strokeSmoothing";
import {
	createRecognitionImageBase64,
	type InkMathStrokePoint
} from "./inkmath/strokeRaster";
import { setInkMathIcon } from "./iconEngine";
import { setCompatibleIcon } from "./iconFallback";
import { PalmRejectionController } from "./palmRejection";
import { attachInkMathModalEngine } from "./modalEngine";

type InkMathPoint = { x: number; y: number };
type OcrStatus = "idle" | "debouncing" | "requesting" | "error";
type OcrTimelineStatus = "requesting" | "ok" | "canceled" | "error";
type InkMathStroke = DocumentStroke & { mode: "draw" };

type OcrTimelineEntry = {
	requestId: number;
	status: OcrTimelineStatus;
	timeMs: number | null;
	coldStart: boolean;
	device: string | null;
	gpuName: string | null;
};

type RecognizeResponse = {
	latex: string;
	time_ms: number;
	cold_start: boolean;
	device: string;
	gpu_name?: string | null;
};

type InkMathModalOptions = {
	backgroundColor?: string;
	inkColor?: string;
	serviceUrl?: string;
	initialOcrDebounceMs?: number;
	initialLatex?: string;
	onAccept?: (latex: string) => void;
	recognizeLatex?: (imageBase64: string, abortSignal: AbortSignal) => Promise<string>;
};

const INITIAL_CANVAS_WIDTH = 640;
const INITIAL_CANVAS_HEIGHT = 270;
const ERASER_SIZE = 18;
const CANVAS_LINE_WIDTH = 4.4;
const OCR_LINE_WIDTH = 6;
const MIN_STROKE_WIDTH = 1.5;
const MAX_STROKE_WIDTH = 12;
const MAX_TIMELINE_ENTRIES = 16;
const HEALTH_TIMEOUT_MS = 5000;
const HEALTH_CACHE_MS = 3000;

export class InkMathModal extends Modal {
	private brushRegistry = new BrushRegistry();
	private canvasShellEl: HTMLDivElement | null = null;
	private canvasEl: HTMLCanvasElement | null = null;
	private previewCanvasEl: HTMLCanvasElement | null = null;
	private toolRowEl: HTMLDivElement | null = null;
	private drawToolButtonEl: HTMLButtonElement | null = null;
	private eraseToolButtonEl: HTMLButtonElement | null = null;
	private stabilizationToggleButtonEl: HTMLButtonElement | null = null;
	private stylusDynamicsToggleButtonEl: HTMLButtonElement | null = null;
	private strokeWidthSliderEl: HTMLInputElement | null = null;
	private strokeWidthValueEl: HTMLDivElement | null = null;
	private latexPreviewEl: HTMLDivElement | null = null;
	private latexPreviewContentEl: HTMLDivElement | null = null;
	private latexEditButtonEl: HTMLButtonElement | null = null;
	private latexManualEditorEl: HTMLTextAreaElement | null = null;
	private latexManualActionsEl: HTMLDivElement | null = null;
	private logsCardEl: HTMLDivElement | null = null;
	private logsBodyEl: HTMLDivElement | null = null;
	private telemetryCardEl: HTMLDivElement | null = null;
	private telemetryStatusEl: HTMLDivElement | null = null;
	private telemetryDebounceValueEl: HTMLDivElement | null = null;
	private telemetryDebounceBarFillEl: HTMLDivElement | null = null;
	private telemetryTimelineEl: HTMLDivElement | null = null;
	private telemetryBackendMessageEl: HTMLDivElement | null = null;
	private actionsEl: HTMLDivElement | null = null;
	private latexInvalidIconEl: HTMLSpanElement | null = null;
	private ctx: CanvasRenderingContext2D | null = null;
	private previewCtx: CanvasRenderingContext2D | null = null;
	private readonly backgroundColor: string;
	private readonly inkColor: string;
	private readonly onAccept: ((latex: string) => void) | null;
	private readonly recognizeLatex: InkMathModalOptions["recognizeLatex"];
	private readonly serviceUrl: string;
	private readonly ocrDebounceMs: number;
	private currentLatex: string;
	private strokeWidth = CANVAS_LINE_WIDTH;
	private logicalWidth = INITIAL_CANVAS_WIDTH;
	private logicalHeight = INITIAL_CANVAS_HEIGHT;
	private dpr = 1;
	private activePointerId: number | null = null;
	private lastPoint: InkMathPoint | null = null;
	private pointerMode: "draw" | "erase" = "draw";
	private selectedTool: "draw" | "erase" = "draw";
	private lastStabilizedDrawPoint: InkMathPoint | null = null;
	private stylusAvailable = false;
	private isStrokeStabilizationEnabled = true;
	private isStylusDynamicsEnabled = true;
	private palmRejection = new PalmRejectionController();
	private strokes: InkMathStroke[] = [];
	private activeStroke: InkMathStroke | null = null;
	private status: OcrStatus = "idle";
	private debounceTimer: number | null = null;
	private requestIdSequence = 0;
	private latestRequestId = 0;
	private activeAbortController: AbortController | null = null;
	private readonly timeline: OcrTimelineEntry[] = [];
	private readonly sourcePath: string;
	private lastHealthCheckAtMs = 0;
	private backendHealthy = false;
	private backendErrorMessage: string | null = null;
	private hasPendingInkChangedLog = false;
	private logsCollapsed = true;
	private telemetryCollapsed = true;
	private showLatexInvalidAlert = false;
	private isManualLatexEditing = false;
	private detachShell: (() => void) | null = null;
	private responsiveLayoutFrame: number | null = null;

	constructor(app: App, options: InkMathModalOptions = {}) {
		super(app);
		this.backgroundColor = options.backgroundColor ?? "rgb(255, 255, 255)";
		this.inkColor = options.inkColor ?? getOppositeColor(this.backgroundColor);
		this.onAccept = options.onAccept ?? null;
		this.recognizeLatex = options.recognizeLatex;
		this.serviceUrl = normalizeServiceUrl(options.serviceUrl ?? "");
		this.ocrDebounceMs = clampOcrDebounceMs(options.initialOcrDebounceMs ?? 1000);
		this.currentLatex = options.initialLatex?.trim() ?? "";
		this.sourcePath = this.app.workspace.getActiveFile()?.path ?? "";
	}

	onOpen(): void {
		this.detachShell = attachInkMathModalEngine(this, { tone: "inkmath", size: "xl" });
		this.modalEl.addClass("inkmath-modal-shell");
		this.contentEl.addClass("inkmath-modal");
		this.createLatexPreview();
		this.setLatexInvalidAlert(false);
		void this.renderLatexPreview();

		this.canvasShellEl = this.contentEl.createDiv({ cls: "inkmath-canvas-shell" });
		this.canvasEl = this.canvasShellEl.createEl("canvas", { cls: "inkmath-canvas" });
		this.previewCanvasEl = this.canvasShellEl.createEl("canvas", { cls: "inkmath-canvas-preview" });
		this.applyGridBackground();
		this.canvasEl.addEventListener("pointerdown", this.onPointerDown);
		this.canvasEl.addEventListener("pointermove", this.onPointerMove);
		this.canvasEl.addEventListener("pointerup", this.onPointerUp);
		this.canvasEl.addEventListener("pointercancel", this.onPointerUp);
		this.canvasEl.addEventListener("pointerleave", this.onPointerUp);
		this.canvasEl.addEventListener("contextmenu", this.onCanvasContextMenu);
		this.resizeCanvas(this.logicalWidth, this.logicalHeight);
		this.createToolRow();

		this.createLogsCard();
		this.createTelemetryCard();
		this.createActionsRow();
		this.syncSectionWidthsWithCanvas();
		window.addEventListener("resize", this.onWindowResize);
		this.queueResponsiveLayout();
		this.appendLog(this.recognizeLatex ? "InkMath listo. OCR: la IA de la biblioteca." : `InkMath listo. OCR: ${this.serviceUrl}/v1/inkmath/recognize`);
		this.appendLog(`Debounce OCR: ${this.ocrDebounceMs} ms.`);
		this.updateTelemetryUi();
		if (!this.recognizeLatex) {
			void this.ensureBackendHealthy("startup", true);
		}
	}

	onClose(): void {
		if (this.canvasEl) {
			this.canvasEl.removeEventListener("pointerdown", this.onPointerDown);
			this.canvasEl.removeEventListener("pointermove", this.onPointerMove);
			this.canvasEl.removeEventListener("pointerup", this.onPointerUp);
			this.canvasEl.removeEventListener("pointercancel", this.onPointerUp);
			this.canvasEl.removeEventListener("pointerleave", this.onPointerUp);
			this.canvasEl.removeEventListener("contextmenu", this.onCanvasContextMenu);
		}
		if (this.debounceTimer !== null) {
			window.clearTimeout(this.debounceTimer);
			this.debounceTimer = null;
		}
		this.activeAbortController?.abort();
		this.activeAbortController = null;
		this.activePointerId = null;
		this.lastPoint = null;
		this.pointerMode = "draw";
		this.selectedTool = "draw";
		this.lastStabilizedDrawPoint = null;
		this.strokes = [];
		this.activeStroke = null;
		this.timeline.length = 0;
		this.latexPreviewEl = null;
		this.latexPreviewContentEl = null;
		this.latexEditButtonEl = null;
		this.latexManualEditorEl = null;
		this.latexManualActionsEl = null;
		this.logsCardEl = null;
		this.logsBodyEl = null;
		this.telemetryCardEl = null;
		this.telemetryStatusEl = null;
		this.telemetryDebounceValueEl = null;
		this.telemetryDebounceBarFillEl = null;
		this.telemetryTimelineEl = null;
		this.telemetryBackendMessageEl = null;
		this.actionsEl = null;
		this.latexInvalidIconEl = null;
		this.ctx = null;
		this.previewCtx = null;
		this.canvasShellEl = null;
		this.canvasEl = null;
		this.previewCanvasEl = null;
		this.toolRowEl = null;
		this.drawToolButtonEl = null;
		this.eraseToolButtonEl = null;
		this.stabilizationToggleButtonEl = null;
		this.stylusDynamicsToggleButtonEl = null;
		this.strokeWidthSliderEl = null;
		this.strokeWidthValueEl = null;
		this.lastHealthCheckAtMs = 0;
		this.backendHealthy = false;
		this.backendErrorMessage = null;
		this.hasPendingInkChangedLog = false;
		this.logsCollapsed = true;
		this.telemetryCollapsed = true;
		this.showLatexInvalidAlert = false;
		this.isManualLatexEditing = false;
		if (this.responsiveLayoutFrame !== null) {
			window.cancelAnimationFrame(this.responsiveLayoutFrame);
			this.responsiveLayoutFrame = null;
		}
		window.removeEventListener("resize", this.onWindowResize);
		this.stylusAvailable = false;
		this.isStrokeStabilizationEnabled = true;
		this.isStylusDynamicsEnabled = true;
		this.detachShell?.();
		this.detachShell = null;
		this.modalEl.removeClass("inkmath-modal-shell");
		this.contentEl.empty();
	}

	private createLatexPreview(): void {
		const preview = this.contentEl.createDiv({ cls: "inkmath-latex-preview" });
		this.latexPreviewEl = preview;
		this.latexPreviewContentEl = preview.createDiv({ cls: "inkmath-latex-preview-content" });
		const editButton = preview.createEl("button", {
			cls: "inkmath-latex-edit-button",
			attr: {
				type: "button",
				"aria-label": "Editar LaTeX manualmente",
				title: "Editar LaTeX manualmente"
			}
		});
		setInkMathIcon(editButton, "pencil", "E");
		editButton.addEventListener("click", () => {
			if (this.isManualLatexEditing) {
				this.closeManualLatexEditor(true);
				return;
			}
			this.openManualLatexEditor();
		});
		this.latexEditButtonEl = editButton;
	}

	private async renderLatexPreview(): Promise<void> {
		if (!this.latexPreviewContentEl || this.isManualLatexEditing) {
			return;
		}
		const latex = this.currentLatex.trim();
		if (!latex) {
			this.renderPreviewPlaceholder();
			return;
		}
		const rendered = await renderInkMathLatexPreview(
			this.app,
			this.latexPreviewContentEl,
			this.sourcePath,
			this,
			latex
		);
		if (!rendered) {
			this.appendLog("LaTeX recibido pero inválido para render.");
		}
		this.queueResponsiveLayout();
	}

	private renderPreviewPlaceholder(): void {
		if (!this.latexPreviewContentEl) {
			return;
		}
		this.latexPreviewContentEl.empty();
		if (this.latexInvalidIconEl) {
			this.latexInvalidIconEl = null;
		}
		this.latexPreviewContentEl.createDiv({
			cls: "inkmath-latex-placeholder",
			text: "Sin LaTeX reconocido todavía."
		});
		this.queueResponsiveLayout();
	}

	private async applyRecognizedLatexIfValid(latex: string): Promise<boolean> {
		const trimmed = latex.trim();
		if (!trimmed || !this.latexPreviewEl) {
			return false;
		}
		const probe = document.createElement("div");
		const isValid = await renderInkMathLatexPreview(this.app, probe, this.sourcePath, this, trimmed);
		if (!isValid) {
			this.setLatexInvalidAlert(true);
			return false;
		}
		this.currentLatex = trimmed;
		this.setLatexInvalidAlert(false);
		await this.renderLatexPreview();
		return true;
	}

	private setLatexInvalidAlert(visible: boolean): void {
		this.showLatexInvalidAlert = visible;
		if (!this.latexPreviewEl) {
			return;
		}
		if (!this.latexInvalidIconEl || this.latexInvalidIconEl.parentElement !== this.latexPreviewEl) {
			this.latexInvalidIconEl = this.latexPreviewEl.createSpan({
				cls: "inkmath-latex-invalid-icon"
			});
			setCompatibleIcon(this.latexInvalidIconEl, "x-square", "!");
		}
		this.latexInvalidIconEl.toggleClass("is-visible", this.showLatexInvalidAlert);
	}

	private openManualLatexEditor(): void {
		if (!this.latexPreviewContentEl) {
			return;
		}
		this.isManualLatexEditing = true;
		this.latexPreviewEl?.addClass("is-manual-editing");
		this.latexEditButtonEl?.addClass("is-active");
		this.latexPreviewContentEl.empty();
		this.latexManualEditorEl = this.latexPreviewContentEl.createEl("textarea", {
			cls: "inkmath-latex-manual-editor"
		});
		this.latexManualEditorEl.value = this.currentLatex;
		this.latexManualActionsEl = this.latexPreviewContentEl.createDiv({
			cls: "inkmath-latex-manual-actions"
		});
		const cancelButton = this.latexManualActionsEl.createEl("button", {
			cls: "inkmath-latex-manual-action",
			text: "Cancelar",
			attr: { type: "button" }
		});
		const applyButton = this.latexManualActionsEl.createEl("button", {
			cls: "inkmath-latex-manual-action is-primary",
			text: "Aplicar",
			attr: { type: "button" }
		});
		cancelButton.addEventListener("click", () => {
			this.closeManualLatexEditor(true);
		});
		applyButton.addEventListener("click", () => {
			void this.applyManualLatexEditorValue();
		});
		this.latexManualEditorEl.addEventListener("keydown", (event) => {
			if (event.key === "Escape") {
				event.preventDefault();
				this.closeManualLatexEditor(true);
				return;
			}
			if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "enter") {
				event.preventDefault();
				void this.applyManualLatexEditorValue();
			}
		});
		this.latexManualEditorEl.focus();
		this.latexManualEditorEl.setSelectionRange(
			this.latexManualEditorEl.value.length,
			this.latexManualEditorEl.value.length
		);
		this.queueResponsiveLayout();
	}

	private closeManualLatexEditor(restorePreview: boolean): void {
		this.isManualLatexEditing = false;
		this.latexPreviewEl?.removeClass("is-manual-editing");
		this.latexEditButtonEl?.removeClass("is-active");
		this.latexManualEditorEl = null;
		this.latexManualActionsEl = null;
		if (restorePreview) {
			void this.renderLatexPreview();
			return;
		}
		this.queueResponsiveLayout();
	}

	private async applyManualLatexEditorValue(): Promise<void> {
		const editor = this.latexManualEditorEl;
		if (!editor) {
			return;
		}
		const nextLatex = editor.value.trim();
		if (!nextLatex) {
			this.currentLatex = "";
			this.setLatexInvalidAlert(false);
			this.closeManualLatexEditor(false);
			this.renderPreviewPlaceholder();
			return;
		}
		const probe = document.createElement("div");
		const isValid = await renderInkMathLatexPreview(this.app, probe, this.sourcePath, this, nextLatex);
		if (!isValid) {
			this.setLatexInvalidAlert(true);
			this.appendLog("LaTeX manual inválido; corrige la fórmula antes de aplicar.");
			return;
		}
		this.currentLatex = nextLatex;
		this.setLatexInvalidAlert(false);
		this.closeManualLatexEditor(true);
	}

	private onPointerDown = (event: PointerEvent): void => {
		if (!this.canvasEl || (event.button !== 0 && event.button !== 2)) {
			return;
		}
		const palmSample = this.toPalmRejectionSample(event);
		if (
			this.palmRejection.shouldRejectPointerDown(palmSample, {
				enabled: true,
				stylusAvailable: this.stylusAvailable
			})
		) {
			return;
		}
		this.updateStylusAvailabilityFromEvent(event, palmSample.isStylus);
		this.activePointerId = event.pointerId;
		this.pointerMode = event.button === 2 ? "erase" : this.selectedTool;
		this.canvasEl.setPointerCapture(event.pointerId);
		event.preventDefault();
		const rawPoint = this.ensureCanvasCapacity(this.getPoint(event));
		const point = this.getStabilizedPoint(rawPoint);
		this.lastPoint = point;
		if (this.pointerMode === "erase") {
			this.activeStroke = null;
			const erased = this.eraseStrokeAtPoint(point);
			if (erased) {
				this.onInkChanged();
			}
		} else {
			const brush = this.getInkMathBrushPreset();
			const stroke: InkMathStroke = {
				id: this.createStrokeId(),
				mode: "draw",
				points: [this.createStrokePoint(point, event)],
				color: this.inkColor,
				width: this.strokeWidth,
				opacity: 1,
				style: resolveInkMathStrokeStyle(brush.style),
				tool: "pen",
				brushId: brush.id,
				smoothing: brush.smoothing,
				stabilizer: this.isStrokeStabilizationEnabled ? brush.stabilizer : 0
			};
			this.strokes.push(stroke);
			this.activeStroke = stroke;
			this.lastStabilizedDrawPoint = { x: point.x, y: point.y };
			this.renderActiveStrokePreview(stroke);
			this.onInkChanged();
		}
	};

	private onPointerMove = (event: PointerEvent): void => {
		if (this.palmRejection.shouldRejectPointerMove(this.toPalmRejectionSample(event))) {
			return;
		}
		if (
			!this.ctx ||
			!this.canvasEl ||
			this.activePointerId !== event.pointerId ||
			!this.lastPoint
		) {
			return;
		}
		event.preventDefault();
		const rawPoint = this.ensureCanvasCapacity(this.getPoint(event));
		const point = this.getStabilizedPoint(rawPoint);
		if (point.x === this.lastPoint.x && point.y === this.lastPoint.y) {
			return;
		}
		if (this.pointerMode === "erase") {
			const erased = this.eraseStrokeAlongSegment(this.lastPoint, point);
			if (erased) {
				this.onInkChanged();
			}
		} else {
			if (!this.activeStroke) {
				return;
			}
			const strokePoint = this.createStrokePoint(point, event);
			this.activeStroke.points.push(strokePoint);
			this.renderActiveStrokePreview(this.activeStroke);
			this.onInkChanged();
		}
		this.lastPoint = point;
	};

	private onPointerUp = (event: PointerEvent): void => {
		if (this.palmRejection.shouldRejectPointerUp(this.toPalmRejectionSample(event))) {
			return;
		}
		if (!this.canvasEl || this.activePointerId !== event.pointerId) {
			return;
		}
		if (this.canvasEl.hasPointerCapture(event.pointerId)) {
			this.canvasEl.releasePointerCapture(event.pointerId);
		}
		this.activePointerId = null;
		this.lastPoint = null;
		this.pointerMode = this.selectedTool;
		this.lastStabilizedDrawPoint = null;
		this.activeStroke = null;
		this.clearPreviewCanvas();
		this.redrawCanvasFromStrokes();
	};

	private onCanvasContextMenu = (event: MouseEvent): void => {
		event.preventDefault();
	};

	private createStrokePoint(point: InkMathPoint, event: PointerEvent): InkMathStrokePoint {
		const isStylus = isLikelyStylusEvent(event);
		const rawPressure = Number.isFinite(event.pressure) ? event.pressure : 0;
		const pressure =
			this.isStylusDynamicsEnabled && isStylus ? clamp(rawPressure, 0, 1) : undefined;
		return {
			x: point.x,
			y: point.y,
			pressure,
			tiltX: this.isStylusDynamicsEnabled && isStylus ? event.tiltX : undefined,
			tiltY: this.isStylusDynamicsEnabled && isStylus ? event.tiltY : undefined,
			time: Date.now()
		};
	}

	private getStabilizedPoint(point: InkMathPoint): InkMathPoint {
		if (this.pointerMode !== "draw") {
			this.lastStabilizedDrawPoint = null;
			return point;
		}
		if (!this.isStrokeStabilizationEnabled) {
			this.lastStabilizedDrawPoint = { x: point.x, y: point.y };
			return point;
		}
		const stabilization = this.activeStroke?.stabilizer ?? this.getInkMathBrushPreset().stabilizer ?? 0;
		if (stabilization <= 0) {
			this.lastStabilizedDrawPoint = { x: point.x, y: point.y };
			return point;
		}
		const stabilized = stabilizePoint(this.lastStabilizedDrawPoint, { x: point.x, y: point.y }, stabilization);
		this.lastStabilizedDrawPoint = stabilized;
		return {
			x: clamp(stabilized.x, 0, this.logicalWidth),
			y: clamp(stabilized.y, 0, this.logicalHeight)
		};
	}

	private onInkChanged(): void {
		if (!this.hasPendingInkChangedLog) {
			this.appendLog("INK_CHANGED");
			this.hasPendingInkChangedLog = true;
		}
		if (this.debounceTimer !== null) {
			window.clearTimeout(this.debounceTimer);
			this.debounceTimer = null;
		}
		this.setStatus("debouncing");
		this.debounceTimer = window.setTimeout(() => {
			this.debounceTimer = null;
			void this.requestRecognition();
		}, this.ocrDebounceMs);
		this.updateTelemetryUi();
	}

	private async requestRecognition(): Promise<void> {
		this.hasPendingInkChangedLog = false;
		if (!this.recognizeLatex) {
			const isHealthy = await this.ensureBackendHealthy("pre-recognize");
			if (!isHealthy) {
				return;
			}
		}
		const imageBase64 = this.createRecognitionImageBase64();
		if (!imageBase64) {
			this.setStatus("idle");
			this.updateTelemetryUi();
			return;
		}

		if (this.activeAbortController) {
			this.activeAbortController.abort();
			this.markTimelineAsCanceled(this.latestRequestId);
		}

		const requestId = ++this.requestIdSequence;
		this.latestRequestId = requestId;
		const abortController = new AbortController();
		this.activeAbortController = abortController;
		this.pushTimelineEntry({
			requestId,
			status: "requesting",
			timeMs: null,
			coldStart: false,
			device: null,
			gpuName: null
		});
		this.setStatus("requesting");
		this.appendLog(`Request #${requestId} enviada.`);
		this.updateTelemetryUi();

		try {
			const payload = await this.sendRecognizeRequest(imageBase64, abortController.signal);
			if (requestId !== this.latestRequestId) {
				return;
			}

			const timeMs = Number(payload.time_ms);
			const safeTimeMs = Number.isFinite(timeMs) ? Math.max(0, timeMs) : 0;
			const latex = typeof payload.latex === "string" ? payload.latex.trim() : "";
			const coldStart = payload.cold_start === true;
			const device = typeof payload.device === "string" ? payload.device : "unknown";
			const gpuName = typeof payload.gpu_name === "string" ? payload.gpu_name : null;
			this.updateTimelineEntry(requestId, {
				status: "ok",
				timeMs: safeTimeMs,
				coldStart,
				device,
				gpuName
			});
			if (latex.length > 0) {
				const applied = await this.applyRecognizedLatexIfValid(latex);
				if (!applied) {
					this.appendLog("LaTeX descartado por formato inválido; se mantiene el anterior.");
				}
			} else {
				this.appendLog("Request sin LaTeX usable; se mantiene el valor anterior.");
			}

			const baseLog = `OCR #${requestId}: ${Math.round(safeTimeMs)}ms | device=${device} | cold_start=${coldStart}`;
			this.appendLog(gpuName ? `${baseLog} | gpu=${gpuName}` : baseLog);

			this.setStatus("idle");
		} catch (error) {
			if (abortController.signal.aborted) {
				this.markTimelineAsCanceled(requestId);
				this.appendLog(`Request #${requestId} cancelada por nueva entrada.`);
				this.setStatus(this.debounceTimer !== null ? "debouncing" : "idle");
			} else {
				const message = error instanceof Error ? error.message : String(error);
				this.updateTimelineEntry(requestId, {
					status: "error",
					timeMs: null,
					coldStart: false,
					device: null,
					gpuName: null
				});
				this.appendLog(`Error OCR #${requestId}: ${message}`);
				this.setStatus("error");
			}
		} finally {
			if (this.activeAbortController === abortController) {
				this.activeAbortController = null;
			}
			this.updateTelemetryUi();
		}
	}

	private async sendRecognizeRequest(
		imageBase64: string,
		abortSignal: AbortSignal
	): Promise<Partial<RecognizeResponse>> {
		if (this.recognizeLatex) {
			const startedAt = performance.now();
			const latex = await this.recognizeLatex(imageBase64, abortSignal);
			return {
				latex,
				time_ms: performance.now() - startedAt,
				cold_start: false,
				device: "ia"
			};
		}
		const url = `${this.serviceUrl}/v1/inkmath/recognize`;
		try {
			const response = await fetch(url, {
				method: "POST",
				headers: { "Content-Type": "application/json" },
				body: JSON.stringify({
					image_base64: imageBase64,
					options: {}
				}),
				signal: abortSignal
			});
			if (!response.ok) {
				throw new Error(`HTTP ${response.status}`);
			}
			return (await response.json()) as Partial<RecognizeResponse>;
		} catch (error) {
			if (abortSignal.aborted) {
				throw error;
			}
			const fallback = await requestUrl({
				url,
				method: "POST",
				headers: { "Content-Type": "application/json" },
				body: JSON.stringify({
					image_base64: imageBase64,
					options: {}
				}),
				throw: false
			});
			if (fallback.status < 200 || fallback.status >= 300) {
				throw new Error(`HTTP ${fallback.status}`);
			}
			return fallback.json as Partial<RecognizeResponse>;
		}
	}

	private createRecognitionImageBase64(): string | null {
		// OCR image is always rebuilt from strokes: white background + black ink, no grid/background styling.
		return createRecognitionImageBase64(
			this.strokes.map((stroke) => ({
				mode: "draw",
				points: stroke.points
			})),
			this.logicalWidth,
			this.logicalHeight,
			this.getOcrLineWidth(),
			ERASER_SIZE
		);
	}

	private createDebugRecognitionImageBase64(): string {
		const generated = this.createRecognitionImageBase64();
		if (generated) {
			return generated;
		}
		const canvas = document.createElement("canvas");
		canvas.width = Math.max(1, Math.round(this.logicalWidth));
		canvas.height = Math.max(1, Math.round(this.logicalHeight));
		const ctx = canvas.getContext("2d");
		if (ctx) {
			ctx.fillStyle = "#ffffff";
			ctx.fillRect(0, 0, canvas.width, canvas.height);
		}
		return canvas.toDataURL("image/png");
	}

	private openDebugPreview(): void {
		const imageBase64 = this.createDebugRecognitionImageBase64();
		new InkMathImageDebugModal(this.app, imageBase64).open();
	}

	private async ensureBackendHealthy(reason: string, force: boolean = false): Promise<boolean> {
		const now = Date.now();
		if (!force && now - this.lastHealthCheckAtMs < HEALTH_CACHE_MS) {
			return this.backendHealthy;
		}
		this.lastHealthCheckAtMs = now;
		const timeoutController = new AbortController();
		const timeoutId = window.setTimeout(() => timeoutController.abort(), HEALTH_TIMEOUT_MS);
		try {
			const payload = await this.sendHealthCheck(timeoutController.signal);
			if (payload.status && payload.status !== "ok") {
				throw new Error(`status=${payload.status}`);
			}
			const wasUnhealthy = !this.backendHealthy;
			this.backendHealthy = true;
			this.backendErrorMessage = null;
			if (wasUnhealthy) {
				this.appendLog("Backend /health OK.");
			}
			if (this.status === "error") {
				this.setStatus(this.debounceTimer !== null ? "debouncing" : "idle");
			}
			this.updateTelemetryUi();
			return true;
		} catch (error) {
			this.backendHealthy = false;
			const detail = error instanceof Error ? error.message : String(error);
			const nextMessage = `Backend sin respuesta en /health (${reason}): ${detail}`;
			if (this.backendErrorMessage !== nextMessage) {
				this.appendLog(nextMessage);
			}
			this.backendErrorMessage = nextMessage;
			this.setStatus("error");
			this.updateTelemetryUi();
			return false;
		} finally {
			window.clearTimeout(timeoutId);
		}
	}

	private async sendHealthCheck(abortSignal: AbortSignal): Promise<{ status?: string }> {
		const url = `${this.serviceUrl}/health`;
		try {
			const response = await fetch(url, {
				method: "GET",
				cache: "no-store",
				signal: abortSignal
			});
			if (!response.ok) {
				throw new Error(`HTTP ${response.status}`);
			}
			return (await response.json()) as { status?: string };
		} catch (error) {
			if (abortSignal.aborted) {
				throw error;
			}
			const fallback = await requestUrl({
				url,
				method: "GET",
				throw: false
			});
			if (fallback.status < 200 || fallback.status >= 300) {
				throw new Error(`HTTP ${fallback.status}`);
			}
			return fallback.json as { status?: string };
		}
	}

	private getPoint(event: PointerEvent): InkMathPoint {
		if (!this.canvasEl) {
			return { x: 0, y: 0 };
		}
		const rect = this.canvasEl.getBoundingClientRect();
		const scaleX = rect.width > 0 ? this.logicalWidth / rect.width : 1;
		const scaleY = rect.height > 0 ? this.logicalHeight / rect.height : 1;
		return {
			x: clamp((event.clientX - rect.left) * scaleX, 0, this.logicalWidth),
			y: clamp((event.clientY - rect.top) * scaleY, 0, this.logicalHeight)
		};
	}

	private ensureCanvasCapacity(point: InkMathPoint): InkMathPoint {
		return {
			x: clamp(point.x, 0, this.logicalWidth),
			y: clamp(point.y, 0, this.logicalHeight)
		};
	}

	private createToolRow(): void {
		const toolRow = this.contentEl.createDiv({ cls: "inkmath-tools" });
		this.toolRowEl = toolRow;

		const createToolButton = (
			tool: "draw" | "erase",
			icon: string,
			label: string,
			fallback: string
		): HTMLButtonElement => {
			const button = toolRow.createEl("button", {
				cls: "inkmath-tool-button",
				attr: { type: "button", "aria-label": label, title: label }
			});
			const iconEl = button.createSpan({ cls: "inkmath-tool-icon" });
			setCompatibleIcon(iconEl, icon, fallback);
			button.createSpan({ cls: "inkmath-tool-label", text: label });
			button.addEventListener("click", () => {
				this.setSelectedTool(tool);
			});
			return button;
		};

		this.drawToolButtonEl = createToolButton("draw", "pencil", "Lápiz", "P");
		this.eraseToolButtonEl = createToolButton("erase", "eraser", "Borrador", "E");
		this.stabilizationToggleButtonEl = this.createToggleToolButton(
			toolRow,
			"Estabilización",
			"flip-horizontal",
			"S"
		);
		this.stabilizationToggleButtonEl.addEventListener("click", () => {
			this.isStrokeStabilizationEnabled = !this.isStrokeStabilizationEnabled;
			this.updateInkMathAdvancedToolTogglesUi();
		});
		this.stylusDynamicsToggleButtonEl = this.createToggleToolButton(
			toolRow,
			"Stylus dinámico",
			"wand-2",
			"D"
		);
		this.stylusDynamicsToggleButtonEl.addEventListener("click", () => {
			if (!this.stylusAvailable) {
				return;
			}
			this.isStylusDynamicsEnabled = !this.isStylusDynamicsEnabled;
			this.updateInkMathAdvancedToolTogglesUi();
		});
		const strokeWidthControl = toolRow.createDiv({ cls: "inkmath-stroke-width" });
		strokeWidthControl.createDiv({ cls: "inkmath-stroke-width-label", text: "Grosor" });
		this.strokeWidthSliderEl = strokeWidthControl.createEl("input", {
			cls: "inkmath-stroke-width-slider",
			attr: {
				type: "range",
				min: String(MIN_STROKE_WIDTH),
				max: String(MAX_STROKE_WIDTH),
				step: "0.1",
				value: String(this.strokeWidth),
				"aria-label": "Grosor del trazo"
			}
		});
		this.strokeWidthValueEl = strokeWidthControl.createDiv({
			cls: "inkmath-stroke-width-value",
			text: this.formatStrokeWidthLabel(this.strokeWidth)
		});
		this.strokeWidthSliderEl.addEventListener("input", () => {
			const nextWidth = Number.parseFloat(this.strokeWidthSliderEl?.value ?? "");
			if (!Number.isFinite(nextWidth)) {
				return;
			}
			this.strokeWidth = clamp(nextWidth, MIN_STROKE_WIDTH, MAX_STROKE_WIDTH);
			for (const stroke of this.strokes) {
				stroke.width = this.strokeWidth;
			}
			this.updateStrokeWidthUi();
			if (this.strokes.length > 0) {
				this.redrawCanvasFromStrokes();
			}
		});
		this.setSelectedTool(this.selectedTool);
		this.updateInkMathAdvancedToolTogglesUi();
		this.updateStrokeWidthUi();
	}

	private setSelectedTool(tool: "draw" | "erase"): void {
		this.selectedTool = tool;
		if (this.activePointerId === null) {
			this.pointerMode = tool;
		}
		this.drawToolButtonEl?.toggleClass("is-active", tool === "draw");
		this.eraseToolButtonEl?.toggleClass("is-active", tool === "erase");
	}

	private createToggleToolButton(
		toolRow: HTMLDivElement,
		label: string,
		icon: string,
		fallback: string
	): HTMLButtonElement {
		const button = toolRow.createEl("button", {
			cls: "inkmath-tool-button inkmath-toggle",
			attr: { type: "button", "aria-label": label, title: label }
		});
		const iconEl = button.createSpan({ cls: "inkmath-tool-icon" });
		setCompatibleIcon(iconEl, icon, fallback);
		button.createSpan({ cls: "inkmath-tool-label", text: label });
		return button;
	}

	private updateInkMathAdvancedToolTogglesUi(): void {
		if (this.stabilizationToggleButtonEl) {
			this.stabilizationToggleButtonEl.classList.toggle("is-active", this.isStrokeStabilizationEnabled);
			this.stabilizationToggleButtonEl.title = `Estabilización: ${
				this.isStrokeStabilizationEnabled ? "ON" : "OFF"
			}`;
		}
		if (this.stylusDynamicsToggleButtonEl) {
			this.stylusDynamicsToggleButtonEl.classList.toggle(
				"is-active",
				this.stylusAvailable && this.isStylusDynamicsEnabled
			);
			this.stylusDynamicsToggleButtonEl.disabled = !this.stylusAvailable;
			this.stylusDynamicsToggleButtonEl.title = this.stylusAvailable
				? `Stylus dinámico: ${this.isStylusDynamicsEnabled ? "ON" : "OFF"}`
				: "Stylus dinámico: requiere stylus detectado";
		}
	}

	private updateStrokeWidthUi(): void {
		if (this.strokeWidthSliderEl) {
			this.strokeWidthSliderEl.value = this.strokeWidth.toFixed(1);
		}
		if (this.strokeWidthValueEl) {
			this.strokeWidthValueEl.setText(this.formatStrokeWidthLabel(this.strokeWidth));
		}
	}

	private updateStylusAvailabilityFromEvent(event: PointerEvent, isStylus: boolean): void {
		if (!isStylus || this.stylusAvailable) {
			return;
		}
		this.stylusAvailable = true;
		this.updateInkMathAdvancedToolTogglesUi();
		this.appendLog(`Stylus detectado (${event.pointerType || "unknown"}). Palm rejection activado.`);
	}

	private toPalmRejectionSample(event: PointerEvent): {
		pointerId: number;
		pointerType: string;
		isStylus: boolean;
	} {
		return {
			pointerId: event.pointerId,
			pointerType: event.pointerType || "mouse",
			isStylus: isLikelyStylusEvent(event)
		};
	}

	private resizeCanvas(nextWidth: number, nextHeight: number): void {
		if (!this.canvasEl || !this.canvasShellEl) {
			return;
		}
		this.logicalWidth = Math.max(1, Math.round(nextWidth));
		this.logicalHeight = Math.max(1, Math.round(nextHeight));
		this.dpr = Math.max(1, window.devicePixelRatio || 1);
		this.canvasShellEl.style.aspectRatio = `${this.logicalWidth} / ${this.logicalHeight}`;
		this.canvasEl.style.width = "100%";
		this.canvasEl.style.height = "100%";
		const displayWidth = Math.max(1, Math.round(this.canvasShellEl.clientWidth || this.logicalWidth));
		const displayHeight = Math.max(1, Math.round(this.canvasShellEl.clientHeight || this.logicalHeight));
		this.syncCanvasBitmapToDisplay(displayWidth, displayHeight);
		this.syncSectionWidthsWithCanvas();
		this.queueResponsiveLayout();
	}

	private syncCanvasBitmapToDisplay(displayWidth: number, displayHeight: number): void {
		if (!this.canvasEl || !this.previewCanvasEl) {
			return;
		}
		this.dpr = Math.max(1, window.devicePixelRatio || 1);
		const bitmapWidth = Math.max(1, Math.round(displayWidth * this.dpr));
		const bitmapHeight = Math.max(1, Math.round(displayHeight * this.dpr));
		if (this.canvasEl.width !== bitmapWidth) {
			this.canvasEl.width = bitmapWidth;
		}
		if (this.canvasEl.height !== bitmapHeight) {
			this.canvasEl.height = bitmapHeight;
		}
		this.previewCanvasEl.style.width = "100%";
		this.previewCanvasEl.style.height = "100%";
		if (this.previewCanvasEl.width !== bitmapWidth) {
			this.previewCanvasEl.width = bitmapWidth;
		}
		if (this.previewCanvasEl.height !== bitmapHeight) {
			this.previewCanvasEl.height = bitmapHeight;
		}
		const nextCtx = this.canvasEl.getContext("2d");
		const nextPreviewCtx = this.previewCanvasEl.getContext("2d");
		if (!nextCtx || !nextPreviewCtx) {
			this.ctx = null;
			this.previewCtx = null;
			return;
		}
		const scaleX = bitmapWidth / Math.max(1, this.logicalWidth);
		const scaleY = bitmapHeight / Math.max(1, this.logicalHeight);
		nextCtx.setTransform(scaleX, 0, 0, scaleY, 0, 0);
		nextPreviewCtx.setTransform(scaleX, 0, 0, scaleY, 0, 0);
		nextCtx.lineCap = "round";
		nextCtx.lineJoin = "round";
		nextCtx.lineWidth = this.strokeWidth;
		nextCtx.strokeStyle = this.inkColor;
		nextPreviewCtx.lineCap = "round";
		nextPreviewCtx.lineJoin = "round";
		nextPreviewCtx.lineWidth = this.strokeWidth;
		nextPreviewCtx.strokeStyle = this.inkColor;
		this.ctx = nextCtx;
		this.previewCtx = nextPreviewCtx;
		this.redrawCanvasFromStrokes();
		this.clearPreviewCanvas();
		if (this.activeStroke) {
			this.renderActiveStrokePreview(this.activeStroke);
		}
	}

	private redrawCanvasFromStrokes(): void {
		if (!this.ctx || !this.canvasEl) {
			return;
		}
		this.ctx.clearRect(0, 0, this.logicalWidth, this.logicalHeight);
		for (const stroke of this.strokes) {
			if (this.activeStroke && stroke.id === this.activeStroke.id) {
				continue;
			}
			this.redrawDrawStroke(stroke);
		}
	}

	private redrawDrawStroke(stroke: InkMathStroke): void {
		if (!this.ctx || stroke.points.length === 0) {
			return;
		}
		renderStrokeWithBrush(this.ctx, stroke, this.getBrushPresetByStroke(stroke), {
			stylusDynamicsEnabled: this.stylusAvailable && this.isStylusDynamicsEnabled,
			quality: "full"
		});
	}

	private clearPreviewCanvas(): void {
		if (!this.previewCtx) {
			return;
		}
		this.previewCtx.clearRect(0, 0, this.logicalWidth, this.logicalHeight);
	}

	private renderActiveStrokePreview(stroke: InkMathStroke): void {
		if (!this.previewCtx) {
			return;
		}
		this.clearPreviewCanvas();
		renderStrokeWithBrush(this.previewCtx, stroke, this.getBrushPresetByStroke(stroke), {
			stylusDynamicsEnabled: this.stylusAvailable && this.isStylusDynamicsEnabled,
			quality: "full"
		});
	}

	private getOcrLineWidth(): number {
		return (this.strokeWidth / CANVAS_LINE_WIDTH) * OCR_LINE_WIDTH;
	}

	private formatStrokeWidthLabel(width: number): string {
		return `${width.toFixed(1)} px`;
	}

	private getInkMathBrushPreset() {
		const baseBrush = this.brushRegistry.get("monoline");
		return {
			...baseBrush,
			defaultWidth: this.strokeWidth,
			minWidth: Math.min(baseBrush.minWidth, this.strokeWidth),
			maxWidth: Math.max(baseBrush.maxWidth, this.strokeWidth)
		};
	}

	private getBrushPresetByStroke(stroke: InkMathStroke) {
		const baseBrush = this.brushRegistry.get(stroke.brushId ?? "monoline");
		return {
			...baseBrush,
			defaultWidth: stroke.width,
			minWidth: Math.min(baseBrush.minWidth, stroke.width),
			maxWidth: Math.max(baseBrush.maxWidth, stroke.width)
		};
	}

	private createStrokeId(): string {
		return `inkmath-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 8)}`;
	}

	private eraseStrokeAtPoint(point: InkMathPoint): boolean {
		return this.eraseStrokeAlongSegment(point, point);
	}

	private eraseStrokeAlongSegment(from: InkMathPoint, to: InkMathPoint): boolean {
		const radius = ERASER_SIZE * 0.5;
		const previousLength = this.strokes.length;
		this.strokes = this.strokes.filter((stroke) => {
			if (stroke.mode !== "draw") {
				return false;
			}
			if (stroke.points.length === 0) {
				return false;
			}
			return !this.strokeIntersectsEraserPath(stroke, from, to, radius);
		});
		const changed = this.strokes.length !== previousLength;
		if (changed) {
			this.redrawCanvasFromStrokes();
		}
		return changed;
	}

	private strokeIntersectsEraserPath(
		stroke: InkMathStroke,
		from: InkMathPoint,
		to: InkMathPoint,
		radius: number
	): boolean {
		for (const point of stroke.points) {
			if (distancePointToSegment(point.x, point.y, from.x, from.y, to.x, to.y) <= radius) {
				return true;
			}
		}
		return false;
	}

	private applyGridBackground(): void {
		if (!this.canvasEl) {
			return;
		}
		const minor = getOppositeColorWithAlpha(this.backgroundColor, 0.14);
		const major = getOppositeColorWithAlpha(this.backgroundColor, 0.22);
		this.canvasEl.style.backgroundColor = this.backgroundColor;
		this.canvasEl.style.backgroundImage = [
			`linear-gradient(${minor} 1px, transparent 1px)`,
			`linear-gradient(90deg, ${minor} 1px, transparent 1px)`,
			`linear-gradient(${major} 1px, transparent 1px)`,
			`linear-gradient(90deg, ${major} 1px, transparent 1px)`
		].join(", ");
		this.canvasEl.style.backgroundSize = "20px 20px, 20px 20px, 100px 100px, 100px 100px";
		this.canvasEl.style.backgroundPosition = "0 0, 0 0, 0 0, 0 0";
	}

	private createLogsCard(): void {
		const logsCard = this.contentEl.createDiv({ cls: "inkmath-logs-card" });
		const header = logsCard.createDiv({ cls: "inkmath-card-header" });
		header.createDiv({ cls: "inkmath-logs-title", text: "Logs" });
		const collapseButton = header.createEl("button", {
			cls: "inkmath-card-toggle",
			attr: { type: "button", "aria-label": "Colapsar logs", title: "Colapsar/expandir logs" }
		});
		setCompatibleIcon(collapseButton, "chevron-down", "v");
		collapseButton.addEventListener("click", () => {
			this.logsCollapsed = !this.logsCollapsed;
			this.updateCardCollapseUi();
		});
		this.logsCardEl = logsCard;
		this.logsBodyEl = logsCard.createDiv({ cls: "inkmath-logs-body" });
		this.updateCardCollapseUi();
	}

	private createTelemetryCard(): void {
		const telemetryCard = this.contentEl.createDiv({ cls: "inkmath-telemetry-card" });
		const cardHeader = telemetryCard.createDiv({ cls: "inkmath-card-header" });
		cardHeader.createDiv({ cls: "inkmath-logs-title", text: "Telemetría OCR" });
		const collapseButton = cardHeader.createEl("button", {
			cls: "inkmath-card-toggle",
			attr: { type: "button", "aria-label": "Colapsar telemetría OCR", title: "Colapsar/expandir telemetría OCR" }
		});
		setCompatibleIcon(collapseButton, "chevron-down", "v");
		collapseButton.addEventListener("click", () => {
			this.telemetryCollapsed = !this.telemetryCollapsed;
			this.updateCardCollapseUi();
		});

		const header = telemetryCard.createDiv({ cls: "inkmath-telemetry-header" });
		this.telemetryStatusEl = header.createDiv({ cls: "inkmath-ocr-status is-idle", text: "Idle" });
		this.telemetryDebounceValueEl = header.createDiv({
			cls: "inkmath-telemetry-debounce-value",
			text: "500 ms"
		});

		const debounceTrack = telemetryCard.createDiv({ cls: "inkmath-telemetry-debounce-track" });
		this.telemetryDebounceBarFillEl = debounceTrack.createDiv({
			cls: "inkmath-telemetry-debounce-fill"
		});
		this.telemetryBackendMessageEl = telemetryCard.createDiv({
			cls: "inkmath-telemetry-backend",
			text: "Backend: verificando /health..."
		});

		this.telemetryTimelineEl = telemetryCard.createDiv({ cls: "inkmath-telemetry-timeline" });
		this.telemetryCardEl = telemetryCard;
		this.updateCardCollapseUi();
	}

	private createActionsRow(): void {
		const actions = this.contentEl.createDiv({ cls: "inkmath-actions" });
		this.actionsEl = actions;
		const debugButton = actions.createEl("button", {
			cls: "inkmath-action inkmath-debug-eye",
			attr: { type: "button", "aria-label": "Ver imagen OCR", title: "Ver imagen OCR (debug)" }
		});
		setCompatibleIcon(debugButton, "search", "O");
		const rightGroup = actions.createDiv({ cls: "inkmath-actions-right" });
		const cancelButton = rightGroup.createEl("button", {
			cls: "inkmath-action",
			text: "Cancelar",
			attr: { type: "button" }
		});
		const acceptButton = rightGroup.createEl("button", {
			cls: "inkmath-action is-primary",
			text: "Aceptar",
			attr: { type: "button" }
		});
		debugButton.addEventListener("click", () => {
			this.openDebugPreview();
		});
		cancelButton.addEventListener("click", () => {
			this.close();
		});
		acceptButton.addEventListener("click", () => {
			const latex = this.currentLatex.trim();
			if (latex) {
				this.onAccept?.(latex);
			} else {
				this.appendLog("Aceptar sin LaTeX válido: no se aplican cambios.");
			}
			this.close();
		});
	}

	private appendLog(message: string): void {
		if (!this.logsBodyEl) {
			return;
		}
		this.logsBodyEl.createDiv({
			cls: "inkmath-log-line",
			text: `[${new Date().toLocaleTimeString()}] ${message}`
		});
		this.logsBodyEl.scrollTop = this.logsBodyEl.scrollHeight;
	}

	private setStatus(nextStatus: OcrStatus): void {
		this.status = nextStatus;
	}

	private pushTimelineEntry(entry: OcrTimelineEntry): void {
		this.timeline.push(entry);
		if (this.timeline.length > MAX_TIMELINE_ENTRIES) {
			this.timeline.splice(0, this.timeline.length - MAX_TIMELINE_ENTRIES);
		}
	}

	private markTimelineAsCanceled(requestId: number): void {
		const entry = this.timeline.find((item) => item.requestId === requestId);
		if (!entry) {
			return;
		}
		entry.status = "canceled";
	}

	private updateTimelineEntry(
		requestId: number,
		patch: Pick<OcrTimelineEntry, "status" | "timeMs" | "coldStart" | "device" | "gpuName">
	): void {
		const entry = this.timeline.find((item) => item.requestId === requestId);
		if (!entry) {
			return;
		}
		entry.status = patch.status;
		entry.timeMs = patch.timeMs;
		entry.coldStart = patch.coldStart;
		entry.device = patch.device;
		entry.gpuName = patch.gpuName;
	}

	private updateTelemetryUi(): void {
		if (!this.telemetryStatusEl || !this.telemetryDebounceValueEl || !this.telemetryDebounceBarFillEl) {
			return;
		}
		this.telemetryStatusEl.className = `inkmath-ocr-status is-${this.status}`;
		this.telemetryStatusEl.textContent = statusLabelByKey[this.status];

		this.telemetryDebounceValueEl.textContent = `${this.ocrDebounceMs} ms`;
		const fraction =
			(this.ocrDebounceMs - INKMATH_OCR_DEBOUNCE_MIN_MS) /
			(INKMATH_OCR_DEBOUNCE_MAX_MS - INKMATH_OCR_DEBOUNCE_MIN_MS);
		const safeFraction = Math.max(0, Math.min(1, fraction));
		this.telemetryDebounceBarFillEl.style.width = `${(safeFraction * 100).toFixed(2)}%`;
		if (this.telemetryBackendMessageEl) {
			this.telemetryBackendMessageEl.className = `inkmath-telemetry-backend ${
				this.backendHealthy ? "is-ok" : "is-error"
			}`;
			this.telemetryBackendMessageEl.textContent = this.backendHealthy
				? "Backend: online"
				: (this.backendErrorMessage ?? "Backend: verificando /health...");
		}

		this.renderTimeline();
	}

	private renderTimeline(): void {
		if (!this.telemetryTimelineEl) {
			return;
		}
		this.telemetryTimelineEl.empty();
		if (this.timeline.length === 0) {
			this.telemetryTimelineEl.createDiv({
				cls: "inkmath-telemetry-empty",
				text: "Sin requests aún."
			});
			return;
		}
		const maxTimeMs = Math.max(
			100,
			...this.timeline.map((entry) => (entry.timeMs && entry.timeMs > 0 ? entry.timeMs : 0))
		);
		const latestFirst = [...this.timeline].reverse();
		for (const entry of latestFirst) {
			const row = this.telemetryTimelineEl.createDiv({ cls: "inkmath-telemetry-row" });
			row.createDiv({ cls: "inkmath-telemetry-row-id", text: `#${entry.requestId}` });

			const barWrap = row.createDiv({ cls: "inkmath-telemetry-row-bar" });
			const bar = barWrap.createDiv({ cls: `inkmath-telemetry-row-fill is-${entry.status}` });
			const ratio = entry.timeMs ? Math.max(0.06, Math.min(1, entry.timeMs / maxTimeMs)) : 0.12;
			bar.style.width = `${(ratio * 100).toFixed(1)}%`;

			const text =
				entry.status === "requesting"
					? "en curso"
					: entry.status === "canceled"
						? "cancelada"
						: entry.status === "error"
							? "error"
							: `${Math.round(entry.timeMs ?? 0)}ms`;
			const meta = row.createDiv({ cls: "inkmath-telemetry-row-meta", text });
			if (entry.coldStart) {
				meta.createSpan({ cls: "inkmath-telemetry-cold", text: "cold" });
			}
		}
	}

	private syncSectionWidthsWithCanvas(): void {
		const widthPx = "100%";
		if (this.toolRowEl) {
			this.toolRowEl.style.width = widthPx;
			this.toolRowEl.style.maxWidth = widthPx;
		}
		if (this.logsCardEl) {
			this.logsCardEl.style.width = widthPx;
			this.logsCardEl.style.maxWidth = widthPx;
		}
		if (this.telemetryCardEl) {
			this.telemetryCardEl.style.width = widthPx;
			this.telemetryCardEl.style.maxWidth = widthPx;
		}
		if (this.latexPreviewEl) {
			this.latexPreviewEl.style.width = widthPx;
			this.latexPreviewEl.style.maxWidth = widthPx;
		}
		if (this.actionsEl) {
			this.actionsEl.style.width = widthPx;
			this.actionsEl.style.maxWidth = widthPx;
		}
	}

	private queueResponsiveLayout(): void {
		if (this.responsiveLayoutFrame !== null) {
			window.cancelAnimationFrame(this.responsiveLayoutFrame);
		}
		this.responsiveLayoutFrame = window.requestAnimationFrame(() => {
			this.responsiveLayoutFrame = null;
			this.syncResponsiveLayout();
		});
	}

	private syncResponsiveLayout(): void {
		if (!this.contentEl || !this.canvasShellEl) {
			return;
		}
		const contentWidth = this.contentEl.clientWidth;
		if (contentWidth <= 0) {
			return;
		}
		const aspectRatio = this.logicalWidth / Math.max(1, this.logicalHeight);
		const fittedWidth = Math.max(1, Math.floor(contentWidth));
		const fittedHeight = fittedWidth / Math.max(0.0001, aspectRatio);
		this.canvasShellEl.style.width = `${fittedWidth}px`;
		const displayHeight = Math.max(120, Math.floor(fittedHeight));
		this.canvasShellEl.style.height = `${displayHeight}px`;
		this.syncCanvasBitmapToDisplay(fittedWidth, displayHeight);
	}

	private onWindowResize = (): void => {
		this.queueResponsiveLayout();
	};

	private updateCardCollapseUi(): void {
		if (this.logsCardEl) {
			this.logsCardEl.classList.toggle("is-collapsed", this.logsCollapsed);
			const button = this.logsCardEl.querySelector<HTMLButtonElement>(".inkmath-card-toggle");
			if (button) {
				setCompatibleIcon(
					button,
					this.logsCollapsed ? "chevron-right" : "chevron-down",
					">"
				);
				button.setAttribute("aria-label", this.logsCollapsed ? "Expandir logs" : "Colapsar logs");
				button.title = this.logsCollapsed ? "Expandir logs" : "Colapsar logs";
			}
		}
		if (this.telemetryCardEl) {
			this.telemetryCardEl.classList.toggle("is-collapsed", this.telemetryCollapsed);
			const button = this.telemetryCardEl.querySelector<HTMLButtonElement>(".inkmath-card-toggle");
			if (button) {
				setCompatibleIcon(
					button,
					this.telemetryCollapsed ? "chevron-right" : "chevron-down",
					">"
				);
				button.setAttribute(
					"aria-label",
					this.telemetryCollapsed ? "Expandir telemetría OCR" : "Colapsar telemetría OCR"
				);
				button.title = this.telemetryCollapsed ? "Expandir telemetría OCR" : "Colapsar telemetría OCR";
			}
		}
		this.queueResponsiveLayout();
	}
}

const statusLabelByKey: Record<OcrStatus, string> = {
	idle: "Idle",
	debouncing: "Debouncing",
	requesting: "Requesting",
	error: "Error"
};

const clamp = (value: number, min: number, max: number): number => Math.max(min, Math.min(max, value));

const isLikelyStylusEvent = (event: PointerEvent): boolean => {
	if (event.pointerType === "pen") {
		return true;
	}
	if (event.pointerType === "mouse") {
		return false;
	}
	const width = Number.isFinite(event.width) ? event.width : 0;
	const height = Number.isFinite(event.height) ? event.height : 0;
	const pressure = Number.isFinite(event.pressure) ? event.pressure : 0;
	const twist = Number.isFinite((event as unknown as { twist?: number }).twist)
		? Number((event as unknown as { twist?: number }).twist)
		: 0;
	const smallContact = width > 0 && height > 0 && width <= 3.5 && height <= 3.5;
	const variablePressure = pressure > 0 && pressure < 1 && Math.abs(pressure - 0.5) > 0.01;
	return smallContact && (variablePressure || twist !== 0);
};

const clampRgb = (value: number): number => Math.max(0, Math.min(255, Math.round(value)));

const parseColorToRgb = (value: string): { r: number; g: number; b: number } => {
	const rgbMatch = value.match(/rgba?\((\d+)[,\s]+(\d+)[,\s]+(\d+)/i);
	if (rgbMatch) {
		return {
			r: clampRgb(Number(rgbMatch[1])),
			g: clampRgb(Number(rgbMatch[2])),
			b: clampRgb(Number(rgbMatch[3]))
		};
	}
	const hexMatch = value.match(/^#([0-9a-f]{6})$/i);
	if (hexMatch) {
		const hex = hexMatch[1] ?? "ffffff";
		return {
			r: parseInt(hex.slice(0, 2), 16),
			g: parseInt(hex.slice(2, 4), 16),
			b: parseInt(hex.slice(4, 6), 16)
		};
	}
	return { r: 255, g: 255, b: 255 };
};

const getOppositeColor = (background: string): string => {
	const rgb = parseColorToRgb(background);
	return `rgb(${255 - rgb.r}, ${255 - rgb.g}, ${255 - rgb.b})`;
};

const getOppositeColorWithAlpha = (background: string, alpha: number): string => {
	const rgb = parseColorToRgb(background);
	const safeAlpha = Math.max(0, Math.min(1, alpha));
	return `rgba(${255 - rgb.r}, ${255 - rgb.g}, ${255 - rgb.b}, ${safeAlpha})`;
};

const distancePointToSegment = (
	px: number,
	py: number,
	ax: number,
	ay: number,
	bx: number,
	by: number
): number => {
	const abx = bx - ax;
	const aby = by - ay;
	const apx = px - ax;
	const apy = py - ay;
	const abLengthSquared = abx * abx + aby * aby;
	if (abLengthSquared <= 1e-6) {
		return Math.hypot(px - ax, py - ay);
	}
	const t = Math.max(0, Math.min(1, (apx * abx + apy * aby) / abLengthSquared));
	const closestX = ax + abx * t;
	const closestY = ay + aby * t;
	return Math.hypot(px - closestX, py - closestY);
};

class InkMathImageDebugModal extends Modal {
	private readonly imageBase64: string;
	private detachShell: (() => void) | null = null;

	constructor(app: App, imageBase64: string) {
		super(app);
		this.imageBase64 = imageBase64;
	}

	onOpen(): void {
		this.detachShell = attachInkMathModalEngine(this, { tone: "debug", size: "xl" });
		this.modalEl.addClass("inkmath-modal-shell");
		this.contentEl.addClass("inkmath-modal");
		this.titleEl.setText("InkMath OCR Debug");
		this.contentEl.empty();
		this.contentEl.createEl("p", {
			text: "Previsualización exacta de la imagen enviada al backend (blanco + negro)."
		});
		const image = this.contentEl.createEl("img", {
			attr: {
				src: this.imageBase64,
				alt: "InkMath OCR debug preview"
			}
		});
		image.style.display = "block";
		image.style.maxWidth = "100%";
		image.style.border = "1px solid var(--background-modifier-border)";
		image.style.borderRadius = "8px";
		image.style.background = "#ffffff";
	}

	onClose(): void {
		this.detachShell?.();
		this.detachShell = null;
		this.modalEl.removeClass("inkmath-modal-shell");
		this.contentEl.removeClass("inkmath-modal");
		this.contentEl.empty();
	}
}
