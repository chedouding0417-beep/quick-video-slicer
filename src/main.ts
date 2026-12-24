import './styles.css';
import { invoke, convertFileSrc } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { open as openDialog } from '@tauri-apps/plugin-dialog';
import {
  createIcons,
  FolderOpen,
  Scissors,
  FileVideo,
  MousePointerClick,
  Play,
  Pause,
  Repeat,
  Volume2,
  VolumeX,
  Headphones,
  Zap,
  FolderOutput,
  FolderCog,
} from 'lucide';

import { TimelineController, formatBytes, formatTime } from './timeline';
import type {
  AppConfig,
  ClipSegmentItem,
  ContextMenuStatus,
  ExportProgressEvent,
  ExportRequest,
  ExportResult,
  MpvStatus,
  MultiBatchMode,
  MultiExportRequest,
  MultiExportResult,
  PlayerStateEvent,
  ThumbnailFrame,
  TransitionType,
  VideoInfo,
} from './types';

function mountIcons(): void {
  createIcons({
    icons: {
      FolderOpen,
      Scissors,
      FileVideo,
      MousePointerClick,
      Play,
      Pause,
      Repeat,
      Volume2,
      VolumeX,
      Headphones,
      Zap,
      FolderOutput,
      FolderCog,
    },
    attrs: { 'stroke-width': 2 },
  });
}

function setIconSlot(el: HTMLElement, iconName: string): void {
  el.innerHTML = `<i data-lucide="${iconName}"></i>`;
  mountIcons();
}

// Convert existing data-icon placeholders to data-lucide before mounting
function initIconPlaceholders(): void {
  document.querySelectorAll<HTMLElement>('[data-icon]').forEach((el) => {
    const name = el.dataset.icon;
    if (name) {
      el.innerHTML = `<i data-lucide="${name}"></i>`;
    }
  });
  mountIcons();
}

class QuickVideoSlicerApp {
  private videoInfo: VideoInfo | null = null;
  private config: AppConfig = {
    customExportDir: null,
    autoCopyClipboard: true,
    loopSelection: true,
    defaultExportMode: 'lossless',
    defaultCompressPreset: 'limit_25mb',
    preferNvenc: true,
  };

  private useMpv = false;
  private mpvReady = false;
  private paused = true;
  private muted = false;
  private volume = 100;
  private currentTime = 0;
  private inTime = 0;
  private outTime = 0;
  private audioMode = 'track:0';
  private exportMode: 'lossless' | 'compress' = 'lossless';
  private compressPreset = 'limit_25mb';
  private segments: ClipSegmentItem[] = [];
  private nextSegmentId = 1;
  private activeSegmentId: number | null = null;
  private multiBatchMode: MultiBatchMode = 'separate';
  private transition: TransitionType = 'none';
  private transitionDuration = 0.5;
  private modalOpen = false;
  private loadingVideo = false;
  private exporting = false;
  private loadSeq = 0;

  private timeline: TimelineController;
  private fallbackVideo: HTMLVideoElement;
  private viewportEl: HTMLElement;

  constructor() {
    this.viewportEl = document.getElementById('video-viewport')!;
    this.fallbackVideo = document.getElementById('fallback-video') as HTMLVideoElement;

    this.timeline = new TimelineController({
      onRangeChange: (inT, outT) => {
        this.syncActiveSegmentRange(inT, outT);
      },
      onSeek: (time, exact) => {
        this.seekTo(time, exact);
      },
    });
  }

  public async boot(): Promise<void> {
    initIconPlaceholders();
    this.bindUIEvents();
    this.bindKeyboardShortcuts();
    this.setupViewportSync();
    await this.bindTauriEvents();

    // Load persisted config
    try {
      this.config = await invoke<AppConfig>('get_config');
      this.applyConfigToUI();
    } catch (e) {
      console.warn('load config failed', e);
    }

    // Initialize libmpv native hardware engine
    const engineBadge = document.getElementById('engine-badge')!;
    try {
      const status = await invoke<MpvStatus>('mpv_init');
      this.useMpv = status.available && status.initialized;
      this.mpvReady = this.useMpv;
      engineBadge.textContent = status.available
        ? `播放引擎：${status.message}`
        : `播放引擎：内置播放器（${status.message}）`;
    } catch (e) {
      this.useMpv = false;
      engineBadge.textContent = '播放引擎：内置 HTML5 播放器';
      console.warn('mpv_init failed:', e);
    }

    // Refresh Windows context menu indicator
    void this.refreshContextMenuStatus();

    // Check if launched via Windows right-click context menu with a file argument
    try {
      const initialFile = await invoke<string | null>('get_initial_file');
      if (initialFile) {
        await this.openVideo(initialFile);
      }
    } catch (e) {
      console.error('get_initial_file failed:', e);
    }
  }

  private applyConfigToUI(): void {
    this.exportMode = this.config.defaultExportMode === 'compress' ? 'compress' : 'lossless';
    this.compressPreset = this.config.defaultCompressPreset || 'limit_25mb';

    (document.getElementById('chk-auto-copy') as HTMLInputElement).checked =
      this.config.autoCopyClipboard;
    (document.getElementById('chk-prefer-nvenc') as HTMLInputElement).checked =
      this.config.preferNvenc;
    (document.getElementById('compress-preset-select') as HTMLSelectElement).value =
      this.compressPreset;

    document.getElementById('btn-loop')!.classList.toggle('active', this.config.loopSelection);
    this.updateExportModeUI();
    this.updateCustomDirUI();
  }

  private async saveConfig(): Promise<void> {
    try {
      await invoke('update_config', { config: this.config });
    } catch (e) {
      console.warn('saveConfig error', e);
    }
  }

  private setupViewportSync(): void {
    const sync = () => this.syncMpvBounds();
    const ro = new ResizeObserver(sync);
    ro.observe(this.viewportEl);
    window.addEventListener('resize', sync);
  }

  private syncMpvBounds(): void {
    if (!this.useMpv || !this.mpvReady) return;
    const shouldShow = Boolean(this.videoInfo) && !this.modalOpen && !this.loadingVideo;
    const rect = this.viewportEl.getBoundingClientRect();
    const dpr = window.devicePixelRatio || 1;
    const x = Math.round(rect.left * dpr);
    const y = Math.round(rect.top * dpr);
    const width = Math.round(rect.width * dpr);
    const height = Math.round(rect.height * dpr);

    void invoke('mpv_set_bounds', { x, y, width, height, visible: shouldShow });
  }

