export interface AudioTrackInfo {
  streamIndex: number;
  audioIndex: number;
  codec: string;
  channels: number;
  sampleRate: string;
  bitrate: number;
  title: string;
}

export interface VideoInfo {
  path: string;
  fileName: string;
  dir: string;
  duration: number;
  fileSize: number;
  videoCodec: string;
  width: number;
  height: number;
  fps: number;
  bitrate: number;
  audioTracks: AudioTrackInfo[];
  hasNvenc: boolean;
}

export interface ThumbnailFrame {
  time: number;
  dataUrl: string;
}

export interface AppConfig {
  customExportDir: string | null;
  autoCopyClipboard: boolean;
  loopSelection: boolean;
  defaultExportMode: 'lossless' | 'compress';
  defaultCompressPreset: string;
  preferNvenc: boolean;
}

export interface MpvStatus {
  available: boolean;
  initialized: boolean;
  message: string;
}

export interface PlayerStateEvent {
  currentTime: number;
  duration: number;
  paused: boolean;
  eof: boolean;
}

export interface ExportRequest {
  inputPath: string;
  outputDir: string;
  startTime: number;
  endTime: number;
  mode: 'lossless' | 'compress';
  compressPreset: string;
  audioMode: string;
  audioTrackCount: number;
  videoHeight: number;
  preferNvenc: boolean;
  copyToClipboard: boolean;
}

export interface ExportProgressEvent {
  percent: number;
  message: string;
}

export interface ExportResult {
  outputPath: string;
  fileName: string;
  fileSize: number;
  elapsedMs: number;
  usedEncoder: string;
  copiedToClipboard: boolean;
  clipboardError: string | null;
}

export interface ClipSegmentItem {
  id: number;
  startTime: number;
  endTime: number;
  selected: boolean;
}

export type MultiBatchMode = 'separate' | 'merge';

export type TransitionType = 'none' | 'fade' | 'fadeblack' | 'slideleft' | 'wipeleft' | 'dissolve';

export interface MultiExportRequest {
  inputPath: string;
  outputDir: string;
  segments: Array<{ startTime: number; endTime: number }>;
  batchMode: 'separate' | 'merge';
  transition: TransitionType;
  transitionDuration: number;
  mode: 'lossless' | 'compress';
  compressPreset: string;
  audioMode: string;
  audioTrackCount: number;
  videoHeight: number;
  videoFps: number;
  preferNvenc: boolean;
  copyToClipboard: boolean;
}

export interface MultiExportResult {
  outputPaths: string[];
  fileNames: string[];
  totalSize: number;
  elapsedMs: number;
  usedEncoder: string;
  copiedToClipboard: boolean;
  clipboardError: string | null;
}

export interface ContextMenuStatus {
  classicInstalled: boolean;
  classicExePath: string | null;
  currentExePath: string;
  modernPackageInstalled: boolean;
  modernScriptAvailable: boolean;
  win11ClassicOverrideActive: boolean;
}
