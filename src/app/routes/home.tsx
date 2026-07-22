import {
  type QueryClient,
  useInfiniteQuery,
  useMutation,
  useQuery,
  useQueryClient,
} from "@tanstack/react-query";
import { listen } from "@tauri-apps/api/event";
import {
  AlertTriangle,
  CheckCircle2,
  ChevronLeft,
  ChevronRight,
  CircleStop,
  FileQuestion,
  Folder,
  FolderPlus,
  Image as ImageIcon,
  LoaderCircle,
  Music,
  Play,
  RefreshCw,
  Search,
  Settings,
  Sparkles,
  Trash2,
  X,
} from "lucide-react";
import {
  type FormEvent,
  memo,
  type RefObject,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { KeyboardShortcutsDialog } from "@/features/keyboard-shortcuts/keyboard-shortcuts-dialog";
import { useKeyboardRouter } from "@/features/keyboard-shortcuts/use-keyboard-router";
import {
  type AppStatus,
  api,
  type CredentialStatus,
  type EmbeddingBatchJob,
  errorMessage,
  type MediaRuntimeInfo,
  type MediaSummary,
  type MediaType,
  type Operation,
  type Page,
  type SearchResponse,
  type Source,
  thumbnailSource,
} from "@/lib/recall-api";

type LibraryFilter = "all" | MediaType;

const MEDIA_PAGE_SIZE = 100;
const WORKSPACE_QUERY_KEYS = [
  "status",
  "sources",
  "operations",
  "embedding-batches",
  "media",
  "search",
];

function invalidateQueryKeys(queryClient: QueryClient, keys: string[]) {
  return Promise.all(
    keys.map((key) => queryClient.invalidateQueries({ queryKey: [key] }))
  );
}

function lastItem<T>(items: T[]) {
  let last: T | undefined;
  for (const item of items) {
    last = item;
  }
  return last;
}

function resolveKeyboardScope({
  confirmation,
  mandatorySetup,
  settings,
  viewer,
}: {
  confirmation: boolean;
  mandatorySetup: boolean;
  settings: boolean;
  viewer: boolean;
}) {
  if (confirmation) {
    return "confirmation" as const;
  }
  if (mandatorySetup) {
    return "mandatory-setup" as const;
  }
  if (settings) {
    return "settings" as const;
  }
  if (viewer) {
    return "viewer" as const;
  }
  return "workspace" as const;
}

export function HomePage() {
  const queryClient = useQueryClient();
  const [selectedSource, setSelectedSource] = useState<string | undefined>();
  const [showMissing, setShowMissing] = useState(false);
  const [libraryFilter, setLibraryFilter] = useState<LibraryFilter>("all");
  const [queryText, setQueryText] = useState("");
  const [activeQuery, setActiveQuery] = useState("");
  const [selectedItemId, setSelectedItemId] = useState<string | null>(null);
  const [selectedItem, setSelectedItem] = useState<MediaSummary | null>(null);
  const [selectedStartMs, setSelectedStartMs] = useState<number | null>(null);
  const [showSettings, setShowSettings] = useState(false);
  const [showShortcuts, setShowShortcuts] = useState(false);
  const [sourceToRemove, setSourceToRemove] = useState<Source | null>(null);
  const [pendingResultFocus, setPendingResultFocus] = useState<
    "first" | "last" | null
  >(null);
  const [commandStatus, setCommandStatus] = useState("");
  const [cadenceEnabled, setCadenceEnabled] = useState(
    () => localStorage.getItem("recall.cadence-enabled") !== "false"
  );
  const [cadenceWindowMs, setCadenceWindowMs] = useState(() => {
    const stored = Number(localStorage.getItem("recall.cadence-window-ms"));
    return Number.isFinite(stored) && stored >= 50 && stored <= 1000
      ? stored
      : 150;
  });
  const searchRef = useRef<HTMLInputElement>(null);
  const gridRef = useRef<HTMLUListElement>(null);
  const viewerOpenerId = useRef<string | null>(null);

  const status = useQuery({ queryKey: ["status"], queryFn: api.status });
  const embeddingSettings = resolvedEmbeddingSettings(status.data);
  const sources = useQuery({ queryKey: ["sources"], queryFn: api.sources });
  const operations = useQuery({
    queryKey: ["operations"],
    queryFn: api.operations,
  });
  const embeddingBatches = useQuery({
    queryKey: ["embedding-batches"],
    queryFn: api.embeddingBatches,
    refetchInterval: 30_000,
  });
  const mediaType = libraryFilter === "all" ? undefined : libraryFilter;
  const media = useInfiniteQuery({
    queryKey: ["media", selectedSource, mediaType, showMissing],
    queryFn: ({ pageParam }) =>
      loadLibraryMedia(
        showMissing,
        selectedSource,
        mediaType,
        pageParam,
        MEDIA_PAGE_SIZE
      ),
    initialPageParam: 0,
    getNextPageParam: (lastPage) => {
      const nextOffset = lastPage.offset + lastPage.items.length;
      return nextOffset < lastPage.total ? nextOffset : undefined;
    },
  });
  const searchResults = useQuery({
    queryKey: ["search", activeQuery, mediaType],
    queryFn: () => api.search(activeQuery, mediaType),
    enabled: activeQuery.length > 0 && !showMissing,
  });

  useEffect(() => {
    let disposed = false;
    const invalidationTimers = new Map<string, number>();
    const scheduleInvalidation = (key: string, delay = 250) => {
      const existing = invalidationTimers.get(key);
      if (existing !== undefined) {
        window.clearTimeout(existing);
      }
      invalidationTimers.set(
        key,
        window.setTimeout(() => {
          invalidationTimers.delete(key);
          queryClient.invalidateQueries({ queryKey: [key] });
        }, delay)
      );
    };
    const scheduleWorkspaceInvalidation = () => {
      for (const key of WORKSPACE_QUERY_KEYS) {
        const delay = key === "media" || key === "search" ? 750 : 250;
        scheduleInvalidation(key, delay);
      }
    };
    const subscriptions = Promise.all([
      listen<Operation>("operation://progress", () => {
        scheduleInvalidation("operations");
      }),
      listen<Operation>("operation://completed", () => {
        scheduleWorkspaceInvalidation();
      }),
      listen<Operation>("operation://failed", () => {
        scheduleWorkspaceInvalidation();
      }),
      listen<string>("catalog://item-ready", () => {
        scheduleInvalidation("media", 750);
      }),
      listen<string>("catalog://asset-updated", () => {
        scheduleInvalidation("media", 750);
        scheduleInvalidation("search", 750);
      }),
      listen<string>("catalog://source-reconciled", () => {
        scheduleInvalidation("sources");
        scheduleInvalidation("media", 750);
      }),
      listen<number>("embedding-batches://updated", () => {
        scheduleInvalidation("embedding-batches");
        scheduleInvalidation("media", 750);
        scheduleInvalidation("search", 750);
      }),
    ]);
    return () => {
      disposed = true;
      for (const timer of invalidationTimers.values()) {
        window.clearTimeout(timer);
      }
      subscriptions.then((unlisteners) => {
        if (disposed) {
          for (const unlisten of unlisteners) {
            unlisten();
          }
        }
      });
    };
  }, [queryClient]);

  const addSource = useMutation({
    mutationFn: async () => {
      const path = await api.chooseFolder();
      if (!path) {
        return null;
      }
      const source = await api.addSource(path);
      await api.scanSource(source.id);
      return source;
    },
    onSuccess: (source) => {
      if (source) {
        setSelectedSource(source.id);
      }
      invalidateQueryKeys(queryClient, [
        "status",
        "sources",
        "operations",
        "media",
      ]);
    },
  });
  const rescanSource = useMutation({
    mutationFn: (sourceId: string) => api.scanSource(sourceId),
    onSuccess: () =>
      queryClient.invalidateQueries({ queryKey: ["operations"] }),
  });
  const removeSource = useMutation({
    mutationFn: (sourceId: string) => api.removeSource(sourceId),
    onSuccess: () => {
      setSelectedSource(undefined);
      setSourceToRemove(null);
      invalidateQueryKeys(queryClient, ["status", "sources", "media"]);
    },
  });

  const items = useMemo(
    () =>
      resolveVisibleItems(
        showMissing,
        activeQuery,
        searchResults.data,
        media.data
      ),
    [activeQuery, media.data, searchResults.data, showMissing]
  );
  const contentHeader = resolveContentHeader(
    showMissing,
    activeQuery,
    sources.data,
    selectedSource,
    searchResults.data?.results.length ?? 0,
    media.data?.pages[0]?.total ?? 0
  );
  const credentialStatus = status.data?.credentialStatus;
  const isConfigured = credentialStatus === "configured";
  const activeOperation = operations.data?.find(
    (operation) => operation.status === "running"
  );
  const retryableOperation = operations.data?.find(
    (operation) => operation.status !== "running" && operation.failedItems > 0
  );
  const activeEmbeddingBatch = embeddingBatches.data?.find(
    (batch) =>
      !["completed", "failed", "canceled", "expired"].includes(batch.state)
  );

  const openSettings = useCallback(() => setShowSettings(true), []);
  const openItem = useCallback(
    (item: MediaSummary) => {
      viewerOpenerId.current = item.id;
      setSelectedItemId(item.id);
      setSelectedItem(item);
      setSelectedStartMs(
        searchResults.data?.results
          .find((result) => result.item.id === item.id)
          ?.matches?.find((match) => match.startMs !== null)?.startMs ?? null
      );
    },
    [searchResults.data]
  );
  const loadMoreMedia = useCallback(() => {
    media.fetchNextPage().catch(() => undefined);
  }, [media.fetchNextPage]);
  function submitSearch(event?: FormEvent, focusAfter?: "first" | "last") {
    event?.preventDefault();
    const nextQuery = queryText.trim();
    if (!nextQuery) {
      setActiveQuery("");
      setSelectedItemId(null);
      setPendingResultFocus(null);
      return;
    }
    if (nextQuery !== activeQuery) {
      setSelectedItemId(null);
    }
    setPendingResultFocus(focusAfter ?? null);
    setActiveQuery(nextQuery);
  }

  useEffect(() => {
    if (items.length === 0) {
      setSelectedItemId(null);
      return;
    }
    setSelectedItemId((current) =>
      current && items.some((item) => item.id === current)
        ? current
        : items[0].id
    );
  }, [items]);

  useEffect(() => {
    if (!(pendingResultFocus && !searchResults.isFetching && items.length)) {
      return;
    }
    const target = pendingResultFocus === "first" ? items[0] : lastItem(items);
    if (target) {
      setSelectedItemId(target.id);
      requestAnimationFrame(() => {
        gridRef.current
          ?.querySelector<HTMLElement>(
            `[data-media-id="${CSS.escape(target.id)}"]`
          )
          ?.focus();
      });
    }
    setPendingResultFocus(null);
  }, [items, pendingResultFocus, searchResults.isFetching]);

  async function runItemCommand<Result>(
    command: (id: string) => Promise<Result>,
    id: string,
    success: (result: Result) => string
  ) {
    const item = items.find((candidate) => candidate.id === id);
    if (!item || item.availability !== "available") {
      setCommandStatus("Original file is unavailable");
      return;
    }
    try {
      setCommandStatus(success(await command(id)));
    } catch (error) {
      setCommandStatus(errorMessage(error));
    }
  }

  const keyboardScope = resolveKeyboardScope({
    confirmation: Boolean(sourceToRemove),
    mandatorySetup: credentialStatus === "missing",
    settings: showShortcuts || showSettings,
    viewer: Boolean(selectedItem),
  });

  useKeyboardRouter({
    addFolder: () => addSource.mutate(),
    cadenceEnabled,
    cadenceWindowMs,
    clearSearch: () => {
      setQueryText("");
      setActiveQuery("");
      setSelectedItemId(null);
      setPendingResultFocus(null);
    },
    copyFile: (id) => {
      runItemCommand(
        api.copyOriginalFile,
        id,
        (filename) => `Copied ${String(filename)}`
      ).catch(() => undefined);
    },
    copyPath: (id) => {
      runItemCommand(api.copyOriginalPath, id, () => "Copied path").catch(
        () => undefined
      );
    },
    draftQuery: queryText,
    enabled: true,
    gridRef,
    items,
    navigateViewer: (direction) => {
      if (!selectedItem) {
        return;
      }
      const next = adjacentItem(items, selectedItem.id, direction);
      if (next) {
        setSelectedItem(next);
        setSelectedItemId(next.id);
        setSelectedStartMs(null);
      }
    },
    onCloseScope: () => {
      if (sourceToRemove) {
        setSourceToRemove(null);
      } else if (showShortcuts) {
        setShowShortcuts(false);
      } else if (showSettings) {
        setShowSettings(false);
      } else if (selectedItem) {
        setSelectedItem(null);
        requestAnimationFrame(() => {
          const id = viewerOpenerId.current;
          if (id) {
            gridRef.current
              ?.querySelector<HTMLElement>(
                `[data-media-id="${CSS.escape(id)}"]`
              )
              ?.focus();
          }
        });
      }
    },
    openOriginal: (id) => {
      runItemCommand(api.openOriginal, id, () => "Opened original").catch(
        () => undefined
      );
    },
    openPreview: (item) => {
      viewerOpenerId.current = item.id;
      setSelectedItem(item);
    },
    openSettings: () => setShowSettings(true),
    openShortcuts: () => setShowShortcuts(true),
    revealOriginal: (id) => {
      runItemCommand(api.revealOriginal, id, () => "Revealed original").catch(
        () => undefined
      );
    },
    scope: keyboardScope,
    searchRef,
    selectItem: setSelectedItemId,
    selectedItemId,
    setDraftQuery: setQueryText,
    setFilter: setLibraryFilter,
    submittedQuery: activeQuery,
    submitSearch: (focusAfter) => submitSearch(undefined, focusAfter),
  });

  return (
    <main className="recall-shell">
      <Sidebar
        addingSource={addSource.isPending}
        configured={isConfigured}
        mediaCount={status.data?.mediaCount ?? 0}
        onAddSource={() => addSource.mutate()}
        onOpenSettings={() => setShowSettings(true)}
        onRemoveSource={setSourceToRemove}
        onSelectMissing={() => {
          setActiveQuery("");
          setSelectedSource(undefined);
          setShowMissing(true);
        }}
        onSelectSource={(sourceId) => {
          setSelectedSource(sourceId);
          setShowMissing(false);
        }}
        selectedSource={selectedSource}
        showMissing={showMissing}
        sources={sources.data ?? []}
        sourcesLoading={sources.isLoading}
      />

      <section className="workspace">
        <header className="topbar">
          <form className="search-box" onSubmit={submitSearch}>
            {searchResults.isFetching ? (
              <LoaderCircle className="spin" size={18} />
            ) : (
              <Search size={18} />
            )}
            <input
              aria-label="Search your media"
              onChange={(event) => setQueryText(event.target.value)}
              placeholder="Describe a scene, sound, artist, date, or folder…"
              ref={searchRef}
              value={queryText}
            />
            {activeQuery ? (
              <button
                aria-label="Clear search"
                onClick={() => {
                  setActiveQuery("");
                  setQueryText("");
                }}
                type="button"
              >
                <X size={16} />
              </button>
            ) : (
              <kbd>Enter</kbd>
            )}
          </form>
          <button
            className="primary-button"
            disabled={!isConfigured || addSource.isPending}
            onClick={() => addSource.mutate()}
            type="button"
          >
            {addSource.isPending ? (
              <LoaderCircle className="spin" size={16} />
            ) : (
              <FolderPlus size={16} />
            )}
            Add folder
          </button>
        </header>

        <OperationArea
          active={activeOperation}
          batch={activeEmbeddingBatch}
          retryable={retryableOperation}
        />
        {addSource.error ? <ErrorBanner error={addSource.error} /> : null}
        <PartialSearchNotice
          active={Boolean(activeQuery)}
          incomplete={Boolean(searchResults.data?.incomplete)}
        />

        <div className="content-header">
          <div>
            <p className="eyebrow">{contentHeader.eyebrow}</p>
            <h1>{contentHeader.title}</h1>
          </div>
          <div className="header-actions">
            <span className="result-count">{contentHeader.subtitle}</span>
            {selectedSource ? (
              <button
                className="rescan-button"
                disabled={Boolean(activeOperation) || rescanSource.isPending}
                onClick={() => rescanSource.mutate(selectedSource)}
                type="button"
              >
                <RefreshCw
                  className={rescanSource.isPending ? "spin" : ""}
                  size={13}
                />
                Rescan
              </button>
            ) : null}
            <fieldset aria-label="Media type filter" className="segmented">
              {(["all", "image", "video", "audio"] as const).map((filter) => (
                <button
                  className={libraryFilter === filter ? "active" : ""}
                  key={filter}
                  onClick={() => setLibraryFilter(filter)}
                  type="button"
                >
                  {filterLabel(filter)}
                </button>
              ))}
            </fieldset>
          </div>
        </div>

        <MediaContent
          configured={isConfigured}
          error={activeQuery ? searchResults.error : media.error}
          gridRef={gridRef}
          hasMore={!activeQuery && media.hasNextPage}
          items={items}
          loading={activeQuery ? searchResults.isLoading : media.isLoading}
          loadingMore={media.isFetchingNextPage}
          onAdd={addSource.mutate}
          onConfigure={openSettings}
          onLoadMore={loadMoreMedia}
          onOpen={openItem}
          onSelect={setSelectedItemId}
          selectedItemId={selectedItemId}
        />
      </section>

      <div aria-live="polite" className="command-status" role="status">
        {commandStatus}
      </div>

      <WorkspaceDialogs
        cadenceEnabled={cadenceEnabled}
        cadenceWindowMs={cadenceWindowMs}
        credentialStatus={credentialStatus}
        embeddingDimensionOptions={embeddingSettings.options}
        embeddingDimensions={embeddingSettings.dimensions}
        items={items}
        mediaRuntime={status.data?.mediaRuntime}
        onCadenceEnabledChange={(enabled) => {
          setCadenceEnabled(enabled);
          localStorage.setItem("recall.cadence-enabled", String(enabled));
        }}
        onCadenceWindowChange={(milliseconds) => {
          setCadenceWindowMs(milliseconds);
          localStorage.setItem(
            "recall.cadence-window-ms",
            String(milliseconds)
          );
        }}
        onCloseSettings={() => setShowSettings(false)}
        onCloseViewer={() => {
          setSelectedItem(null);
          setSelectedStartMs(null);
          requestAnimationFrame(() => {
            const id = viewerOpenerId.current;
            if (id) {
              gridRef.current
                ?.querySelector<HTMLElement>(
                  `[data-media-id="${CSS.escape(id)}"]`
                )
                ?.focus();
            }
          });
        }}
        onConfirmRemove={(sourceId) => removeSource.mutate(sourceId)}
        onDismissRemove={() => setSourceToRemove(null)}
        onSelectItem={(item) => {
          setSelectedItem(item);
          setSelectedItemId(item?.id ?? null);
          setSelectedStartMs(null);
        }}
        removePending={removeSource.isPending}
        selectedItem={selectedItem}
        selectedStartMs={selectedStartMs}
        showSettings={showSettings}
        sourceToRemove={sourceToRemove}
      />
      {showShortcuts ? (
        <KeyboardShortcutsDialog onClose={() => setShowShortcuts(false)} />
      ) : null}
    </main>
  );
}

function resolvedEmbeddingSettings(status: AppStatus | undefined) {
  return {
    dimensions: status?.embeddingDimensions ?? 768,
    options: status?.embeddingDimensionOptions ?? [768, 1536, 3072],
  };
}

function WorkspaceDialogs({
  cadenceEnabled,
  cadenceWindowMs,
  credentialStatus,
  embeddingDimensionOptions,
  embeddingDimensions,
  mediaRuntime,
  items,
  onCloseSettings,
  onCadenceEnabledChange,
  onCadenceWindowChange,
  onCloseViewer,
  onConfirmRemove,
  onDismissRemove,
  onSelectItem,
  removePending,
  selectedItem,
  selectedStartMs,
  showSettings,
  sourceToRemove,
}: {
  cadenceEnabled: boolean;
  cadenceWindowMs: number;
  credentialStatus: CredentialStatus | undefined;
  embeddingDimensionOptions: number[];
  embeddingDimensions: number;
  mediaRuntime: MediaRuntimeInfo | undefined;
  items: MediaSummary[];
  onCloseSettings: () => void;
  onCadenceEnabledChange: (enabled: boolean) => void;
  onCadenceWindowChange: (milliseconds: number) => void;
  onCloseViewer: () => void;
  onConfirmRemove: (sourceId: string) => void;
  onDismissRemove: () => void;
  onSelectItem: (item: MediaSummary | null) => void;
  removePending: boolean;
  selectedItem: MediaSummary | null;
  selectedStartMs: number | null;
  showSettings: boolean;
  sourceToRemove: Source | null;
}) {
  const configured = credentialStatus === "configured";

  return (
    <>
      {credentialStatus === "missing" || showSettings ? (
        <SettingsDialog
          cadenceEnabled={cadenceEnabled}
          cadenceWindowMs={cadenceWindowMs}
          configured={configured}
          dismissible={credentialStatus !== "missing"}
          embeddingDimensionOptions={embeddingDimensionOptions}
          embeddingDimensions={embeddingDimensions}
          mediaRuntime={mediaRuntime}
          onCadenceEnabledChange={onCadenceEnabledChange}
          onCadenceWindowChange={onCadenceWindowChange}
          onClose={onCloseSettings}
        />
      ) : null}
      {selectedItem ? (
        <Viewer
          initialStartMs={selectedStartMs}
          item={selectedItem}
          onClose={onCloseViewer}
          onNext={() => onSelectItem(adjacentItem(items, selectedItem.id, 1))}
          onPrevious={() =>
            onSelectItem(adjacentItem(items, selectedItem.id, -1))
          }
          showNavigation={items.length > 1}
        />
      ) : null}
      {sourceToRemove ? (
        <RemoveSourceDialog
          onCancel={onDismissRemove}
          onConfirm={() => onConfirmRemove(sourceToRemove.id)}
          pending={removePending}
          source={sourceToRemove}
        />
      ) : null}
    </>
  );
}

function OperationArea({
  active,
  batch,
  retryable,
}: {
  active: Operation | undefined;
  batch: EmbeddingBatchJob | undefined;
  retryable: Operation | undefined;
}) {
  if (active) {
    return <OperationBanner operation={active} />;
  }
  if (retryable) {
    return <RetryOperationBanner operation={retryable} />;
  }
  if (batch) {
    return <EmbeddingBatchBanner batch={batch} />;
  }
  return null;
}

function EmbeddingBatchBanner({ batch }: { batch: EmbeddingBatchJob }) {
  const awaitingProvider = ["submitting", "submitted", "uncertain"].includes(
    batch.state
  );
  return (
    <div className="operation-banner">
      <LoaderCircle className="spin" size={18} />
      <div>
        <strong>Finishing embeddings in the background</strong>
        <span>
          {batch.requestCount.toLocaleString()} items ·{" "}
          {batch.mode.toUpperCase()} ·{" "}
          {awaitingProvider ? "queued at Gemini" : batch.state}
        </span>
      </div>
      <span className="operation-count">Safe to close and resume later</span>
    </div>
  );
}

function PartialSearchNotice({
  active,
  incomplete,
}: {
  active: boolean;
  incomplete: boolean;
}) {
  if (!(active && incomplete)) {
    return null;
  }
  return (
    <div className="partial-banner">
      <AlertTriangle size={16} /> Results may be incomplete while some media is
      pending or failed. Retry indexing from the operations area.
    </div>
  );
}

function RemoveSourceDialog({
  onCancel,
  onConfirm,
  pending,
  source,
}: {
  onCancel: () => void;
  onConfirm: () => void;
  pending: boolean;
  source: Source;
}) {
  return (
    <div className="modal-backdrop" role="presentation">
      <section
        aria-labelledby="remove-source-title"
        aria-modal="true"
        className="settings-card confirm-card"
        role="alertdialog"
      >
        <div className="settings-icon warning-icon">
          <Trash2 />
        </div>
        <p className="eyebrow">Remove source</p>
        <h2 id="remove-source-title">Remove {source.name} from Recall?</h2>
        <p>
          The catalog entries, vectors, and generated thumbnails will be
          deleted. Original files will not be changed.
        </p>
        <div className="confirm-actions">
          <button
            className="secondary-button"
            disabled={pending}
            onClick={onCancel}
            type="button"
          >
            Keep source
          </button>
          <button
            className="danger-button"
            disabled={pending}
            onClick={onConfirm}
            type="button"
          >
            {pending ? (
              <LoaderCircle className="spin" size={16} />
            ) : (
              <Trash2 size={16} />
            )}
            Remove source
          </button>
        </div>
      </section>
    </div>
  );
}

function Sidebar({
  addingSource,
  configured,
  mediaCount,
  onAddSource,
  onOpenSettings,
  onRemoveSource,
  onSelectMissing,
  onSelectSource,
  selectedSource,
  showMissing,
  sources,
  sourcesLoading,
}: {
  addingSource: boolean;
  configured: boolean;
  mediaCount: number;
  onAddSource: () => void;
  onOpenSettings: () => void;
  onRemoveSource: (source: Source) => void;
  onSelectMissing: () => void;
  onSelectSource: (sourceId: string | undefined) => void;
  selectedSource: string | undefined;
  showMissing: boolean;
  sources: Source[];
  sourcesLoading: boolean;
}) {
  return (
    <aside className="sidebar">
      <div className="brand">
        <div className="brand-mark">
          <Sparkles size={17} />
        </div>
        <span>Recall</span>
      </div>
      <nav aria-label="Library" className="nav-section">
        <p className="nav-heading">Library</p>
        <button
          className={`nav-item ${selectedSource || showMissing ? "" : "active"}`}
          onClick={() => onSelectSource(undefined)}
          type="button"
        >
          <ImageIcon size={16} /> All media
          <span>{mediaCount}</span>
        </button>
        <button
          className={`nav-item ${showMissing ? "active" : ""}`}
          onClick={onSelectMissing}
          type="button"
        >
          <FileQuestion size={16} /> Missing
        </button>
      </nav>
      <nav aria-label="Sources" className="nav-section source-list">
        <div className="nav-heading-row">
          <p className="nav-heading">Sources</p>
          <button
            aria-label="Add source"
            className="icon-button"
            disabled={!configured || addingSource}
            onClick={onAddSource}
            type="button"
          >
            <FolderPlus size={15} />
          </button>
        </div>
        {sources.map((source) => (
          <div className="source-row" key={source.id}>
            <button
              className={`nav-item ${selectedSource === source.id ? "active" : ""}`}
              onClick={() => onSelectSource(source.id)}
              title={source.rootPath}
              type="button"
            >
              <Folder size={16} />
              <span className="source-name">{source.name}</span>
              {source.availability === "online" ? null : (
                <span
                  className={`source-availability ${source.availability}`}
                  title={
                    source.lastMonitorError ?? `Source ${source.availability}`
                  }
                />
              )}
              <ChevronRight className="nav-chevron" size={14} />
            </button>
            {selectedSource === source.id ? (
              <button
                aria-label={`Remove ${source.name}`}
                className="source-remove"
                onClick={() => onRemoveSource(source)}
                type="button"
              >
                <Trash2 size={13} />
              </button>
            ) : null}
          </div>
        ))}
        {!sourcesLoading && sources.length === 0 ? (
          <p className="nav-empty">No folders added yet.</p>
        ) : null}
      </nav>
      <div className="sidebar-footer">
        <button className="nav-item" onClick={onOpenSettings} type="button">
          <Settings size={16} /> Settings
        </button>
        <div className={`provider-chip ${configured ? "ready" : ""}`}>
          <span /> Gemini {configured ? "configured" : "not configured"}
        </div>
      </div>
    </aside>
  );
}

const MediaContent = memo(function MediaContent({
  configured,
  error,
  hasMore,
  items,
  loading,
  loadingMore,
  onAdd,
  onConfigure,
  onLoadMore,
  onOpen,
  onSelect,
  selectedItemId,
  gridRef,
}: {
  configured: boolean;
  error: unknown;
  hasMore: boolean;
  items: MediaSummary[];
  loading: boolean;
  loadingMore: boolean;
  onAdd: () => void;
  onConfigure: () => void;
  onLoadMore: () => void;
  onOpen: (item: MediaSummary) => void;
  onSelect: (id: string) => void;
  selectedItemId: string | null;
  gridRef: RefObject<HTMLUListElement | null>;
}) {
  if (loading) {
    return (
      <div className="center-state">
        <LoaderCircle className="spin" />
        <h2>Loading your library</h2>
      </div>
    );
  }
  if (error) {
    return (
      <div className="center-state error-state">
        <AlertTriangle />
        <h2>Couldn’t load media</h2>
        <p>{errorMessage(error)}</p>
      </div>
    );
  }
  if (items.length === 0) {
    return (
      <div className="center-state empty-state">
        <div className="empty-icon">
          <ImageIcon />
        </div>
        <h2>
          {configured
            ? "Add your first media folder"
            : "Connect Gemini to begin"}
        </h2>
        <p>
          Recall references originals in place. It never moves or modifies your
          media.
        </p>
        <button
          className="primary-button"
          onClick={configured ? onAdd : onConfigure}
          type="button"
        >
          {configured ? <FolderPlus size={16} /> : <Sparkles size={16} />}
          {configured ? "Choose folder" : "Configure Gemini"}
        </button>
      </div>
    );
  }
  return (
    <>
      <ul className="media-grid" ref={gridRef}>
        {items.map((item) => (
          <li key={item.id}>
            <MediaCard
              item={item}
              onOpen={onOpen}
              onSelect={onSelect}
              selected={selectedItemId === item.id}
            />
          </li>
        ))}
      </ul>
      {hasMore ? (
        <button
          className="secondary-button load-more-button"
          disabled={loadingMore}
          onClick={onLoadMore}
          type="button"
        >
          {loadingMore ? <LoaderCircle className="spin" size={16} /> : null}
          Load more
        </button>
      ) : null}
    </>
  );
});

const MediaCard = memo(function MediaCard({
  item,
  onOpen,
  onSelect,
  selected,
}: {
  item: MediaSummary;
  onOpen: (item: MediaSummary) => void;
  onSelect: (id: string) => void;
  selected: boolean;
}) {
  const thumbnail = thumbnailSource(item.thumbnailUrl);
  return (
    <button
      aria-pressed={selected}
      className={`media-card ${selected ? "selected" : ""}`}
      data-media-id={item.id}
      onClick={() => onSelect(item.id)}
      onDoubleClick={() => onOpen(item)}
      tabIndex={selected ? 0 : -1}
      type="button"
    >
      <div className="media-frame">
        {thumbnail ? (
          <img
            alt=""
            decoding="async"
            draggable={false}
            height={512}
            loading="lazy"
            src={thumbnail}
            width={512}
          />
        ) : (
          <div className="media-placeholder">
            <ImageIcon />
          </div>
        )}
        <MediaKindBadge item={item} />
        <MediaStatusBadge item={item} />
      </div>
      <span className="media-title">{item.filename}</span>
      <span className="media-subtitle">
        {item.capturedAt
          ? new Date(item.capturedAt).toLocaleDateString()
          : item.relativePath}
      </span>
    </button>
  );
});

function MediaStatusBadge({ item }: { item: MediaSummary }) {
  if (item.availability !== "available") {
    return (
      <span className={`status-badge ${item.availability}`}>
        {item.availability}
      </span>
    );
  }
  if (item.indexStatus === "ready") {
    return null;
  }
  return (
    <span className={`status-badge ${item.indexStatus}`}>
      {statusLabel(item.indexStatus)}
    </span>
  );
}

function MediaKindBadge({ item }: { item: MediaSummary }) {
  if (item.mediaType === "audio") {
    return (
      <span className="video-badge">
        <Music size={12} /> Audio
      </span>
    );
  }
  if (item.mediaType === "video") {
    return (
      <span className="video-badge">
        <Play fill="currentColor" size={12} /> Video
      </span>
    );
  }
  if (item.sourceFormat === "gif") {
    const animated = item.visualKind === "animation";
    return (
      <span className="video-badge">
        {animated ? <Play fill="currentColor" size={12} /> : null}
        {animated ? "GIF" : "Static GIF"}
      </span>
    );
  }
  if (item.visualKind === "animation") {
    return (
      <span className="video-badge">
        <Play fill="currentColor" size={12} /> Animated
      </span>
    );
  }
  return null;
}

function OperationBanner({ operation }: { operation: Operation }) {
  const queryClient = useQueryClient();
  const cancel = useMutation({
    mutationFn: () => api.cancelOperation(operation.id),
    onSuccess: () =>
      queryClient.invalidateQueries({ queryKey: ["operations"] }),
  });
  const percent = operation.totalItems
    ? Math.round((operation.completedItems / operation.totalItems) * 100)
    : 0;
  return (
    <div className="operation-banner">
      <LoaderCircle className="spin" size={17} />
      <div>
        <strong>Indexing media</strong>
        <span>{operation.currentPath ?? "Discovering files…"}</span>
      </div>
      <div className="progress">
        <span style={{ width: `${percent}%` }} />
      </div>
      <span className="operation-count">
        {operation.completedItems}/{operation.totalItems} ·{" "}
        {operation.failedItems} failed
      </span>
      <button
        aria-label="Cancel indexing"
        onClick={() => cancel.mutate()}
        type="button"
      >
        <CircleStop size={17} />
      </button>
    </div>
  );
}

function RetryOperationBanner({ operation }: { operation: Operation }) {
  const queryClient = useQueryClient();
  const retry = useMutation({
    mutationFn: () => api.retryOperation(operation.id),
    onSuccess: () =>
      queryClient.invalidateQueries({ queryKey: ["operations"] }),
  });
  return (
    <div className="operation-banner operation-failed">
      <AlertTriangle size={17} />
      <div>
        <strong>Indexing finished with {operation.failedItems} failed</strong>
        <span>Successful items remain searchable.</span>
      </div>
      <div />
      <span className="operation-count">
        {operation.completedItems}/{operation.totalItems} processed
      </span>
      <button
        aria-label="Retry failed items"
        disabled={retry.isPending}
        onClick={() => retry.mutate()}
        type="button"
      >
        {retry.isPending ? (
          <LoaderCircle className="spin" size={17} />
        ) : (
          "Retry"
        )}
      </button>
    </div>
  );
}

function SettingsDialog({
  cadenceEnabled,
  cadenceWindowMs,
  configured,
  dismissible,
  embeddingDimensionOptions,
  embeddingDimensions,
  mediaRuntime,
  onClose,
  onCadenceEnabledChange,
  onCadenceWindowChange,
}: {
  cadenceEnabled: boolean;
  cadenceWindowMs: number;
  configured: boolean;
  dismissible: boolean;
  embeddingDimensionOptions: number[];
  embeddingDimensions: number;
  mediaRuntime: MediaRuntimeInfo | undefined;
  onClose: () => void;
  onCadenceEnabledChange: (enabled: boolean) => void;
  onCadenceWindowChange: (milliseconds: number) => void;
}) {
  const queryClient = useQueryClient();
  const [apiKey, setApiKey] = useState("");
  const [activeTab, setActiveTab] = useState<"general" | "usage">("general");
  const [selectedDimensions, setSelectedDimensions] =
    useState(embeddingDimensions);
  useEffect(
    () => setSelectedDimensions(embeddingDimensions),
    [embeddingDimensions]
  );
  const save = useMutation({
    mutationFn: () => api.saveGemini(apiKey),
    onSuccess: () => {
      setApiKey("");
      queryClient.invalidateQueries({ queryKey: ["status"] });
      onClose();
    },
  });
  const remove = useMutation({
    mutationFn: api.removeGemini,
    onSuccess: () => queryClient.invalidateQueries({ queryKey: ["status"] }),
  });
  const changeDimensions = useMutation({
    mutationFn: () => api.setEmbeddingDimensions(selectedDimensions),
    onSuccess: () =>
      invalidateQueryKeys(queryClient, [
        "status",
        "embedding-batches",
        "media",
        "search",
      ]),
  });
  const usage = useQuery({
    queryKey: ["api-usage"],
    queryFn: api.apiUsage,
    enabled: configured && activeTab === "usage",
  });
  return (
    <div className="modal-backdrop" role="presentation">
      <section
        aria-labelledby="settings-title"
        aria-modal="true"
        className="settings-card"
        role="dialog"
      >
        {dismissible ? (
          <button
            aria-label="Close settings"
            className="modal-close"
            onClick={onClose}
            type="button"
          >
            <X />
          </button>
        ) : null}
        <h2 id="settings-title">
          {configured ? "Settings" : "Connect Gemini Embedding 2"}
        </h2>
        {configured ? (
          <div
            aria-label="Settings sections"
            className="settings-tabs"
            role="tablist"
          >
            <button
              aria-selected={activeTab === "general"}
              className={activeTab === "general" ? "active" : ""}
              onClick={() => setActiveTab("general")}
              role="tab"
              type="button"
            >
              General
            </button>
            <button
              aria-selected={activeTab === "usage"}
              className={activeTab === "usage" ? "active" : ""}
              onClick={() => setActiveTab("usage")}
              role="tab"
              type="button"
            >
              Usage
            </button>
          </div>
        ) : null}
        {!configured || activeTab === "general" ? (
          <GeneralSettingsPanel
            apiKey={apiKey}
            cadenceEnabled={cadenceEnabled}
            cadenceWindowMs={cadenceWindowMs}
            changeError={changeDimensions.error}
            changePending={changeDimensions.isPending}
            changeResult={changeDimensions.data}
            configured={configured}
            embeddingDimensionOptions={embeddingDimensionOptions}
            embeddingDimensions={embeddingDimensions}
            mediaRuntime={mediaRuntime}
            onApiKeyChange={setApiKey}
            onApplyDimensions={() => changeDimensions.mutate()}
            onCadenceEnabledChange={onCadenceEnabledChange}
            onCadenceWindowChange={onCadenceWindowChange}
            onRemove={() => remove.mutate()}
            onSave={() => save.mutate()}
            onSelectedDimensionsChange={setSelectedDimensions}
            saveError={save.error}
            savePending={save.isPending}
            selectedDimensions={selectedDimensions}
          />
        ) : (
          <UsagePanel
            error={usage.error}
            loading={usage.isLoading}
            summary={usage.data}
          />
        )}
      </section>
    </div>
  );
}

function GeneralSettingsPanel({
  apiKey,
  cadenceEnabled,
  cadenceWindowMs,
  changeError,
  changePending,
  changeResult,
  configured,
  embeddingDimensionOptions,
  embeddingDimensions,
  mediaRuntime,
  onApiKeyChange,
  onCadenceEnabledChange,
  onCadenceWindowChange,
  onApplyDimensions,
  onRemove,
  onSave,
  onSelectedDimensionsChange,
  saveError,
  savePending,
  selectedDimensions,
}: {
  apiKey: string;
  cadenceEnabled: boolean;
  cadenceWindowMs: number;
  changeError: Error | null;
  changePending: boolean;
  changeResult:
    | Awaited<ReturnType<typeof api.setEmbeddingDimensions>>
    | undefined;
  configured: boolean;
  embeddingDimensionOptions: number[];
  embeddingDimensions: number;
  mediaRuntime: MediaRuntimeInfo | undefined;
  onApiKeyChange: (value: string) => void;
  onCadenceEnabledChange: (enabled: boolean) => void;
  onCadenceWindowChange: (milliseconds: number) => void;
  onApplyDimensions: () => void;
  onRemove: () => void;
  onSave: () => void;
  onSelectedDimensionsChange: (value: number) => void;
  saveError: Error | null;
  savePending: boolean;
  selectedDimensions: number;
}) {
  return (
    <div className="settings-panel" role="tabpanel">
      <label className="setting-toggle" htmlFor="cadence-enabled">
        <input
          checked={cadenceEnabled}
          id="cadence-enabled"
          onChange={(event) => onCadenceEnabledChange(event.target.checked)}
          type="checkbox"
        />
        Cadence-gated bare shortcuts
      </label>
      <label htmlFor="cadence-window">Cadence window</label>
      <input
        disabled={!cadenceEnabled}
        id="cadence-window"
        max={1000}
        min={50}
        onChange={(event) => onCadenceWindowChange(Number(event.target.value))}
        step={10}
        type="number"
        value={cadenceWindowMs}
      />
      <p className="settings-hint">Milliseconds before a bare shortcut runs.</p>
      <label htmlFor="embedding-dimensions">Embedding dimensions</label>
      <select
        id="embedding-dimensions"
        onChange={(event) =>
          onSelectedDimensionsChange(Number(event.target.value))
        }
        value={selectedDimensions}
      >
        {embeddingDimensionOptions.map((dimensions) => (
          <option key={dimensions} value={dimensions}>
            {dimensions.toLocaleString()}
            {dimensions === 768 ? " · recommended balance" : ""}
          </option>
        ))}
      </select>
      <p className="settings-hint">
        Smaller sizes keep compatible Matryoshka prefixes. Increasing the size
        requires rescanning to generate the additional values.
      </p>
      {changeError ? (
        <p className="form-error">{errorMessage(changeError)}</p>
      ) : null}
      {changeResult ? (
        <p className="settings-success">
          Using {changeResult.embeddingDimensions.toLocaleString()} dimensions
          {changeResult.reindexRequired
            ? "; rescan folders to rebuild embeddings."
            : ". Existing embeddings remain usable."}
        </p>
      ) : null}
      <button
        className="secondary-button full-button"
        disabled={selectedDimensions === embeddingDimensions || changePending}
        onClick={onApplyDimensions}
        type="button"
      >
        {changePending ? (
          <LoaderCircle className="spin" size={16} />
        ) : (
          <CheckCircle2 size={16} />
        )}
        Apply vector size
      </button>
      <p className="settings-disclosure">
        Recall sends selected media content and normalized metadata to Google to
        create search vectors. Originals remain in their folders.
      </p>
      <label htmlFor="api-key">Gemini API key</label>
      <input
        id="api-key"
        onChange={(event) => onApiKeyChange(event.target.value)}
        placeholder={
          configured ? "Enter a replacement key" : "Paste your API key"
        }
        type="password"
        value={apiKey}
      />
      {saveError ? (
        <p className="form-error">{errorMessage(saveError)}</p>
      ) : null}
      <button
        className="primary-button full-button"
        disabled={!apiKey.trim() || savePending}
        onClick={onSave}
        type="button"
      >
        {savePending ? (
          <LoaderCircle className="spin" size={16} />
        ) : (
          <CheckCircle2 size={16} />
        )}
        Save and test connection
      </button>
      {configured ? (
        <button className="danger text-button" onClick={onRemove} type="button">
          Remove credential
        </button>
      ) : null}
      <small>
        Embedding model: gemini-embedding-2 ·{" "}
        {embeddingDimensions.toLocaleString()} dimensions
        <br />
        {mediaRuntime?.available
          ? `FFmpeg ${mediaRuntime.version ?? "detected"} · ${mediaRuntime.license ?? "license unknown"} · ${mediaRuntime.origin}`
          : "FFmpeg unavailable · video, audio, HEIC, and AVIF support is limited"}
      </small>
    </div>
  );
}

function UsagePanel({
  error,
  loading,
  summary,
}: {
  error: Error | null;
  loading: boolean;
  summary: Awaited<ReturnType<typeof api.apiUsage>> | undefined;
}) {
  if (loading) {
    return (
      <div className="usage-loading" role="tabpanel">
        <LoaderCircle className="spin" size={20} />
      </div>
    );
  }
  if (error) {
    return (
      <div className="settings-panel" role="tabpanel">
        <p className="form-error">{errorMessage(error)}</p>
      </div>
    );
  }
  if (!summary) {
    return null;
  }
  return (
    <div className="settings-panel usage-panel" role="tabpanel">
      <div className="usage-total">
        <span>Estimated spend</span>
        <strong>{formatApiCost(summary.thisMonth.estimatedCostUsd)}</strong>
        <span>This month</span>
      </div>
      <div className="usage-periods">
        <UsagePeriod label="Today" totals={summary.today} />
        <UsagePeriod label="All time" totals={summary.allTime} />
      </div>
      <div className="usage-meta">
        <div>
          <span>Requests this month</span>
          <strong>{summary.thisMonth.requestCount.toLocaleString()}</strong>
        </div>
        <div>
          <span>Input tokens this month</span>
          <strong>{summary.thisMonth.tokenCount.toLocaleString()}</strong>
        </div>
      </div>
      <p className="usage-note">
        Local estimate from successful Recall requests since{" "}
        {summary.trackedSince
          ? new Date(summary.trackedSince).toLocaleDateString()
          : "tracking began"}
        . Uses Gemini Embedding 2 paid-tier list prices from July 2026; Google
        billing is the source of truth.
      </p>
    </div>
  );
}

function UsagePeriod({
  label,
  totals,
}: {
  label: string;
  totals: { estimatedCostUsd: number; requestCount: number };
}) {
  return (
    <div>
      <span>{label}</span>
      <strong>{formatApiCost(totals.estimatedCostUsd)}</strong>
      <small>{totals.requestCount.toLocaleString()} requests</small>
    </div>
  );
}

function formatApiCost(value: number) {
  const digits = value > 0 && value < 0.01 ? 4 : 2;
  return new Intl.NumberFormat("en-US", {
    style: "currency",
    currency: "USD",
    minimumFractionDigits: digits,
    maximumFractionDigits: digits,
  }).format(value);
}

function Viewer({
  initialStartMs,
  item,
  onClose,
  onNext,
  onPrevious,
  showNavigation,
}: {
  initialStartMs: number | null;
  item: MediaSummary;
  onClose: () => void;
  onNext: () => void;
  onPrevious: () => void;
  showNavigation: boolean;
}) {
  const thumbnail = thumbnailSource(item.thumbnailUrl);
  const asset = useQuery({
    queryKey: ["media-asset", item.id],
    queryFn: async () => thumbnailSource(await api.mediaAssetPath(item.id)),
    enabled: item.availability === "available",
  });
  const mediaSource =
    item.mediaType === "image" ? (asset.data ?? thumbnail) : asset.data;
  return (
    <div
      aria-label={item.filename}
      aria-modal="true"
      className="viewer"
      role="dialog"
    >
      <button
        aria-label="Close viewer"
        className="viewer-close"
        onClick={onClose}
        type="button"
      >
        <X />
      </button>
      <div className="viewer-stage">
        <ViewerMedia
          initialStartMs={initialStartMs}
          item={item}
          mediaSource={mediaSource}
        />
        {showNavigation ? (
          <>
            <button
              aria-label="Previous media"
              className="viewer-navigation previous"
              onClick={onPrevious}
              type="button"
            >
              <ChevronLeft />
            </button>
            <button
              aria-label="Next media"
              className="viewer-navigation next"
              onClick={onNext}
              type="button"
            >
              <ChevronRight />
            </button>
          </>
        ) : null}
      </div>
      <aside className="viewer-inspector">
        <p className="eyebrow">{item.visualKind}</p>
        <h2>{item.filename}</h2>
        <p>{item.relativePath}</p>
        <dl>
          <dt>Status</dt>
          <dd>{statusLabel(item.indexStatus)}</dd>
          <dt>Availability</dt>
          <dd>{item.availability}</dd>
          <dt>Format</dt>
          <dd>
            {item.sourceFormat.toUpperCase()} · {item.mimeType}
          </dd>
          <dt>Presentation</dt>
          <dd>
            {item.visualKind}
            {item.frameCount
              ? ` · ${item.frameCount} frame${item.frameCount === 1 ? "" : "s"}`
              : ""}
          </dd>
          <dt>Dimensions</dt>
          <dd>{mediaDetailsLabel(item)}</dd>
          <dt>Captured</dt>
          <dd>
            {item.capturedAt ? new Date(item.capturedAt).toLocaleString() : "—"}
          </dd>
          <dt>Embedding input</dt>
          <dd>
            {embeddingTransformLabel(item.embeddingTransform)}
            {item.embeddingTruncated ? " · truncated" : ""}
          </dd>
        </dl>
        <button
          className="primary-button full-button"
          disabled={item.availability !== "available"}
          onClick={() => api.openOriginal(item.id)}
          type="button"
        >
          Open original
        </button>
        <button
          className="secondary-button full-button"
          disabled={item.availability !== "available"}
          onClick={() => api.revealOriginal(item.id)}
          type="button"
        >
          Reveal in Explorer
        </button>
      </aside>
    </div>
  );
}

function ViewerMedia({
  initialStartMs,
  item,
  mediaSource,
}: {
  initialStartMs: number | null;
  item: MediaSummary;
  mediaSource: string | null | undefined;
}) {
  if (!mediaSource) {
    return <ImageIcon size={64} />;
  }
  if (item.mediaType === "video") {
    return (
      // Source libraries do not provide caption sidecars. Recall preserves the
      // original media controls and does not fabricate inaccessible captions.
      // biome-ignore lint/a11y/useMediaCaption: no caption source exists
      <video
        controls
        onLoadedMetadata={(event) => {
          if (initialStartMs !== null) {
            event.currentTarget.currentTime = initialStartMs / 1000;
          }
        }}
        src={mediaSource}
      />
    );
  }
  if (item.mediaType === "audio") {
    return (
      <div className="audio-player">
        <Music size={64} />
        <strong>{item.title || item.filename}</strong>
        {item.artist ? <span>{item.artist}</span> : null}
        {/* biome-ignore lint/a11y/useMediaCaption: audio library files have no caption sidecars */}
        <audio
          controls
          onLoadedMetadata={(event) => {
            if (initialStartMs !== null) {
              event.currentTarget.currentTime = initialStartMs / 1000;
            }
          }}
          src={mediaSource}
        />
      </div>
    );
  }
  return (
    <img
      alt={item.filename}
      height={item.height ?? 512}
      src={mediaSource}
      width={item.width ?? 512}
    />
  );
}

function ErrorBanner({ error }: { error: unknown }) {
  return (
    <div className="error-banner">
      <AlertTriangle size={16} />
      {errorMessage(error)}
    </div>
  );
}

function loadLibraryMedia(
  showMissing: boolean,
  sourceId: string | undefined,
  mediaType: MediaType | undefined,
  offset: number,
  limit: number
) {
  if (showMissing) {
    return api.missingMedia(sourceId, mediaType, offset, limit);
  }
  return api.media(sourceId, mediaType, offset, limit);
}

function resolveVisibleItems(
  showMissing: boolean,
  query: string,
  search: SearchResponse | undefined,
  media: { pages: Page<MediaSummary>[] } | undefined
) {
  if (query && !showMissing) {
    return search?.results.map((result) => result.item) ?? [];
  }
  return media?.pages.flatMap((page) => page.items) ?? [];
}

function resolveContentHeader(
  showMissing: boolean,
  query: string,
  sources: Source[] | undefined,
  selectedSource: string | undefined,
  searchCount: number,
  mediaCount: number
) {
  if (showMissing) {
    return {
      eyebrow: "Unavailable originals",
      subtitle: `${mediaCount} missing items`,
      title: "Missing media",
    };
  }
  if (query) {
    return {
      eyebrow: "Search results",
      subtitle: `${searchCount} semantic matches`,
      title: `“${query}”`,
    };
  }
  return {
    eyebrow: "Your library",
    subtitle: `${mediaCount} referenced items`,
    title: selectedSourceName(sources, selectedSource),
  };
}

function selectedSourceName(
  sources: { id: string; name: string }[] | undefined,
  id: string | undefined
) {
  return id
    ? (sources?.find((source) => source.id === id)?.name ?? "Source")
    : "All media";
}

function statusLabel(status: MediaSummary["indexStatus"]) {
  return status.replace("_", " ");
}

function mediaDetailsLabel(item: MediaSummary) {
  if (item.mediaType === "audio") {
    return item.artist || item.album || "Audio";
  }

  if (item.width && item.height) {
    return `${item.width} × ${item.height}`;
  }

  return "—";
}

function filterLabel(filter: LibraryFilter) {
  if (filter === "image") {
    return "Photos";
  }
  if (filter === "video") {
    return "Videos";
  }
  if (filter === "audio") {
    return "Audio";
  }
  return "All";
}

function embeddingTransformLabel(
  transform: MediaSummary["embeddingTransform"]
) {
  switch (transform) {
    case "original":
      return "Original file";
    case "still_image_transcode":
      return "Optimized image derivative";
    case "animation_transcode":
      return "MP4 animation derivative";
    case "video_transcode":
      return "MP4 video derivative";
    case "video_clip":
      return "MP4 video clip";
    case "audio_transcode":
      return "AAC audio derivative";
    case "audio_clip":
      return "AAC audio segment";
    default:
      return "Not prepared";
  }
}

function adjacentItem(
  items: MediaSummary[],
  currentId: string,
  direction: -1 | 1
) {
  const index = items.findIndex((item) => item.id === currentId);
  if (index < 0 || items.length === 0) {
    return null;
  }
  return items[(index + direction + items.length) % items.length] ?? null;
}

export const Component = HomePage;