  private async bindTauriEvents(): Promise<void> {
    // Another right-click while app is already open
    await listen<string>('app:open-file', (ev) => {
      if (ev.payload) {
        void this.openVideo(ev.payload);
      }
    });

    // Native libmpv click -> toggle play/pause
    await listen('mpv:clicked', () => {
      if (this.videoInfo && !this.modalOpen) {
        void this.togglePlay();
      }
    });

    // Native libmpv playback state updates
    await listen<PlayerStateEvent>('mpv:state', (ev) => {
      if (!this.useMpv || !this.videoInfo) return;
      const st = ev.payload;
      this.paused = st.paused;
      this.updatePlayButton();
      if (this.timeline.isScrubbing()) return;

      this.currentTime = st.currentTime;
      this.timeline.setCurrentTime(this.currentTime);
      document.getElementById('time-current')!.textContent = formatTime(this.currentTime);

      // Loop cleanly within [inTime, outTime] when enabled
      if (this.config.loopSelection && !this.paused && this.outTime > this.inTime + 0.15) {
        if (this.currentTime >= this.outTime - 0.04 || st.eof) {
          void this.seekTo(this.inTime, true);
        }
      }
    });

    // Export progress updates
    await listen<ExportProgressEvent>('export:progress', (ev) => {
      const fill = document.getElementById('export-progress-fill')!;
      const msg = document.getElementById('export-progress-msg')!;
      fill.style.width = `${Math.min(100, Math.max(0, ev.payload.percent))}%`;
      msg.textContent = ev.payload.message;
    });

    // Native file drag-and-drop via Tauri window API
    const win = getCurrentWindow();
    await win.onDragDropEvent((event) => {
      const emptyEl = document.getElementById('empty-state')!;
      if (event.payload.type === 'enter' || event.payload.type === 'over') {
        emptyEl.classList.add('drag-over');
      } else if (event.payload.type === 'leave') {
        emptyEl.classList.remove('drag-over');
      } else if (event.payload.type === 'drop') {
        emptyEl.classList.remove('drag-over');
        const paths = event.payload.paths;
        if (paths && paths.length > 0) {
          void this.openVideo(paths[0]);
        }
      }
    });

    // Fallback HTML5 video events
    this.fallbackVideo.addEventListener('timeupdate', () => {
      if (this.useMpv || !this.videoInfo) return;
      this.currentTime = this.fallbackVideo.currentTime;
      this.timeline.setCurrentTime(this.currentTime);
      document.getElementById('time-current')!.textContent = formatTime(this.currentTime);
      if (
        this.config.loopSelection &&
        !this.fallbackVideo.paused &&
        this.outTime > this.inTime + 0.15 &&
        this.currentTime >= this.outTime - 0.04
      ) {
        this.fallbackVideo.currentTime = this.inTime;
      }
    });
    this.fallbackVideo.addEventListener('play', () => {
      if (this.useMpv) return;
      this.paused = false;
      this.updatePlayButton();
    });
    this.fallbackVideo.addEventListener('pause', () => {
      if (this.useMpv) return;
      this.paused = true;
      this.updatePlayButton();
    });
    this.fallbackVideo.addEventListener('click', () => {
      if (!this.useMpv && this.videoInfo) void this.togglePlay();
    });
  }

  private async pickVideoFile(): Promise<void> {
    const selected = await openDialog({
      multiple: false,
      title: '选择要裁切的视频文件',
      filters: [
        {
          name: '视频文件',
          extensions: ['mp4', 'mkv', 'mov', 'avi', 'webm', 'flv', 'ts', 'm4v', 'wmv'],
        },
      ],
    });
    if (typeof selected === 'string' && selected) {
      await this.openVideo(selected);
    }
  }

  public async openVideo(filePath: string): Promise<void> {
    const seq = ++this.loadSeq;
    this.loadingVideo = true;
    this.syncMpvBounds();
    document.getElementById('loading-overlay')!.classList.remove('hidden');
    document.getElementById('loading-text')!.textContent = '正在解析视频编码与音轨...';

    try {
      const info = await invoke<VideoInfo>('probe_video', { path: filePath });
      if (seq !== this.loadSeq) return;

      this.videoInfo = info;
      this.inTime = 0;
      this.outTime = info.duration;
      this.currentTime = 0;
      const firstId = this.nextSegmentId++;
      this.segments = [{ id: firstId, startTime: 0, endTime: info.duration, selected: true }];
      this.activeSegmentId = firstId;
      this.renderSegmentsUI();

      // Default audio strategy: mix all tracks if 2+ tracks (e.g. NVIDIA Game + Mic)
      if (info.audioTracks.length >= 2) {
        this.audioMode = 'mix_all';
      } else if (info.audioTracks.length === 1) {
        this.audioMode = 'track:0';
      } else {
        this.audioMode = 'mute';
      }

      this.renderVideoMetadata(info);
      this.renderAudioSelector(info);
      this.timeline.setVideo(info.duration, this.inTime, this.outTime);
      this.updateTimeDisplays();

      // Enable workspace sections
      document.getElementById('empty-state')!.classList.add('hidden');
      document.getElementById('controls-bar')!.classList.remove('disabled');
      document.getElementById('timeline-section')!.classList.remove('disabled');
      document.getElementById('export-dock')!.classList.remove('disabled');

      // Update window title
      void getCurrentWindow().setTitle(`${info.fileName} - 快速视频裁切`);

      if (this.useMpv) {
        this.fallbackVideo.classList.add('hidden');
        await invoke('mpv_load_file', {
          path: info.path,
          audioMode: this.audioMode,
          audioTrackCount: info.audioTracks.length,
        });
        await invoke('mpv_set_volume', { volume: this.volume });
        await invoke('mpv_set_mute', { muted: this.muted });
        this.paused = false;
        this.updatePlayButton();
      } else {
        this.fallbackVideo.classList.remove('hidden');
        this.fallbackVideo.src = convertFileSrc(info.path);
        this.fallbackVideo.volume = this.volume / 100;
        this.fallbackVideo.muted = this.muted;
        void this.fallbackVideo.play().catch(() => {});
      }

      this.loadingVideo = false;
      document.getElementById('loading-overlay')!.classList.add('hidden');
      this.syncMpvBounds();

      // Generate timeline filmstrip thumbnails asynchronously without blocking playback
      void this.loadThumbnailsAsync(info.path, info.duration, seq);
    } catch (err) {
      this.loadingVideo = false;
      document.getElementById('loading-overlay')!.classList.add('hidden');
      this.syncMpvBounds();
      this.showToast('error', '打开视频失败', String(err));
    }
  }

  private async loadThumbnailsAsync(path: string, duration: number, seq: number): Promise<void> {
    try {
      const frames = await invoke<ThumbnailFrame[]>('generate_thumbnails', {
        path,
        duration,
        count: 14,
      });
      if (seq === this.loadSeq && frames.length > 0) {
        this.timeline.setThumbnails(frames);
      }
    } catch (e) {
      console.warn('thumbnail generation skipped:', e);
    }
  }

