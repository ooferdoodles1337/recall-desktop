import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import type { ReactNode } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type {
  IndexFailure,
  MediaSummary,
  Operation,
  Source,
} from "@/lib/recall-api";
import { HomePage } from "./home";

const ADD_FOLDER = /add folder/i;
const BATCH_STATUS = /512 items · JSONL · running/i;
const CANCEL_INDEXING = /cancel indexing/i;
const EPISODE_FILE = /episode\.flac/i;
const FAILURE_ATTEMPTS = /49 attempts/i;
const MISSING_MEDIA = /missing/i;
const RIVER_FILE = /river\.jpg/i;
const SEARCH_MEDIA = /search your media/i;

const mocks = vi.hoisted(() => ({
  addSource: vi.fn(),
  apiUsage: vi.fn(),
  cancelOperation: vi.fn(),
  chooseFolder: vi.fn(),
  copyOriginalFile: vi.fn(),
  copyOriginalPath: vi.fn(),
  createGroup: vi.fn(),
  embeddingBatches: vi.fn(),
  failures: vi.fn(),
  media: vi.fn(),
  missingMedia: vi.fn(),
  openOriginal: vi.fn(),
  operations: vi.fn(),
  listeners: new Map<string, (event: { payload: unknown }) => void>(),
  removeGemini: vi.fn(),
  removeSource: vi.fn(),
  revealOriginal: vi.fn(),
  retryOperation: vi.fn(),
  retryFailures: vi.fn(),
  groups: vi.fn(),
  queue: vi.fn(),
  saveMediaNote: vi.fn(),
  setLanePaused: vi.fn(),
  saveGemini: vi.fn(),
  scanSource: vi.fn(),
  search: vi.fn(),
  setEmbeddingDimensions: vi.fn(),
  sources: vi.fn(),
  status: vi.fn(),
  testGemini: vi.fn(),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(
    (name: string, callback: (event: { payload: unknown }) => void) => {
      mocks.listeners.set(name, callback);
      return Promise.resolve(() => mocks.listeners.delete(name));
    }
  ),
}));

vi.mock("@/lib/recall-api", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/lib/recall-api")>();
  return {
    ...actual,
    api: mocks,
    thumbnailSource: (path: string | null) => path,
  };
});

const source: Source = {
  availability: "online",
  createdAt: "2026-07-16T00:00:00Z",
  id: "source-1",
  lastScannedAt: null,
  lastReconciledAt: null,
  lastMonitorError: null,
  name: "Pictures",
  rootPath: "C:\\Pictures",
  watchActive: true,
  indexingPaused: false,
  indexingPriority: 0,
};

const item: MediaSummary = {
  availability: "available",
  capturedAt: "2026-07-16T12:00:00Z",
  durationSeconds: null,
  embeddingDurationSeconds: null,
  embeddingMimeType: "image/jpeg",
  embeddingTransform: "original",
  embeddingTruncated: false,
  filename: "river.jpg",
  frameCount: 1,
  height: 600,
  id: "media-1",
  indexError: null,
  indexStatus: "ready",
  missingSince: null,
  mediaType: "image",
  mimeType: "image/jpeg",
  previewUrl: null,
  relativePath: "river.jpg",
  sourceFormat: "jpeg",
  sourceId: source.id,
  thumbnailUrl: "asset://thumbnail.jpg",
  width: 800,
  visualKind: "still",
  inScope: true,
  userNote: "",
  noteEmbeddingState: "current",
};

const secondItem: MediaSummary = {
  ...item,
  filename: "forest.jpg",
  id: "media-2",
  relativePath: "forest.jpg",
};

const emptyFileFailure: IndexFailure = {
  category: "unreadable_file",
  diagnosticCode: "empty_file",
  error: "File is empty (0 bytes)",
  fileSize: 0,
  firstSeenAt: "2026-07-29T15:22:39Z",
  id: "failure-1",
  lastSeenAt: "2026-07-30T03:20:08Z",
  mediaId: item.id,
  occurrenceCount: 49,
  relativePath: "river.jpg",
  resolution: null,
  resolvedAt: null,
  retryable: false,
  sourceId: source.id,
  sourceName: source.name,
  stage: "local",
};

function wrapper() {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  });
  return function TestProvider({ children }: { children: ReactNode }) {
    return (
      <QueryClientProvider client={client}>{children}</QueryClientProvider>
    );
  };
}

