import { convertFileSrc, invoke } from "@tauri-apps/api/core";

export type CredentialStatus = "missing" | "configured";
export type MediaType = "image" | "video" | "audio";
export type AssetType = MediaType;
export type VisualKind = "unknown" | "still" | "animation" | "video" | "audio";
export type EmbeddingTransform =
  | "unknown"
  | "original"
  | "still_image_transcode"
  | "animation_transcode"
  | "video_transcode"
  | "video_clip"
  | "audio_transcode"
  | "audio_clip";
export type IndexStatus =
  | "pending"
  | "extracting"
  | "embedding_content"
  | "embedding_metadata"
  | "ready"
  | "partial"
  | "failed";

export interface AppStatus {
  credentialStatus: CredentialStatus;
  embeddingDimensionOptions: number[];
  embeddingDimensions: number;
  mediaCount: number;
  mediaRuntime: MediaRuntimeInfo;
  model: string;
  sourceCount: number;
  supportedAssetTypes?: AssetType[];
  supportedAudioFormats?: string[];
}

export interface MediaRuntimeInfo {
  available: boolean;
  license: string | null;
  origin: "bundled" | "override" | "system" | null;
  version: string | null;
}

export interface EmbeddingDimensionChange {
  embeddingDimensions: number;
  previousDimensions: number;
  reindexRequired: boolean;
}

export interface ApiUsageTotals {
  estimatedCostUsd: number;
  requestCount: number;
  tokenCount: number;
}

export interface ApiUsageSummary {
  allTime: ApiUsageTotals;
  thisMonth: ApiUsageTotals;
  today: ApiUsageTotals;
  trackedSince: string | null;
}

export interface Source {
  availability: "online" | "offline" | "degraded";
  createdAt: string;
  id: string;
  lastMonitorError: string | null;
  lastReconciledAt: string | null;
  lastScannedAt: string | null;
  name: string;
  rootPath: string;
}

export interface MediaSummary {
  album?: string | null;
  artist?: string | null;
  availability: "available" | "missing" | "unreadable" | "unsupported";
  capturedAt: string | null;
  durationSeconds: number | null;
  embeddingDurationSeconds: number | null;
  embeddingMimeType: string | null;
  embeddingTransform: EmbeddingTransform;
  embeddingTruncated: boolean;
  filename: string;
  frameCount: number | null;
  height: number | null;
  id: string;
  indexError: string | null;
  indexStatus: IndexStatus;
  mediaType: MediaType;
  mimeType: string;
  missingSince: string | null;
  previewUrl: string | null;
  relativePath: string;
  sourceFormat: string;
  sourceId: string;
  thumbnailUrl: string | null;
  title?: string | null;
  visualKind: VisualKind;
  width: number | null;
}

export interface MediaDetail extends MediaSummary {
  camera: string | null;
  contentHash: string;
  fileSize: number;
  latitude: number | null;
  longitude: number | null;
  modifiedAt: string;
}

export interface Page<T> {
  items: T[];
  limit: number;
  offset: number;
  total: number;
}

export interface Operation {
  completedItems: number;
  currentPath: string | null;
  error: string | null;
  failedItems: number;
  finishedAt: string | null;
  id: string;
  kind: string;
  sourceId: string | null;
  startedAt: string;
  status: "running" | "completed" | "failed" | "canceled" | "interrupted";
  totalItems: number;
}

export interface EmbeddingBatchJob {
  dimensions: number;
  displayName: string;
  id: string;
  lastError: string | null;
  mode: "inline" | "jsonl";
  model: string;
  providerJobName: string | null;
  requestCount: number;
  state:
    | "preparing"
    | "submitting"
    | "submitted"
    | "running"
    | "succeeded"
    | "importing"
    | "completed"
    | "uncertain"
    | "failed"
    | "canceled"
    | "expired";
}

export interface SearchResult {
  contentRank: number | null;
  fusedScore: number;
  item: MediaSummary;
  matches?: SearchMatch[];
  metadataRank: number | null;
  rank: number;
}

export interface SearchMatch {
  embeddingUnitId: string;
  endMs: number | null;
  kind: "content" | "metadata";
  rank: number;
  representation: "visual" | "audio" | "file_metadata" | "transcript" | "ocr";
  startMs: number | null;
}

export interface EmbeddingUnitSummary {
  endMs: number | null;
  id: string;
  kind: "content" | "metadata";
  lastError: string | null;
  modality: "image" | "video" | "audio" | "text" | "document";
  ordinal: number;
  representation: "visual" | "audio" | "file_metadata" | "transcript" | "ocr";
  scope: "whole_file" | "temporal" | "page" | "region";
  sourceRole: "original" | "extracted_video_audio";
  startMs: number | null;
  status: "pending" | "preparing" | "embedding" | "ready" | "failed";
}