  private renderVideoMetadata(info: VideoInfo): void {
    const brandFallback = document.getElementById('brand-fallback');
    const fileMetaEl = document.getElementById('file-meta')!;
    const fileNameEl = document.getElementById('file-name')!;
    const badgesEl = document.getElementById('meta-badges')!;

    if (brandFallback) brandFallback.classList.add('hidden');
    fileMetaEl.classList.remove('hidden');
    fileNameEl.textContent = info.fileName;
    fileNameEl.title = info.path;

    const parts: string[] = [
      info.videoCodec,
      `${info.width}×${info.height} ${Math.round(info.fps)}fps`,
      formatBytes(info.fileSize),
    ];

    if (info.audioTracks.length >= 2) {
      parts.push(`${info.audioTracks.length} 音轨`);
    }
    if (info.hasNvenc) {
      parts.push('NVENC');
    }

    badgesEl.textContent = parts.join(' · ');
  }

  private renderAudioSelector(info: VideoInfo): void {
    const wrap = document.getElementById('audio-track-wrap')!;
    const sel = document.getElementById('audio-mode-select') as HTMLSelectElement;

    if (info.audioTracks.length === 0) {
      wrap.classList.add('hidden');
      return;
    }

    wrap.classList.remove('hidden');
    sel.innerHTML = '';

    if (info.audioTracks.length >= 2) {
      const optMix = document.createElement('option');
      optMix.value = 'mix_all';
      optMix.textContent = `合并全部 ${info.audioTracks.length} 音轨 (推荐发朋友)`;
      sel.appendChild(optMix);

      for (const t of info.audioTracks) {
        const opt = document.createElement('option');
        opt.value = `track:${t.audioIndex}`;
        opt.textContent = `仅 ${t.title}`;
        sel.appendChild(opt);
      }

      const optKeep = document.createElement('option');
      optKeep.value = 'keep_all';
      optKeep.textContent = '保留原始分离多音轨';
      sel.appendChild(optKeep);
    } else {
      const opt = document.createElement('option');
      opt.value = 'track:0';
      opt.textContent = `保留音频 (${info.audioTracks[0].codec})`;
      sel.appendChild(opt);
    }

    const optMute = document.createElement('option');
    optMute.value = 'mute';
    optMute.textContent = '静音导出（去除声音）';
    sel.appendChild(optMute);

    sel.value = this.audioMode;
  }

  private updateTimeDisplays(): void {
    document.getElementById('time-in')!.textContent = formatTime(this.inTime);
    document.getElementById('time-out')!.textContent = formatTime(this.outTime);
    document.getElementById('time-current')!.textContent = formatTime(this.currentTime);

    const targetSpan = this.getEffectiveExportDuration();
    document.getElementById('clip-duration')!.textContent = formatTime(targetSpan);
    document.getElementById('clip-est-size')!.textContent = this.estimateOutputSize(targetSpan);
  }

  private getActiveSegment(): ClipSegmentItem | null {
    if (this.segments.length === 0) return null;
    const found = this.segments.find((s) => s.id === this.activeSegmentId);
    if (found) return found;
    this.activeSegmentId = this.segments[0].id;
    return this.segments[0];
  }

  private syncActiveSegmentRange(inT: number, outT: number): void {
    this.inTime = inT;
    this.outTime = outT;
    const active = this.getActiveSegment();
    if (active) {
      active.startTime = inT;
      active.endTime = outT;
      if (this.segments.length >= 2) {
        const chipTimes = document.querySelector<HTMLElement>(
          `.seg-chip[data-seg-id="${active.id}"] .seg-times`
        );
        const chipDur = document.querySelector<HTMLElement>(
          `.seg-chip[data-seg-id="${active.id}"] .seg-dur`
        );
        if (chipTimes) chipTimes.textContent = `${formatTime(inT, false)}–${formatTime(outT, false)}`;
        if (chipDur) chipDur.textContent = `(${(outT - inT).toFixed(1)}s)`;
      }
    }
    this.updateTimeDisplays();
  }

  private getTargetSegmentsForExport(): ClipSegmentItem[] {
    return this.segments.filter((s) => s.selected);
  }

  private getEffectiveExportDuration(): number {
    const list = this.getTargetSegmentsForExport();
    if (list.length === 0) return 0;
    const rawSum = list.reduce((acc, s) => acc + Math.max(0, s.endTime - s.startTime), 0);
    if (this.multiBatchMode === 'merge' && this.transition !== 'none' && list.length > 1) {
      const minDur = Math.min(...list.map((s) => Math.max(0.1, s.endTime - s.startTime)));
      const td = Math.min(this.transitionDuration, Math.max(0.15, minDur * 0.45));
      return Math.max(0.1, rawSum - td * (list.length - 1));
    }
    return rawSum;
  }

  /** Split the segment under the white playhead into two cleanly adjacent segments */
  private splitAtPlayhead(): void {
    if (!this.videoInfo || this.segments.length === 0) return;
    const t = this.currentTime;
    const minPart = 0.25;

    // Prefer splitting the active segment if playhead is inside it; otherwise find any containing segment
    let targetIdx = this.segments.findIndex(
      (s) => s.id === this.activeSegmentId && t > s.startTime + minPart && t < s.endTime - minPart
    );
    if (targetIdx < 0) {
      targetIdx = this.segments.findIndex(
        (s) => t > s.startTime + minPart && t < s.endTime - minPart
      );
    }

    if (targetIdx < 0) {
      this.showToast('error', '无法在此处分割', '请先把白色进度条移到某个片段中间位置再点「✂ 分割」');
      return;
    }

    const orig = this.segments[targetIdx];
    const rightSeg: ClipSegmentItem = {
      id: this.nextSegmentId++,
      startTime: t,
      endTime: orig.endTime,
      selected: orig.selected,
    };
    orig.endTime = t;
    this.segments.splice(targetIdx + 1, 0, rightSeg);

    // Focus the right half so user can keep scrubbing forward & cutting
    this.activeSegmentId = rightSeg.id;
    this.inTime = rightSeg.startTime;
    this.outTime = rightSeg.endTime;
    this.timeline.setRange(this.inTime, this.outTime);
    this.renderSegmentsUI();
  }

