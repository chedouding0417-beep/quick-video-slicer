import type { ClipSegmentItem, ThumbnailFrame } from './types';

export function formatTime(sec: number, showMillis = true): string {
  if (!Number.isFinite(sec) || sec < 0) sec = 0;
  const hours = Math.floor(sec / 3600);
  const mins = Math.floor((sec % 3600) / 60);
  const secs = Math.floor(sec % 60);
  const cs = Math.floor((sec - Math.floor(sec)) * 100);
  const pad = (n: number) => n.toString().padStart(2, '0');
  const base = hours > 0 ? `${hours}:${pad(mins)}:${pad(secs)}` : `${pad(mins)}:${pad(secs)}`;
  return showMillis ? `${base}.${pad(cs)}` : base;
}

export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return '--';
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(0)} KB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
}

export interface TimelineCallbacks {
  onRangeChange: (inTime: number, outTime: number, dragging: boolean) => void;
  onSeek: (time: number, exact: boolean) => void;
}

type DragMode = 'none' | 'in' | 'out' | 'range' | 'scrub';

export class TimelineController {
  private scrollEl: HTMLElement;
  private trackEl: HTMLElement;
  private thumbsEl: HTMLElement;
  private segmentsEl: HTMLElement;
  private rulerEl: HTMLElement;
  private maskLeftEl: HTMLElement;
  private maskRightEl: HTMLElement;
  private selectionEl: HTMLElement;
  private handleInEl: HTMLElement;
  private handleOutEl: HTMLElement;
  private dragBodyEl: HTMLElement;
  private tooltipInEl: HTMLElement;
  private tooltipOutEl: HTMLElement;
  private tooltipPlayheadEl: HTMLElement;
  private playheadEl: HTMLElement;
  private zoomInput: HTMLInputElement;
  private zoomValueEl: HTMLElement;

  private duration = 0;
  private inTime = 0;
  private outTime = 0;
  private currentTime = 0;
  private zoom = 1;

  private dragMode: DragMode = 'none';
  private dragStartX = 0;
  private dragInitIn = 0;
  private dragInitOut = 0;
  private lastSeekTs = 0;
  private callbacks: TimelineCallbacks;

  constructor(callbacks: TimelineCallbacks) {
    this.callbacks = callbacks;
    this.scrollEl = document.getElementById('timeline-scroll')!;
    this.trackEl = document.getElementById('timeline-track')!;
    this.thumbsEl = document.getElementById('timeline-thumbs')!;
    this.segmentsEl = document.getElementById('timeline-segments')!;
    this.rulerEl = document.getElementById('timeline-ruler')!;
    this.maskLeftEl = document.getElementById('mask-left')!;
    this.maskRightEl = document.getElementById('mask-right')!;
    this.selectionEl = document.getElementById('selection-box')!;
    this.handleInEl = document.getElementById('handle-in')!;
    this.handleOutEl = document.getElementById('handle-out')!;
    this.dragBodyEl = document.getElementById('selection-drag-body')!;
    this.tooltipInEl = document.getElementById('tooltip-in')!;
    this.tooltipOutEl = document.getElementById('tooltip-out')!;
    this.tooltipPlayheadEl = document.getElementById('tooltip-playhead')!;
    this.playheadEl = document.getElementById('playhead')!;
    this.zoomInput = document.getElementById('timeline-zoom') as HTMLInputElement;
    this.zoomValueEl = document.getElementById('zoom-value')!;

    this.bindEvents();
  }

  public setVideo(duration: number, inTime = 0, outTime = duration): void {
    this.duration = Math.max(0, duration);
    this.inTime = Math.max(0, Math.min(inTime, this.duration));
    this.outTime = Math.max(this.inTime, Math.min(outTime, this.duration));
    this.currentTime = this.inTime;
    this.zoom = 1;
    this.zoomInput.value = '1';
    this.zoomValueEl.textContent = '1.0x';
    this.thumbsEl.innerHTML = '';
    this.segmentsEl.innerHTML = '';
    this.applyZoomWidth();
    this.renderRuler();
    this.renderPositions();
  }

  public setRange(inTime: number, outTime: number): void {
    if (this.duration <= 0) return;
    const minSpan = Math.min(0.2, this.duration);
    this.inTime = Math.max(0, Math.min(inTime, this.duration - minSpan));
    this.outTime = Math.max(this.inTime + minSpan, Math.min(outTime, this.duration));
    this.renderPositions();
  }