export interface MediaIndexingDetail {
  coverage: {
    required: number;
    ready: number;
    pending: number;
    failed: number;
  };
  mediaId: string;
  units: EmbeddingUnitSummary[];
}

export interface SearchResponse {
  incomplete: boolean;
  query: string;
  results: SearchResult[];
}

export interface AssetSearchResponse {
  incomplete: boolean;
  query: string;
  results: Array<Omit<SearchResult, "item"> & { asset: MediaSummary }>;
}

export interface RecallError {
  code: string;
  message: string;
  retryable: boolean;
  title: string;
}

export const api = {
  status: () => invoke<AppStatus>("get_app_status"),
  setEmbeddingDimensions: (dimensions: number) =>
    invoke<EmbeddingDimensionChange>("set_embedding_dimensions", {
      input: { dimensions },
    }),
  saveGemini: (apiKey: string) =>
    invoke<CredentialStatus>("save_gemini_settings", { input: { apiKey } }),
  testGemini: () => invoke<CredentialStatus>("test_gemini_connection"),
  removeGemini: () => invoke<CredentialStatus>("remove_gemini_settings"),
  chooseFolder: () => invoke<string | null>("choose_source_folder"),
  addSource: (path: string) => invoke<Source>("add_source", { path }),
  sources: () => invoke<Source[]>("list_sources"),
  removeSource: (sourceId: string) =>
    invoke<void>("remove_source", { sourceId }),
  scanSource: (sourceId: string) =>
    invoke<Operation>("scan_source", { sourceId }),
  cancelOperation: (operationId: string) =>
    invoke<void>("cancel_operation", { operationId }),
  retryOperation: (operationId: string) =>
    invoke<Operation>("retry_failed_items", { operationId }),
  operations: () => invoke<Operation[]>("list_recent_operations"),
  embeddingBatches: () => invoke<EmbeddingBatchJob[]>("list_embedding_batches"),
  apiUsage: () => invoke<ApiUsageSummary>("get_api_usage"),
  media: (sourceId?: string, mediaType?: MediaType, offset = 0, limit = 100) =>
    invoke<Page<MediaSummary>>("list_media", {
      input: {
        sourceId: sourceId ?? null,
        mediaType: mediaType ?? null,
        offset,
        limit,
      },
    }),
  missingMedia: (
    sourceId?: string,
    mediaType?: MediaType,
    offset = 0,
    limit = 100
  ) =>
    invoke<Page<MediaSummary>>("list_missing_media", {
      input: {
        sourceId: sourceId ?? null,
        mediaType: mediaType ?? null,
        offset,
        limit,
      },
    }),
  assets: (sourceId?: string, assetType?: AssetType) =>
    invoke<Page<MediaSummary>>("list_assets", {
      input: {
        sourceId: sourceId ?? null,
        assetType: assetType ?? null,
        offset: 0,
        limit: 500,
      },
    }),
  mediaDetail: (mediaId: string) =>
    invoke<MediaDetail>("get_media", { mediaId }),
  assetDetail: (assetId: string) =>
    invoke<MediaDetail>("get_asset", { assetId }),
  assetIndexing: (assetId: string) =>
    invoke<MediaIndexingDetail>("get_asset_indexing", { assetId }),
  assetDisplayPath: (assetId: string) =>
    invoke<string>("get_asset_display_path", { assetId }),
  openAsset: (assetId: string) => invoke<void>("open_asset", { assetId }),
  revealAsset: (assetId: string) => invoke<void>("reveal_asset", { assetId }),
  reindexAsset: (assetId: string) =>
    invoke<Operation>("reindex_asset", { assetId }),
  mediaAssetPath: (mediaId: string) =>
    invoke<string>("get_media_asset_path", { mediaId }),
  search: (query: string, mediaType?: MediaType) =>
    invoke<SearchResponse>("search_media", {
      input: { query, mediaType: mediaType ?? null, limit: 60 },
    }),
  searchAssets: (query: string, assetType?: AssetType) =>
    invoke<AssetSearchResponse>("search_assets", {
      input: { query, assetType: assetType ?? null, limit: 60 },
    }),
  openOriginal: (mediaId: string) => invoke<void>("open_original", { mediaId }),
  revealOriginal: (mediaId: string) =>
    invoke<void>("reveal_original", { mediaId }),
  copyOriginalFile: (mediaId: string) =>
    invoke<string>("copy_original_file", { mediaId }),
  copyOriginalPath: (mediaId: string) =>
    invoke<void>("copy_original_path", { mediaId }),
};

export function thumbnailSource(path: string | null): string | null {
  return path ? convertFileSrc(path) : null;
}

export function errorMessage(error: unknown): string {
  if (typeof error === "string") {
    return error;
  }
  if (error && typeof error === "object" && "message" in error) {
    return String(error.message);
  }
  return "Something went wrong.";
}