  /** Add a brand-new standalone segment on the timeline and switch to editing it immediately */
  private addNewSegment(): void {
    if (!this.videoInfo) return;
    const dur = this.videoInfo.duration;
    const defaultLen = Math.min(15, Math.max(2, dur * 0.18));
    const active = this.getActiveSegment();

    let start = this.currentTime;
    if (active && Math.abs(start - active.startTime) < 0.3) {
      // Place right after the active segment if playhead hasn't moved
      start = active.endTime < dur - 0.5 ? active.endTime : Math.max(0, dur - defaultLen);
    }
    if (start > dur - 0.5) {
      start = Math.max(0, dur - defaultLen);
    }
    const end = Math.min(dur, start + defaultLen);

    const seg: ClipSegmentItem = {
      id: this.nextSegmentId++,
      startTime: start,
      endTime: end,
      selected: true,
    };
    this.segments.push(seg);
    this.activeSegmentId = seg.id;
    this.inTime = seg.startTime;
    this.outTime = seg.endTime;
    this.timeline.setRange(this.inTime, this.outTime);
    this.renderSegmentsUI();
    void this.seekTo(seg.startTime, true);
  }

  private selectSegmentForEdit(seg: ClipSegmentItem): void {
    this.activeSegmentId = seg.id;
    this.inTime = seg.startTime;
    this.outTime = seg.endTime;
    this.timeline.setRange(this.inTime, this.outTime);
    this.renderSegmentsUI();
    void this.seekTo(seg.startTime, true);
  }

  private renderSegmentsUI(): void {
    const panel = document.getElementById('segments-panel')!;
    const listEl = document.getElementById('segments-list')!;
    const countLabel = document.getElementById('segments-count-label')!;
    const transControls = document.getElementById('transition-controls')!;
    const transDurWrap = document.getElementById('transition-dur-wrap')!;

    if (this.segments.length <= 1) {
      panel.classList.add('hidden');
      listEl.innerHTML = '';
      this.timeline.renderSavedSegments([], null, () => {});
      this.updateExportButtonLabels();
      this.updateTimeDisplays();
      this.syncMpvBounds();
      return;
    }

    panel.classList.remove('hidden');
    const selectedCount = this.segments.filter((s) => s.selected).length;
    countLabel.textContent = `共 ${this.segments.length} 段（已勾选 ${selectedCount} 段）`;

    const isMerge = this.multiBatchMode === 'merge';
    document.getElementById('batch-separate')!.classList.toggle('active', !isMerge);
    document.getElementById('batch-merge')!.classList.toggle('active', isMerge);
    transControls.classList.toggle('hidden', !isMerge);
    transDurWrap.classList.toggle('hidden', !isMerge || this.transition === 'none');

    listEl.innerHTML = '';
    this.segments.forEach((seg, idx) => {
      const chip = document.createElement('div');
      chip.className = 'seg-chip';
      chip.dataset.segId = String(seg.id);
      if (seg.id === this.activeSegmentId) chip.classList.add('active');
      if (!seg.selected) chip.classList.add('unchecked');

      const chk = document.createElement('input');
      chk.type = 'checkbox';
      chk.checked = seg.selected;
      chk.title = '勾选 = 导出此片段；取消勾选 = 跳过';
      chk.addEventListener('change', () => {
        seg.selected = chk.checked;
        this.renderSegmentsUI();
      });
      chip.appendChild(chk);

      const body = document.createElement('div');
      body.className = 'seg-chip-body';
      body.title = '点击切换到此片段，可直接拖动时间轴把手微调';
      body.innerHTML = `<span class="seg-idx">#${idx + 1}</span><span class="seg-times">${formatTime(seg.startTime, false)}–${formatTime(seg.endTime, false)}</span><span class="seg-dur">(${(seg.endTime - seg.startTime).toFixed(1)}s)</span>`;
      body.addEventListener('click', () => this.selectSegmentForEdit(seg));
      chip.appendChild(body);

      const ops = document.createElement('div');
      ops.className = 'seg-chip-ops';

      if (idx > 0) {
        const upBtn = document.createElement('button');
        upBtn.className = 'seg-op-btn';
        upBtn.textContent = '‹';
        upBtn.title = '前移导出顺序';
        upBtn.addEventListener('click', () => {
          [this.segments[idx - 1], this.segments[idx]] = [this.segments[idx], this.segments[idx - 1]];
          this.renderSegmentsUI();
        });
        ops.appendChild(upBtn);
      }

      if (idx < this.segments.length - 1) {
        const dnBtn = document.createElement('button');
        dnBtn.className = 'seg-op-btn';
        dnBtn.textContent = '›';
        dnBtn.title = '后移导出顺序';
        dnBtn.addEventListener('click', () => {
          [this.segments[idx], this.segments[idx + 1]] = [this.segments[idx + 1], this.segments[idx]];
          this.renderSegmentsUI();
        });
        ops.appendChild(dnBtn);
      }

      const delBtn = document.createElement('button');
      delBtn.className = 'seg-op-btn del';
      delBtn.textContent = '×';
      delBtn.title = '删除此片段';
      delBtn.addEventListener('click', () => {
        this.segments.splice(idx, 1);
        if (this.activeSegmentId === seg.id && this.segments.length > 0) {
          const next = this.segments[Math.min(idx, this.segments.length - 1)];
          this.activeSegmentId = next.id;
          this.inTime = next.startTime;
          this.outTime = next.endTime;
          this.timeline.setRange(this.inTime, this.outTime);
        }
        this.renderSegmentsUI();
      });
      ops.appendChild(delBtn);

      chip.appendChild(ops);
      listEl.appendChild(chip);
    });

    this.timeline.renderSavedSegments(this.segments, this.activeSegmentId, (seg) =>
      this.selectSegmentForEdit(seg)
    );
    this.updateExportButtonLabels();
    this.updateTimeDisplays();
    this.syncMpvBounds();
  }

  private updateExportButtonLabels(): void {
    const sameLabel = document.getElementById('same-export-label')!;
    const customLabel = document.getElementById('custom-export-label')!;

    let customTarget = '自定义文件夹';
    if (this.config.customExportDir) {
      const parts = this.config.customExportDir.replace(/[/\\]+$/, '').split(/[/\\]/);
      customTarget = parts[parts.length - 1] || this.config.customExportDir;
    }

    const targets = this.getTargetSegmentsForExport();
    const n = targets.length;

    if (this.segments.length <= 1 || n <= 1) {
      sameLabel.textContent = '导出至同文件夹';
      customLabel.textContent = this.config.customExportDir
        ? `导出至: ${customTarget}`
        : '导出至自定义文件夹';
      return;
    }

    if (this.multiBatchMode === 'separate') {
      sameLabel.textContent = `导出 ${n} 个文件至同文件夹`;
      customLabel.textContent = this.config.customExportDir
        ? `导出 ${n} 个至: ${customTarget}`
        : `导出 ${n} 个至自定义`;
    } else {
      sameLabel.textContent = `合并 ${n} 段至同文件夹`;
      customLabel.textContent = this.config.customExportDir
        ? `合并 ${n} 段至: ${customTarget}`
        : `合并 ${n} 段至自定义`;
    }
  }