beforeEach(() => {
  vi.clearAllMocks();
  mocks.listeners.clear();
  mocks.status.mockResolvedValue({
    credentialStatus: "configured",
    embeddingDimensionOptions: [768, 1536, 3072],
    embeddingDimensions: 768,
    mediaCount: 0,
    model: "gemini-embedding-2",
    sourceCount: 0,
  });
  mocks.sources.mockResolvedValue([]);
  mocks.groups.mockResolvedValue([]);
  mocks.failures.mockResolvedValue([]);
  mocks.queue.mockResolvedValue({
    activeIssueCount: 0,
    local: {
      paused: false,
      queued: 0,
      active: 0,
      completed: 0,
      skipped: 0,
      failed: 0,
    },
    embedding: {
      paused: false,
      queued: 0,
      active: 0,
      completed: 0,
      skipped: 0,
      failed: 0,
    },
    sources: [],
  });
  mocks.retryFailures.mockResolvedValue([]);
  mocks.apiUsage.mockResolvedValue({
    allTime: {
      estimatedCostUsd: 1.25,
      requestCount: 240,
      tokenCount: 1_200_000,
    },
    thisMonth: {
      estimatedCostUsd: 0.42,
      requestCount: 80,
      tokenCount: 400_000,
    },
    today: {
      estimatedCostUsd: 0.03,
      requestCount: 6,
      tokenCount: 30_000,
    },
    trackedSince: "2026-07-01T00:00:00Z",
  });
  mocks.operations.mockResolvedValue([]);
  mocks.embeddingBatches.mockResolvedValue([]);
  mocks.media.mockResolvedValue({ items: [], limit: 500, offset: 0, total: 0 });
  mocks.missingMedia.mockResolvedValue({
    items: [],
    limit: 500,
    offset: 0,
    total: 0,
  });
  mocks.search.mockResolvedValue({ incomplete: false, query: "", results: [] });
  mocks.chooseFolder.mockResolvedValue(null);
  mocks.copyOriginalFile.mockResolvedValue("river.jpg");
  mocks.copyOriginalPath.mockResolvedValue(undefined);
  mocks.openOriginal.mockResolvedValue(undefined);
  mocks.revealOriginal.mockResolvedValue(undefined);
  mocks.setEmbeddingDimensions.mockResolvedValue({
    embeddingDimensions: 1536,
    previousDimensions: 768,
    reindexRequired: true,
  });
});