  public setCurrentTime(time: number): void {
    if (this.dragMode === 'scrub') return;
    this.currentTime = Math.max(0, Math.min(time, this.duration));
    this.renderPlayhead();
  }

  public setThumbnails(frames: ThumbnailFrame[]): void {
    this.thumbsEl.innerHTML = '';
    for (const f of frames) {
      const img = document.createElement('img');
      img.src = f.dataUrl;
      img.alt = '';
      img.draggable = false;
      this.thumbsEl.appendChild(img);
    }
  }

  public renderSavedSegments(
    segments: ClipSegmentItem[],
    activeId: number | null,
    onSelect: (seg: ClipSegmentItem) => void
  ): void {
    this.segmentsEl.innerHTML = '';
    if (this.duration <= 0 || segments.length <= 1) return;

    segments.forEach((seg, idx) => {
      // Active segment is already represented by the interactive #selection-box with handles
      if (seg.id === activeId) return;

      const left = this.pct(seg.startTime);
      const right = this.pct(seg.endTime);
      const mark = document.createElement('div');
      mark.className = 'tl-seg-mark';
      if (!seg.selected) mark.classList.add('unchecked');
      mark.style.left = `${left}%`;
      mark.style.width = `${Math.max(0.4, right - left)}%`;
      mark.title = `片段 #${idx + 1} (${formatTime(seg.startTime)} – ${formatTime(seg.endTime)})，点击切换到此片段编辑`;

      const tag = document.createElement('span');
      tag.className = 'tl-seg-tag';
      tag.textContent = `#${idx + 1}`;
      mark.appendChild(tag);

      mark.addEventListener('pointerdown', (e) => {
        e.stopPropagation();
        onSelect(seg);
      });

      this.segmentsEl.appendChild(mark);
    });
  }

  public isScrubbing(): boolean {
    return this.dragMode === 'scrub';
  }

  public getRange(): { inTime: number; outTime: number } {
    return { inTime: this.inTime, outTime: this.outTime };
  }

  private timeFromClientX(clientX: number): number {
    const rect = this.trackEl.getBoundingClientRect();
    if (rect.width <= 0 || this.duration <= 0) return 0;
    const ratio = Math.max(0, Math.min(1, (clientX - rect.left) / rect.width));
    return ratio * this.duration;
  }

  private pct(time: number): number {
    if (this.duration <= 0) return 0;
    return Math.max(0, Math.min(100, (time / this.duration) * 100));
  }

  private applyZoomWidth(): void {
    this.trackEl.style.width = `${this.zoom * 100}%`;
    this.renderRuler();
    this.renderPositions();
  }

  private renderRuler(): void {
    this.rulerEl.innerHTML = '';
    if (this.duration <= 0) return;

    const trackPx = this.trackEl.getBoundingClientRect().width || 800;
    const desiredTicks = Math.max(4, Math.floor(trackPx / 95));
    const rawStep = this.duration / desiredTicks;
    const niceSteps = [0.5, 1, 2, 5, 10, 15, 30, 60, 120, 300, 600];
    const step = niceSteps.find((s) => s >= rawStep) ?? 600;

    for (let t = 0; t <= this.duration; t += step) {
      const left = this.pct(t);
      const tick = document.createElement('div');
      tick.className = 'ruler-tick';
      tick.style.left = `${left}%`;

      const label = document.createElement('span');
      label.className = 'ruler-label';
      label.textContent = formatTime(t, false);
      tick.appendChild(label);
      this.rulerEl.appendChild(tick);
    }
  }

  private renderPositions(): void {
    const inPct = this.pct(this.inTime);
    const outPct = this.pct(this.outTime);

    this.maskLeftEl.style.width = `${inPct}%`;
    this.maskRightEl.style.width = `${Math.max(0, 100 - outPct)}%`;
    this.selectionEl.style.left = `${inPct}%`;
    this.selectionEl.style.width = `${Math.max(0.2, outPct - inPct)}%`;

    this.tooltipInEl.textContent = formatTime(this.inTime);
    this.tooltipOutEl.textContent = formatTime(this.outTime);
    this.renderPlayhead();
  }

  private renderPlayhead(): void {
    this.playheadEl.style.left = `${this.pct(this.currentTime)}%`;
    this.tooltipPlayheadEl.textContent = formatTime(this.currentTime);
  }

  private throttledSeek(time: number, exact = false): void {
    const now = performance.now();
    if (exact || now - this.lastSeekTs >= 45) {
      this.lastSeekTs = now;
      this.callbacks.onSeek(time, exact);
    }
  }