  private estimateOutputSize(spanSec: number): string {
    if (!this.videoInfo || spanSec <= 0) return '--';

    if (this.exportMode === 'lossless') {
      const ratio = this.videoInfo.duration > 0 ? spanSec / this.videoInfo.duration : 0;
      const est = this.videoInfo.fileSize * ratio;
      return `约 ${formatBytes(est)}`;
    }

    const presetLimits: Record<string, number> = {
      limit_25mb: 23.5 * 1024 * 1024,
      limit_50mb: 47.5 * 1024 * 1024,
      limit_100mb: 95 * 1024 * 1024,
    };
    const limit = presetLimits[this.compressPreset];
    if (limit) {
      // Max bitrate capped at ~14 Mbps so short clips stay smaller than the ceiling
      const maxRateBytes = ((14_000 + 160) * 1000 / 8) * spanSec;
      const est = Math.min(limit, maxRateBytes);
      return `≤ ${formatBytes(est)}`;
    }

    const approxKbps = this.compressPreset === 'quality_720p' ? 3500 : 6500;
    return `约 ${formatBytes(((approxKbps * 1000) / 8) * spanSec)}`;
  }

  private updatePlayButton(): void {
    const slot = document.querySelector<HTMLElement>('#btn-play .icon-slot')!;
    setIconSlot(slot, this.paused ? 'play' : 'pause');
  }

  private async togglePlay(): Promise<void> {
    if (!this.videoInfo) return;
    if (this.paused && this.config.loopSelection) {
      if (this.currentTime < this.inTime || this.currentTime >= this.outTime - 0.1) {
        await this.seekTo(this.inTime, true);
      }
    }
    if (this.useMpv) {
      this.paused = !this.paused;
      this.updatePlayButton();
      await invoke('mpv_set_pause', { paused: this.paused });
    } else {
      if (this.fallbackVideo.paused) {
        void this.fallbackVideo.play();
      } else {
        this.fallbackVideo.pause();
      }
    }
  }

  private async seekTo(seconds: number, exact: boolean): Promise<void> {
    if (!this.videoInfo) return;
    const clamped = Math.max(0, Math.min(seconds, this.videoInfo.duration));
    this.currentTime = clamped;
    this.timeline.setCurrentTime(clamped);
    document.getElementById('time-current')!.textContent = formatTime(clamped);

    if (this.useMpv) {
      await invoke('mpv_seek', { seconds: clamped, exact });
    } else {
      this.fallbackVideo.currentTime = clamped;
    }
  }

  private async stepFrame(forward: boolean): Promise<void> {
    if (!this.videoInfo) return;
    if (this.useMpv) {
      await invoke('mpv_frame_step', { forward });
    } else {
      this.fallbackVideo.pause();
      const dt = 1 / Math.max(24, this.videoInfo.fps || 60);
      await this.seekTo(this.currentTime + (forward ? dt : -dt), true);
    }
  }

  private updateExportModeUI(): void {
    document.getElementById('mode-lossless')!.classList.toggle('active', this.exportMode === 'lossless');
    document.getElementById('mode-compress')!.classList.toggle('active', this.exportMode === 'compress');
    document
      .getElementById('compress-preset-wrap')!
      .classList.toggle('hidden', this.exportMode !== 'compress');
    this.updateTimeDisplays();
  }

  private updateCustomDirUI(): void {
    const btn = document.getElementById('btn-export-custom')!;
    const modalInput = document.getElementById('input-custom-dir') as HTMLInputElement;

    if (this.config.customExportDir) {
      btn.title = `一键导出至自定义文件夹：${this.config.customExportDir} (Ctrl+Shift+S)`;
      modalInput.value = this.config.customExportDir;
    } else {
      btn.title = '选择目标文件夹并导出 (Ctrl+Shift+S)';
      modalInput.value = '';
    }
    this.updateExportButtonLabels();
  }

  private async pickCustomDirectory(): Promise<string | null> {
    const picked = await openDialog({
      directory: true,
      multiple: false,
      title: '选择自定义导出文件夹',
      defaultPath: this.config.customExportDir ?? this.videoInfo?.dir ?? undefined,
    });
    if (typeof picked === 'string' && picked) {
      this.config.customExportDir = picked;
      this.updateCustomDirUI();
      await this.saveConfig();
      return picked;
    }
    return null;
  }