describe("Recall workspace", () => {
  it("waits for credential status before deciding whether setup is required", async () => {
    let resolveStatus!: (
      status: Awaited<ReturnType<typeof mocks.status>>
    ) => void;
    mocks.status.mockReturnValue(
      new Promise((resolve) => {
        resolveStatus = resolve;
      })
    );

    render(<HomePage />, { wrapper: wrapper() });

    expect(screen.queryByRole("dialog")).toBeNull();

    act(() => {
      resolveStatus({
        credentialStatus: "configured",
        embeddingDimensionOptions: [768, 1536, 3072],
        embeddingDimensions: 768,
        mediaCount: 0,
        model: "gemini-embedding-2",
        sourceCount: 0,
      });
    });

    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  });

  it("allows local cataloging when credentials are missing", async () => {
    mocks.status.mockResolvedValue({
      credentialStatus: "missing",
      embeddingDimensionOptions: [768, 1536, 3072],
      embeddingDimensions: 768,
      mediaCount: 0,
      model: "gemini-embedding-2",
      sourceCount: 0,
    });
    render(<HomePage />, { wrapper: wrapper() });
    expect(
      await screen.findByRole("button", { name: ADD_FOLDER })
    ).toBeEnabled();
    expect(screen.getByRole("textbox", { name: SEARCH_MEDIA })).toBeDisabled();
  });

  it("persists the selected embedding dimension", async () => {
    render(<HomePage />, { wrapper: wrapper() });
    fireEvent.click(await screen.findByRole("button", { name: "Settings" }));
    fireEvent.change(
      screen.getByRole("combobox", { name: "Embedding dimensions" }),
      { target: { value: "1536" } }
    );
    fireEvent.click(screen.getByRole("button", { name: "Apply vector size" }));
    await waitFor(() =>
      expect(mocks.setEmbeddingDimensions).toHaveBeenCalledWith(1536)
    );
  });

  it("shows locally tracked API spend in the Usage settings tab", async () => {
    render(<HomePage />, { wrapper: wrapper() });
    fireEvent.click(await screen.findByRole("button", { name: "Settings" }));
    fireEvent.click(screen.getByRole("tab", { name: "Usage" }));

    expect(await screen.findByText("$0.42")).toBeVisible();
    expect(screen.getByText("80")).toBeVisible();
    expect(mocks.apiUsage).toHaveBeenCalledOnce();
  });

  it("adds the folder selected by the native picker and starts scanning", async () => {
    mocks.chooseFolder.mockResolvedValue(source.rootPath);
    mocks.addSource.mockResolvedValue(source);
    mocks.scanSource.mockResolvedValue({ id: "operation-1" });
    render(<HomePage />, { wrapper: wrapper() });
    await waitFor(() =>
      expect(
        screen
          .getAllByRole("button", { name: ADD_FOLDER })
          .some((button) => !button.hasAttribute("disabled"))
      ).toBe(true)
    );
    const addButton = screen
      .getAllByRole("button", { name: ADD_FOLDER })
      .find((button) => !button.hasAttribute("disabled"));
    fireEvent.click(addButton as HTMLButtonElement);
    await waitFor(() =>
      expect(mocks.addSource).toHaveBeenCalledWith(source.rootPath)
    );
    expect(mocks.scanSource).toHaveBeenCalledWith(source.id);
  });

  it("renders operation progress and cancellation", async () => {
    const operation: Operation = {
      completedItems: 12,
      currentPath: "trip\\river.jpg",
      error: null,
      failedItems: 1,
      finishedAt: null,
      id: "operation-1",
      kind: "scan",
      sourceId: source.id,
      startedAt: "2026-07-16T00:00:00Z",
      status: "running",
      totalItems: 20,
    };
    mocks.operations.mockResolvedValue([operation]);
    render(<HomePage />, { wrapper: wrapper() });
    expect(await screen.findByText("12/20 · 1 failed")).toBeVisible();
    fireEvent.click(screen.getByRole("button", { name: CANCEL_INDEXING }));
    await waitFor(() =>
      expect(mocks.cancelOperation).toHaveBeenCalledWith(operation.id)
    );
  });

  it("lists diagnosed issues and retries only the selected failures", async () => {
    mocks.sources.mockResolvedValue([source]);
    mocks.failures.mockResolvedValue([emptyFileFailure]);
    render(<HomePage />, { wrapper: wrapper() });

    fireEvent.click(await screen.findByRole("button", { name: "Issues" }));
    expect(
      await screen.findByRole("heading", { name: "Issues" })
    ).toBeVisible();
    expect(screen.getByText("Empty file")).toBeVisible();
    expect(screen.getByText(FAILURE_ATTEMPTS)).toBeVisible();

    fireEvent.click(screen.getByRole("checkbox", { name: "Select river.jpg" }));
    fireEvent.click(screen.getByRole("button", { name: "Retry selected" }));
    await waitFor(() =>
      expect(mocks.retryFailures).toHaveBeenCalledWith([emptyFileFailure.id])
    );
  });

  it("shows durable background embedding batch progress", async () => {
    mocks.embeddingBatches.mockResolvedValue([
      {
        id: "batch-1",
        providerJobName: "batches/provider-1",
        displayName: "recall-embedding-batch-1",
        mode: "jsonl",
        state: "running",
        model: "gemini-embedding-2",
        dimensions: 768,
        requestCount: 512,
        lastError: null,
      },
    ]);
    render(<HomePage />, { wrapper: wrapper() });
    expect(
      await screen.findByText("Finishing embeddings in the background")
    ).toBeVisible();
    expect(screen.getByText(BATCH_STATUS)).toBeVisible();
    expect(screen.getByText("Safe to close and resume later")).toBeVisible();
  });

  it("adds progressively indexed items after catalog events", async () => {
    mocks.media
      .mockResolvedValueOnce({ items: [], limit: 500, offset: 0, total: 0 })
      .mockResolvedValue({ items: [item], limit: 500, offset: 0, total: 1 });
    render(<HomePage />, { wrapper: wrapper() });
    expect(
      await screen.findByText("Add your first media folder")
    ).toBeVisible();
    await waitFor(() =>
      expect(mocks.listeners.has("catalog://item-ready")).toBe(true)
    );

    act(() => {
      mocks.listeners.get("catalog://item-ready")?.({ payload: item.id });
    });

    expect(
      await screen.findByRole("button", { name: RIVER_FILE }, { timeout: 2000 })
    ).toBeVisible();
    expect(mocks.media).toHaveBeenCalledTimes(2);
  });
  it("loads library media in pages", async () => {
    mocks.media.mockImplementation(
      (
        _sourceId: string | undefined,
        _mediaType: string | undefined,
        offset = 0,
        limit = 100
      ) =>
        Promise.resolve({
          items: offset === 0 ? [item] : [secondItem],
          limit,
          offset,
          total: 2,
        })
    );
    render(<HomePage />, { wrapper: wrapper() });

    expect(await screen.findByText("river.jpg")).toBeVisible();
    expect(screen.queryByText("forest.jpg")).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Load more" }));
    expect(await screen.findByText("forest.jpg")).toBeVisible();
    expect(mocks.media).toHaveBeenNthCalledWith(
      2,
      undefined,
      undefined,
      1,
      100,
      undefined
    );
  });

  it("keeps externally deleted items in the Missing collection", async () => {
    const missing = {
      ...item,
      availability: "missing" as const,
      missingSince: "2026-07-17T00:00:00Z",
    };
    mocks.missingMedia.mockResolvedValue({
      items: [missing],
      limit: 500,
      offset: 0,
      total: 1,
    });
    render(<HomePage />, { wrapper: wrapper() });

    fireEvent.click(await screen.findByRole("button", { name: MISSING_MEDIA }));
    expect(await screen.findByText("river.jpg")).toBeVisible();
    expect(screen.getByText("1 missing items")).toBeVisible();
    expect(mocks.missingMedia).toHaveBeenCalled();
  });

  it("shows search loading and provider errors", async () => {
    let rejectSearch: (reason: unknown) => void = () => undefined;
    mocks.search.mockReturnValue(
      new Promise((_resolve, reject) => {
        rejectSearch = reject;
      })
    );
    render(<HomePage />, { wrapper: wrapper() });
    const search = await screen.findByRole("textbox", { name: SEARCH_MEDIA });
    fireEvent.change(search, { target: { value: "storm" } });
    fireEvent.submit(search.closest("form") as HTMLFormElement);
    expect(await screen.findByText("Loading your library")).toBeVisible();

    act(() => {
      rejectSearch({ message: "Gemini test failure" });
    });
    expect(await screen.findByText("Couldn’t load media")).toBeVisible();
    expect(screen.getByText("Gemini test failure")).toBeVisible();
  });

  it("shows semantic results and opens the original externally", async () => {
    mocks.media.mockResolvedValue({
      items: [item, secondItem],
      limit: 500,
      offset: 0,
      total: 2,
    });
    mocks.search.mockResolvedValue({
      incomplete: false,
      query: "green river",
      results: [
        { contentRank: 1, fusedScore: 0.02, item, metadataRank: 2, rank: 1 },
        {
          contentRank: 2,
          fusedScore: 0.01,
          item: secondItem,
          metadataRank: 1,
          rank: 2,
        },
      ],
    });
    render(<HomePage />, { wrapper: wrapper() });
    const search = await screen.findByRole("textbox", {
      name: SEARCH_MEDIA,
    });
    fireEvent.change(search, { target: { value: "green river" } });
    fireEvent.submit(search.closest("form") as HTMLFormElement);
    expect(await screen.findByText("2 semantic matches")).toBeVisible();
    fireEvent.doubleClick(screen.getByRole("button", { name: RIVER_FILE }));
    await waitFor(() =>
      expect(mocks.openOriginal).toHaveBeenCalledWith(item.id)
    );
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("types from a selected card, submits explicitly, and enters results", async () => {
    mocks.media.mockResolvedValue({
      items: [item, secondItem],
      limit: 500,
      offset: 0,
      total: 2,
    });
    render(<HomePage />, { wrapper: wrapper() });
    const card = await screen.findByRole("button", { name: RIVER_FILE });
    card.focus();

    fireEvent.keyDown(card, { key: "g" });
    const search = screen.getByRole("textbox", { name: SEARCH_MEDIA });
    expect(search).toHaveFocus();
    expect(search).toHaveValue("g");
    expect(mocks.search).not.toHaveBeenCalled();

    fireEvent.keyDown(search, { key: "Enter" });
    await waitFor(() =>
      expect(mocks.search).toHaveBeenCalledWith("g", undefined, undefined)
    );
  });

  it("selects on click, inspects, opens on Enter, and copies only outside editors", async () => {
    mocks.media.mockResolvedValue({
      items: [item],
      limit: 500,
      offset: 0,
      total: 1,
    });
    render(<HomePage />, { wrapper: wrapper() });
    const shell = screen.getByRole("main");
    const shellClass = shell.className;
    const card = await screen.findByRole("button", { name: RIVER_FILE });
    fireEvent.click(card);
    expect(
      screen.getByRole("complementary", { name: "river.jpg inspector" })
    ).toBeVisible();
    expect(shell.className).toBe(shellClass);

    card.focus();
    fireEvent.keyDown(card, { key: "c", ctrlKey: true });
    await waitFor(() => expect(mocks.copyOriginalFile).toHaveBeenCalledOnce());
    fireEvent.keyDown(card, { key: "Enter" });
    await waitFor(() =>
      expect(mocks.openOriginal).toHaveBeenCalledWith(item.id)
    );
    expect(screen.queryByRole("dialog")).toBeNull();
    const search = screen.getByRole("textbox", { name: SEARCH_MEDIA });
    search.focus();
    fireEvent.keyDown(search, { key: "c", ctrlKey: true });
    expect(mocks.copyOriginalFile).toHaveBeenCalledOnce();
  });

  it("resolves slash cadence as either typing or focus search", async () => {
    mocks.media.mockResolvedValue({
      items: [item],
      limit: 500,
      offset: 0,
      total: 1,
    });
    render(<HomePage />, { wrapper: wrapper() });
    const card = await screen.findByRole("button", { name: RIVER_FILE });
    const search = screen.getByRole("textbox", { name: SEARCH_MEDIA });
    card.focus();
    vi.useFakeTimers();
    try {
      fireEvent.keyDown(card, { key: "/" });
      expect(card).toHaveFocus();
      fireEvent.keyDown(card, { key: "a" });
      expect(search).toHaveValue("/a");

      card.focus();
      fireEvent.keyDown(card, { key: "/" });
      act(() => vi.advanceTimersByTime(150));
      expect(search).toHaveFocus();
    } finally {
      vi.useRealTimers();
    }
  });

  it("labels static and animated GIF sources differently", async () => {
    const staticGif: MediaSummary = {
      ...item,
      filename: "still.gif",
      frameCount: 1,
      id: "static-gif",
      mimeType: "image/gif",
      relativePath: "still.gif",
      sourceFormat: "gif",
      visualKind: "still",
    };
    const animatedGif: MediaSummary = {
      ...staticGif,
      embeddingDurationSeconds: 1.2,
      embeddingMimeType: "video/mp4",
      embeddingTransform: "animation_transcode",
      filename: "loop.gif",
      frameCount: 12,
      id: "animated-gif",
      relativePath: "loop.gif",
      visualKind: "animation",
    };
    mocks.media.mockResolvedValue({
      items: [staticGif, animatedGif],
      limit: 500,
      offset: 0,
      total: 2,
    });
    render(<HomePage />, { wrapper: wrapper() });
    expect(
      await screen.findByText("Static GIF", { exact: true })
    ).toBeVisible();
    expect(screen.getByText("GIF", { exact: true })).toBeVisible();
  });

  it("shows audio assets and the audio library filter", async () => {
    const audio: MediaSummary = {
      ...item,
      durationSeconds: 240,
      embeddingDurationSeconds: 240,
      embeddingMimeType: "audio/mpeg",
      filename: "episode.flac",
      frameCount: null,
      height: null,
      id: "audio-1",
      mediaType: "audio",
      mimeType: "audio/flac",
      relativePath: "Podcasts/episode.flac",
      sourceFormat: "flac",
      visualKind: "audio",
      width: null,
    };
    mocks.media.mockResolvedValue({
      items: [audio],
      limit: 500,
      offset: 0,
      total: 1,
    });
    render(<HomePage />, { wrapper: wrapper() });
    expect(
      (await screen.findAllByText("Audio", { exact: true })).length
    ).toBeGreaterThanOrEqual(1);
    expect(
      await screen.findByRole("button", { name: EPISODE_FILE })
    ).toBeVisible();
  });
});