  private bindEvents(): void {
    const startDrag = (mode: DragMode, e: PointerEvent) => {
      if (this.duration <= 0) return;
      e.preventDefault();
      e.stopPropagation();
      this.dragMode = mode;
      this.dragStartX = e.clientX;
      this.dragInitIn = this.inTime;
      this.dragInitOut = this.outTime;

      if (mode === 'in') this.handleInEl.classList.add('dragging');
      if (mode === 'out') this.handleOutEl.classList.add('dragging');
      if (mode === 'scrub') {
        this.playheadEl.classList.add('dragging');
        const t = this.timeFromClientX(e.clientX);
        this.currentTime = t;
        this.renderPlayhead();
        this.throttledSeek(t, true);
      }

      window.addEventListener('pointermove', onMove);
      window.addEventListener('pointerup', onUp);
      window.addEventListener('pointercancel', onUp);
    };

    const onMove = (e: PointerEvent) => {
      if (this.dragMode === 'none' || this.duration <= 0) return;
      const minSpan = Math.min(0.2, this.duration);

      if (this.dragMode === 'in') {
        const t = Math.max(0, Math.min(this.timeFromClientX(e.clientX), this.outTime - minSpan));
        this.inTime = t;
        this.renderPositions();
        this.callbacks.onRangeChange(this.inTime, this.outTime, true);
      } else if (this.dragMode === 'out') {
        const t = Math.min(this.duration, Math.max(this.timeFromClientX(e.clientX), this.inTime + minSpan));
        this.outTime = t;
        this.renderPositions();
        this.callbacks.onRangeChange(this.inTime, this.outTime, true);
      } else if (this.dragMode === 'range') {
        const rect = this.trackEl.getBoundingClientRect();
        const deltaSec = ((e.clientX - this.dragStartX) / Math.max(1, rect.width)) * this.duration;
        const span = this.dragInitOut - this.dragInitIn;
        const nextIn = Math.max(0, Math.min(this.duration - span, this.dragInitIn + deltaSec));
        this.inTime = nextIn;
        this.outTime = nextIn + span;
        this.renderPositions();
        this.callbacks.onRangeChange(this.inTime, this.outTime, true);
      } else if (this.dragMode === 'scrub') {
        const t = this.timeFromClientX(e.clientX);
        this.currentTime = t;
        this.renderPlayhead();
        this.throttledSeek(t, false);
      }
    };

    const onUp = () => {
      if (this.dragMode === 'none') return;
      const mode = this.dragMode;
      this.dragMode = 'none';
      this.handleInEl.classList.remove('dragging');
      this.handleOutEl.classList.remove('dragging');
      this.playheadEl.classList.remove('dragging');
      window.removeEventListener('pointermove', onMove);
      window.removeEventListener('pointerup', onUp);
      window.removeEventListener('pointercancel', onUp);

      if (mode === 'in' || mode === 'out' || mode === 'range') {
        this.callbacks.onRangeChange(this.inTime, this.outTime, false);
      } else if (mode === 'scrub') {
        this.callbacks.onSeek(this.currentTime, true);
      }
    };

    this.playheadEl.addEventListener('pointerdown', (e) => startDrag('scrub', e));
    this.handleInEl.addEventListener('pointerdown', (e) => startDrag('in', e));
    this.handleOutEl.addEventListener('pointerdown', (e) => startDrag('out', e));
    this.dragBodyEl.addEventListener('pointerdown', (e) => startDrag('range', e));
    this.trackEl.addEventListener('pointerdown', (e) => startDrag('scrub', e));

    this.zoomInput.addEventListener('input', () => {
      this.zoom = parseFloat(this.zoomInput.value);
      this.zoomValueEl.textContent = `${this.zoom.toFixed(1)}x`;
      this.applyZoomWidth();
    });

    this.scrollEl.addEventListener(
      'wheel',
      (e) => {
        if (this.duration <= 0) return;
        if (e.ctrlKey || Math.abs(e.deltaY) > Math.abs(e.deltaX)) {
          e.preventDefault();
          const delta = e.deltaY < 0 ? 0.5 : -0.5;
          this.zoom = Math.max(1, Math.min(12, Math.round((this.zoom + delta) * 2) / 2));
          this.zoomInput.value = String(this.zoom);
          this.zoomValueEl.textContent = `${this.zoom.toFixed(1)}x`;
          this.applyZoomWidth();
        }
      },
      { passive: false }
    );

    const ro = new ResizeObserver(() => {
      if (this.duration > 0) this.renderRuler();
    });
    ro.observe(this.scrollEl);
  }
}