  private async triggerExport(target: 'same' | 'custom'): Promise<void> {
    if (!this.videoInfo || this.exporting) return;

    let outputDir = this.videoInfo.dir;
    if (target === 'custom') {
      if (this.config.customExportDir) {
        outputDir = this.config.customExportDir;
      } else {
        const picked = await this.pickCustomDirectory();
        if (!picked) return;
        outputDir = picked;
      }
    }

    const targetSegs = this.getTargetSegmentsForExport();
    if (targetSegs.length === 0) {
      this.showToast('error', '未勾选任何片段', '请至少勾选 1 个要导出的片段');
      return;
    }

    // Multi-segment export path (2+ checked segments)
    if (targetSegs.length >= 2) {
      this.exporting = true;
      document.getElementById('export-buttons-wrap')!.classList.add('hidden');
      document.getElementById('export-progress-wrap')!.classList.remove('hidden');
      document.getElementById('export-progress-fill')!.style.width = '2%';
      document.getElementById('export-progress-msg')!.textContent = '正在准备多段导出...';

      const batchMode: 'separate' | 'merge' = this.multiBatchMode;

      const multiReq: MultiExportRequest = {
        inputPath: this.videoInfo.path,
        outputDir,
        segments: targetSegs.map((s) => ({ startTime: s.startTime, endTime: s.endTime })),
        batchMode,
        transition: batchMode === 'merge' ? this.transition : 'none',
        transitionDuration: this.transitionDuration,
        mode: this.exportMode,
        compressPreset: this.compressPreset,
        audioMode: this.audioMode,
        audioTrackCount: this.videoInfo.audioTracks.length,
        videoHeight: this.videoInfo.height,
        videoFps: this.videoInfo.fps,
        preferNvenc: this.config.preferNvenc,
        copyToClipboard: this.config.autoCopyClipboard,
      };

      try {
        const res = await invoke<MultiExportResult>('export_multi_clips', { request: multiReq });
        const secStr = (res.elapsedMs / 1000).toFixed(2);
        const count = res.outputPaths.length;
        const clipNote = res.copiedToClipboard
          ? count > 1
            ? `已将全部 ${count} 个文件复制到剪贴板，可直接 Ctrl+V 发送！`
            : '已复制到剪贴板，可直接 Ctrl+V 发给朋友！'
          : res.clipboardError
            ? `剪贴板复制失败: ${res.clipboardError}`
            : '已保存到目标文件夹';

        const namesPreview =
          res.fileNames.length <= 2
            ? res.fileNames.join('、')
            : `${res.fileNames[0]} 等 ${res.fileNames.length} 个文件`;

        this.showToast(
          'success',
          `导出成功 (${formatBytes(res.totalSize)} · 耗时 ${secStr}s)`,
          `${namesPreview} · ${res.usedEncoder}\n${clipNote}`,
          [
            {
              label: '在文件夹中定位',
              onClick: () => void invoke('reveal_in_explorer', { path: res.outputPaths[0] }),
            },
            {
              label: count > 1 ? `复制全部 ${count} 个文件` : '复制文件',
              onClick: async () => {
                try {
                  await invoke('copy_files_to_clipboard', { paths: res.outputPaths });
                  this.showToast('success', '已复制到剪贴板', '现在可以直接 Ctrl+V 粘贴发送');
                } catch (e) {
                  this.showToast('error', '复制失败', String(e));
                }
              },
            },
          ]
        );
      } catch (err) {
        this.showToast('error', '多段导出未完成', String(err));
      } finally {
        this.exporting = false;
        document.getElementById('export-progress-wrap')!.classList.add('hidden');
        document.getElementById('export-buttons-wrap')!.classList.remove('hidden');
      }
      return;
    }

    // Single checked segment export
    const onlySeg = targetSegs[0];
    this.exporting = true;
    document.getElementById('export-buttons-wrap')!.classList.add('hidden');
    document.getElementById('export-progress-wrap')!.classList.remove('hidden');
    document.getElementById('export-progress-fill')!.style.width = '2%';
    document.getElementById('export-progress-msg')!.textContent = '正在准备导出...';

    const request: ExportRequest = {
      inputPath: this.videoInfo.path,
      outputDir,
      startTime: onlySeg.startTime,
      endTime: onlySeg.endTime,
      mode: this.exportMode,
      compressPreset: this.compressPreset,
      audioMode: this.audioMode,
      audioTrackCount: this.videoInfo.audioTracks.length,
      videoHeight: this.videoInfo.height,
      preferNvenc: this.config.preferNvenc,
      copyToClipboard: this.config.autoCopyClipboard,
    };

    try {
      const res = await invoke<ExportResult>('export_clip', { request });
      const secStr = (res.elapsedMs / 1000).toFixed(2);
      const clipNote = res.copiedToClipboard
        ? '已复制到剪贴板，可直接 Ctrl+V 发给朋友！'
        : res.clipboardError
          ? `剪贴板复制失败: ${res.clipboardError}`
          : '已保存到目标文件夹';

      this.showToast(
        'success',
        `导出成功 (${formatBytes(res.fileSize)} · 耗时 ${secStr}s)`,
        `${res.fileName} · ${res.usedEncoder}\n${clipNote}`,
        [
          {
            label: '在文件夹中定位',
            onClick: () => void invoke('reveal_in_explorer', { path: res.outputPath }),
          },
          {
            label: '复制文件',
            onClick: async () => {
              try {
                await invoke('copy_file_to_clipboard', { path: res.outputPath });
                this.showToast('success', '已复制到剪贴板', '现在可以直接 Ctrl+V 粘贴发送');
              } catch (e) {
                this.showToast('error', '复制失败', String(e));
              }
            },
          },
        ]
      );
    } catch (err) {
      this.showToast('error', '导出未完成', String(err));
    } finally {
      this.exporting = false;
      document.getElementById('export-progress-wrap')!.classList.add('hidden');
      document.getElementById('export-buttons-wrap')!.classList.remove('hidden');
    }
  }

  private showToast(
    kind: 'success' | 'error',
    title: string,
    sub: string,
    actions?: Array<{ label: string; onClick: () => void }>
  ): void {
    const container = document.getElementById('toast-container')!;
    const toast = document.createElement('div');
    toast.className = `toast ${kind}`;

    const titleEl = document.createElement('div');
    titleEl.className = 'toast-title';
    titleEl.textContent = title;
    toast.appendChild(titleEl);

    const subEl = document.createElement('div');
    subEl.className = 'toast-sub';
    subEl.style.whiteSpace = 'pre-line';
    subEl.textContent = sub;
    toast.appendChild(subEl);

    if (actions && actions.length > 0) {
      const actRow = document.createElement('div');
      actRow.className = 'toast-actions';
      for (const a of actions) {
        const b = document.createElement('button');
        b.className = 'toast-btn';
        b.textContent = a.label;
        b.addEventListener('click', a.onClick);
        actRow.appendChild(b);
      }
      toast.appendChild(actRow);
    }

    container.appendChild(toast);
    const timeout = kind === 'success' ? 6500 : 8000;
    window.setTimeout(() => {
      toast.remove();
    }, timeout);
  }

  private openSettingsModal(): void {
    this.modalOpen = true;
    this.syncMpvBounds();
    document.getElementById('settings-modal')!.classList.remove('hidden');
    void this.refreshContextMenuStatus();
  }

  private closeSettingsModal(): void {
    this.modalOpen = false;
    document.getElementById('settings-modal')!.classList.add('hidden');
    this.syncMpvBounds();
  }

  private async refreshContextMenuStatus(): Promise<void> {
    try {
      const st = await invoke<ContextMenuStatus>('get_context_menu_status');
      this.renderContextMenuStatus(st);
    } catch (e) {
      console.warn('get_context_menu_status failed:', e);
    }
  }

  private renderContextMenuStatus(st: ContextMenuStatus): void {
    const dot = document.getElementById('ctx-status-dot')!;
    dot.classList.toggle('active', st.classicInstalled || st.modernPackageInstalled);

    const classicBadge = document.getElementById('badge-classic-status')!;
    classicBadge.textContent = st.classicInstalled ? '已安装' : '未安装';
    classicBadge.classList.toggle('ok', st.classicInstalled);

    const pathNote = document.getElementById('classic-path-note')!;
    if (st.classicInstalled && st.classicExePath) {
      const mismatch = st.classicExePath.toLowerCase() !== st.currentExePath.toLowerCase();
      pathNote.textContent = mismatch
        ? `当前已注册路径与本程序位置不同（${st.classicExePath}），建议重新点击「一键安装」更新。`
        : `已绑定程序路径：${st.classicExePath}`;
    } else {
      pathNote.textContent = `安装后将绑定当前程序：${st.currentExePath}`;
    }

    const modernBadge = document.getElementById('badge-modern-status')!;
    modernBadge.textContent = st.modernPackageInstalled ? '已注册' : '未注册';
    modernBadge.classList.toggle('ok', st.modernPackageInstalled);

    const overrideTip = document.getElementById('win11-override-tip')!;
    overrideTip.classList.toggle('hidden', !st.win11ClassicOverrideActive);

    (document.getElementById('btn-install-modern') as HTMLButtonElement).disabled =
      !st.modernScriptAvailable;
    (document.getElementById('btn-uninstall-modern') as HTMLButtonElement).disabled =
      !st.modernPackageInstalled;
  }

  private bindUIEvents(): void {
    // Custom frameless titlebar controls
    const win = getCurrentWindow();
    const shell = document.getElementById('app')!;
    const iconMax = document.getElementById('icon-win-max')!;
    const iconRestore = document.getElementById('icon-win-restore')!;
    const btnMax = document.getElementById('btn-win-max')!;

    const syncMaxState = async () => {
      try {
        const maxed = await win.isMaximized();
        shell.classList.toggle('maximized', maxed);
        iconMax.classList.toggle('hidden', maxed);
        iconRestore.classList.toggle('hidden', !maxed);
        btnMax.title = maxed ? '向下还原' : '最大化';
      } catch {
        // ignore
      }
    };
    void syncMaxState();
    void win.onResized(() => {
      void syncMaxState();
      this.syncMpvBounds();
    });

    document.getElementById('btn-win-min')!.addEventListener('click', () => void win.minimize());
    btnMax.addEventListener('click', () => void win.toggleMaximize());
    document.getElementById('btn-win-close')!.addEventListener('click', () => void win.close());

    document.getElementById('titlebar')!.addEventListener('mousedown', (e) => {
      if (e.button !== 0) return;
      const el = e.target as HTMLElement | null;
      if (el && el.closest('button, input, select, a')) return;
      if (e.detail === 2) {
        void win.toggleMaximize();
      } else {
        void win.startDragging();
      }
    });

    document.getElementById('btn-open-file')!.addEventListener('click', () => void this.pickVideoFile());
    document.getElementById('btn-empty-open')!.addEventListener('click', () => void this.pickVideoFile());
    document.getElementById('btn-context-menu')!.addEventListener('click', () => this.openSettingsModal());
    document.getElementById('btn-empty-ctx')!.addEventListener('click', () => this.openSettingsModal());
    document.getElementById('btn-close-modal')!.addEventListener('click', () => this.closeSettingsModal());
    document.getElementById('settings-modal')!.addEventListener('click', (e) => {
      if (e.target === e.currentTarget) this.closeSettingsModal();
    });

    // Transport controls
    document.getElementById('btn-play')!.addEventListener('click', () => void this.togglePlay());
    document.getElementById('btn-back-1s')!.addEventListener('click', () => void this.seekTo(this.currentTime - 1, true));
    document.getElementById('btn-fwd-1s')!.addEventListener('click', () => void this.seekTo(this.currentTime + 1, true));
    document.getElementById('btn-prev-frame')!.addEventListener('click', () => void this.stepFrame(false));
    document.getElementById('btn-next-frame')!.addEventListener('click', () => void this.stepFrame(true));

    // Loop toggle
    document.getElementById('btn-loop')!.addEventListener('click', (e) => {
      this.config.loopSelection = !this.config.loopSelection;
      (e.currentTarget as HTMLElement).classList.toggle('active', this.config.loopSelection);
      void this.saveConfig();
    });

    // Volume & mute
    const volSlider = document.getElementById('volume-slider') as HTMLInputElement;
    volSlider.addEventListener('input', () => {
      this.volume = Number(volSlider.value);
      if (this.useMpv) {
        void invoke('mpv_set_volume', { volume: this.volume });
      } else {
        this.fallbackVideo.volume = this.volume / 100;
      }
    });

    document.getElementById('btn-mute')!.addEventListener('click', () => {
      this.muted = !this.muted;
      const slot = document.querySelector<HTMLElement>('#btn-mute .icon-slot')!;
      setIconSlot(slot, this.muted ? 'volume-x' : 'volume-2');
      if (this.useMpv) {
        void invoke('mpv_set_mute', { muted: this.muted });
      } else {
        this.fallbackVideo.muted = this.muted;
      }
    });

    // Quick In/Out, Split & Add Segment
    document.getElementById('btn-set-in')!.addEventListener('click', () => this.markInAtCurrent());
    document.getElementById('btn-set-out')!.addEventListener('click', () => this.markOutAtCurrent());
    document.getElementById('btn-split-segment')!.addEventListener('click', () => this.splitAtPlayhead());
    document.getElementById('btn-add-segment')!.addEventListener('click', () => this.addNewSegment());

    // Multi-segment panel controls
    document.getElementById('btn-seg-select-all')!.addEventListener('click', () => {
      const allChecked = this.segments.every((s) => s.selected);
      this.segments.forEach((s) => {
        s.selected = !allChecked;
      });
      this.renderSegmentsUI();
    });

    document.getElementById('btn-seg-reset')!.addEventListener('click', () => {
      if (!this.videoInfo) return;
      const id = this.nextSegmentId++;
      this.segments = [{ id, startTime: 0, endTime: this.videoInfo.duration, selected: true }];
      this.activeSegmentId = id;
      this.inTime = 0;
      this.outTime = this.videoInfo.duration;
      this.timeline.setRange(this.inTime, this.outTime);
      this.renderSegmentsUI();
    });

    document.getElementById('batch-separate')!.addEventListener('click', () => {
      this.multiBatchMode = 'separate';
      this.renderSegmentsUI();
    });

    document.getElementById('batch-merge')!.addEventListener('click', () => {
      this.multiBatchMode = 'merge';
      this.renderSegmentsUI();
    });

    const transSel = document.getElementById('transition-select') as HTMLSelectElement;
    transSel.addEventListener('change', () => {
      this.transition = transSel.value as TransitionType;
      this.renderSegmentsUI();
    });

    const transDurSel = document.getElementById('transition-duration') as HTMLSelectElement;
    transDurSel.addEventListener('change', () => {
      this.transitionDuration = parseFloat(transDurSel.value) || 0.5;
      this.updateTimeDisplays();
    });

    document.querySelectorAll<HTMLButtonElement>('.quick-tail').forEach((btn) => {
      btn.addEventListener('click', () => {
        if (!this.videoInfo) return;
        const tail = Number(btn.dataset.tail || '30');
        const nextIn = Math.max(0, this.videoInfo.duration - tail);
        this.timeline.setRange(nextIn, this.videoInfo.duration);
        this.syncActiveSegmentRange(nextIn, this.videoInfo.duration);
        void this.seekTo(nextIn, true);
      });
    });

    document.getElementById('btn-select-all')!.addEventListener('click', () => {
      if (!this.videoInfo) return;
      this.timeline.setRange(0, this.videoInfo.duration);
      this.syncActiveSegmentRange(0, this.videoInfo.duration);
    });

    // Audio track switching (live preview + export)
    const audioSel = document.getElementById('audio-mode-select') as HTMLSelectElement;
    audioSel.addEventListener('change', () => {
      this.audioMode = audioSel.value;
      if (this.useMpv && this.videoInfo) {
        void invoke('mpv_set_audio_mode', {
          audioMode: this.audioMode,
          audioTrackCount: this.videoInfo.audioTracks.length,
        });
      }
    });

    // Export mode & presets
    document.getElementById('mode-lossless')!.addEventListener('click', () => {
      this.exportMode = 'lossless';
      this.config.defaultExportMode = 'lossless';
      this.updateExportModeUI();
      void this.saveConfig();
    });

    document.getElementById('mode-compress')!.addEventListener('click', () => {
      this.exportMode = 'compress';
      this.config.defaultExportMode = 'compress';
      this.updateExportModeUI();
      void this.saveConfig();
    });

    const presetSel = document.getElementById('compress-preset-select') as HTMLSelectElement;
    presetSel.addEventListener('change', () => {
      this.compressPreset = presetSel.value;
      this.config.defaultCompressPreset = this.compressPreset;
      this.updateTimeDisplays();
      void this.saveConfig();
    });

    const chkCopy = document.getElementById('chk-auto-copy') as HTMLInputElement;
    chkCopy.addEventListener('change', () => {
      this.config.autoCopyClipboard = chkCopy.checked;
      void this.saveConfig();
    });

    const chkNvenc = document.getElementById('chk-prefer-nvenc') as HTMLInputElement;
    chkNvenc.addEventListener('change', () => {
      this.config.preferNvenc = chkNvenc.checked;
      void this.saveConfig();
    });

    // Export buttons
    document.getElementById('btn-export-same')!.addEventListener('click', () => void this.triggerExport('same'));
    document.getElementById('btn-export-custom')!.addEventListener('click', () => void this.triggerExport('custom'));
    document.getElementById('btn-pick-custom-dir')!.addEventListener('click', () => void this.pickCustomDirectory());
    document.getElementById('btn-cancel-export')!.addEventListener('click', () => void invoke('cancel_export'));

    // Settings modal buttons
    document.getElementById('btn-modal-pick-dir')!.addEventListener('click', () => void this.pickCustomDirectory());
    document.getElementById('btn-modal-clear-dir')!.addEventListener('click', () => {
      this.config.customExportDir = null;
      this.updateCustomDirUI();
      void this.saveConfig();
    });

    document.getElementById('btn-install-classic')!.addEventListener('click', async () => {
      try {
        const st = await invoke<ContextMenuStatus>('install_classic_context_menu');
        this.renderContextMenuStatus(st);
        this.showToast('success', '右键菜单安装成功', '现在可在文件夹中右键任意视频选择「快速裁切视频」');
      } catch (e) {
        this.showToast('error', '安装失败', String(e));
      }
    });

    document.getElementById('btn-uninstall-classic')!.addEventListener('click', async () => {
      try {
        const st = await invoke<ContextMenuStatus>('uninstall_classic_context_menu');
        this.renderContextMenuStatus(st);
        this.showToast('success', '已卸载经典右键菜单', '已清理当前用户注册表项');
      } catch (e) {
        this.showToast('error', '卸载失败', String(e));
      }
    });

    document.getElementById('btn-install-modern')!.addEventListener('click', async () => {
      try {
        this.showToast('success', '正在注册 Win11 一级右键菜单...', '请稍候片刻');
        const st = await invoke<ContextMenuStatus>('install_win11_modern_context_menu');
        this.renderContextMenuStatus(st);
        this.showToast('success', 'Win11 新版一级右键菜单已注册', '如未立即刷新可重启资源管理器');
      } catch (e) {
        this.showToast('error', '注册 Win11 新版菜单失败', String(e));
      }
    });

    document.getElementById('btn-uninstall-modern')!.addEventListener('click', async () => {
      try {
        const st = await invoke<ContextMenuStatus>('uninstall_win11_modern_context_menu');
        this.renderContextMenuStatus(st);
        this.showToast('success', '已移除 Win11 新版菜单扩展', '');
      } catch (e) {
        this.showToast('error', '移除失败', String(e));
      }
    });
  }

  private markInAtCurrent(): void {
    if (!this.videoInfo) return;
    const minSpan = Math.min(0.2, this.videoInfo.duration);
    const nextIn = Math.max(0, Math.min(this.currentTime, this.outTime - minSpan));
    this.timeline.setRange(nextIn, this.outTime);
    this.syncActiveSegmentRange(nextIn, this.outTime);
  }

  private markOutAtCurrent(): void {
    if (!this.videoInfo) return;
    const minSpan = Math.min(0.2, this.videoInfo.duration);
    const nextOut = Math.min(this.videoInfo.duration, Math.max(this.currentTime, this.inTime + minSpan));
    this.timeline.setRange(this.inTime, nextOut);
    this.syncActiveSegmentRange(this.inTime, nextOut);
  }

  private bindKeyboardShortcuts(): void {
    window.addEventListener('keydown', (e) => {
      const target = e.target as HTMLElement | null;
      if (target && (target.tagName === 'INPUT' || target.tagName === 'SELECT')) {
        if (e.key === 'Escape' && this.modalOpen) {
          this.closeSettingsModal();
        }
        return;
      }

      if (e.key === 'Escape' && this.modalOpen) {
        this.closeSettingsModal();
        return;
      }

      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'o') {
        e.preventDefault();
        void this.pickVideoFile();
        return;
      }

      if (!this.videoInfo || this.modalOpen) return;

      if (e.code === 'Space') {
        e.preventDefault();
        void this.togglePlay();
      } else if (e.key === 'ArrowLeft') {
        e.preventDefault();
        const delta = e.shiftKey ? 5 : 1;
        void this.seekTo(this.currentTime - delta, true);
      } else if (e.key === 'ArrowRight') {
        e.preventDefault();
        const delta = e.shiftKey ? 5 : 1;
        void this.seekTo(this.currentTime + delta, true);
      } else if (e.key === ',') {
        e.preventDefault();
        void this.stepFrame(false);
      } else if (e.key === '.') {
        e.preventDefault();
        void this.stepFrame(true);
      } else if (e.key.toLowerCase() === 'i') {
        e.preventDefault();
        this.markInAtCurrent();
      } else if (e.key.toLowerCase() === 'o') {
        e.preventDefault();
        this.markOutAtCurrent();
      } else if (e.key.toLowerCase() === 'b') {
        e.preventDefault();
        this.splitAtPlayhead();
      } else if (e.key.toLowerCase() === 'a') {
        e.preventDefault();
        this.addNewSegment();
      } else if (e.key.toLowerCase() === 'm') {
        e.preventDefault();
        document.getElementById('btn-mute')!.click();
      } else if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 's') {
        e.preventDefault();
        void this.triggerExport(e.shiftKey ? 'custom' : 'same');
      }
    });
  }
}

const app = new QuickVideoSlicerApp();
void app.boot();
