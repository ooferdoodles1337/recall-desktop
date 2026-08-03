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
  useLayoutEffect,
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
  type FolderGroup,
  type IndexFailure,
  type MediaRuntimeInfo,
  type MediaSummary,
  type MediaType,
  type Operation,
  type Page,
  type QueueSnapshot,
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
  "failures",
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

function inspectorSideForCard(card: HTMLElement, workspace: HTMLElement) {
  const cardBounds = card.getBoundingClientRect();
  const workspaceBounds = workspace.getBoundingClientRect();
  return cardBounds.left + cardBounds.width / 2 >
    workspaceBounds.left + workspaceBounds.width / 2
    ? ("left" as const)
    : ("right" as const);
}

function resolveKeyboardScope({
  confirmation,
  mandatorySetup,
  settings,
}: {
  confirmation: boolean;
  mandatorySetup: boolean;
  settings: boolean;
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
  return "workspace" as const;
}

// biome-ignore lint/complexity/noExcessiveCognitiveComplexity: the workspace coordinates independent query, selection, queue, and dialog states.
export function HomePage() {
  const queryClient = useQueryClient();
  const [selectedSource, setSelectedSource] = useState<string | undefined>();
  const [selectedGroup, setSelectedGroup] = useState<string | undefined>();
  const [groupName, setGroupName] = useState("");
  const [showMissing, setShowMissing] = useState(false);
  const [showIssues, setShowIssues] = useState(false);
  const [issueSource, setIssueSource] = useState("");
  const [issueCategory, setIssueCategory] = useState("");
  const [issueStage, setIssueStage] = useState("");
  const [includeResolvedIssues, setIncludeResolvedIssues] = useState(false);
  const [selectedFailureIds, setSelectedFailureIds] = useState<Set<string>>(
    () => new Set()
  );
  const [libraryFilter, setLibraryFilter] = useState<LibraryFilter>("all");
  const [queryText, setQueryText] = useState("");
  const [activeQuery, setActiveQuery] = useState("");
  const [selectedItemId, setSelectedItemId] = useState<string | null>(null);
  const [selectedItem, setSelectedItem] = useState<MediaSummary | null>(null);
  const [inspectorSide, setInspectorSide] = useState<"left" | "right">("right");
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
  const selectionAnchorRef = useRef<{ id: string; top: number } | null>(null);
  const inspectItem = useCallback((item: MediaSummary) => {
    const card = gridRef.current?.querySelector<HTMLElement>(
      `[data-media-id="${CSS.escape(item.id)}"]`
    );
    const workspace = gridRef.current?.closest<HTMLElement>(".workspace");
    if (card && workspace) {
      selectionAnchorRef.current = {
        id: item.id,
        top: card.getBoundingClientRect().top,
      };
      setInspectorSide(inspectorSideForCard(card, workspace));
    }
    setSelectedItemId(item.id);
    setSelectedItem(item);
  }, []);

  useLayoutEffect(() => {
    const anchor = selectionAnchorRef.current;
    if (!(anchor && selectedItemId === anchor.id)) {
      return;
    }
    const card = gridRef.current?.querySelector<HTMLElement>(
      `[data-media-id="${CSS.escape(anchor.id)}"]`
    );
    const workspace = gridRef.current?.closest<HTMLElement>(".workspace");
    if (card && workspace) {
      const verticalShift = card.getBoundingClientRect().top - anchor.top;
      if (Math.abs(verticalShift) > 0.5) {
        workspace.scrollTop += verticalShift;
      }
    }
    selectionAnchorRef.current = null;
  }, [selectedItemId]);

  useEffect(() => {
    if (!selectedItemId) {
      return;
    }
    const updateInspectorSide = () => {
      const card = gridRef.current?.querySelector<HTMLElement>(
        `[data-media-id="${CSS.escape(selectedItemId)}"]`
      );
      const workspace = gridRef.current?.closest<HTMLElement>(".workspace");
      if (card && workspace) {
        setInspectorSide(inspectorSideForCard(card, workspace));
      }
    };
    updateInspectorSide();
    window.addEventListener("resize", updateInspectorSide);
    return () => window.removeEventListener("resize", updateInspectorSide);
  }, [selectedItemId]);

  const closeInspector = useCallback(() => {
    const selectedId = selectedItemId;
    selectionAnchorRef.current = null;
    setSelectedItem(null);
    if (selectedId) {
      requestAnimationFrame(() => {
        gridRef.current
          ?.querySelector<HTMLElement>(
            `[data-media-id="${CSS.escape(selectedId)}"]`
          )
          ?.focus();
      });
    }
  }, [selectedItemId]);

  const status = useQuery({ queryKey: ["status"], queryFn: api.status });
  const embeddingSettings = resolvedEmbeddingSettings(status.data);
  const sources = useQuery({ queryKey: ["sources"], queryFn: api.sources });
  const groups = useQuery({ queryKey: ["groups"], queryFn: api.groups });
  const operations = useQuery({
    queryKey: ["operations"],
    queryFn: api.operations,
  });
  const queue = useQuery({
    queryKey: ["queue"],
    queryFn: api.queue,
    refetchInterval: 2000,
  });
  const failures = useQuery({
    queryKey: [
      "failures",
      issueSource,
      issueCategory,
      issueStage,
      includeResolvedIssues,
    ],
    queryFn: () =>
      api.failures({
        sourceId: issueSource || undefined,
        category: issueCategory || undefined,
        stage: issueStage || undefined,
        includeResolved: includeResolvedIssues,
      }),
    refetchInterval: showIssues ? 5000 : false,
  });
  const retryFailures = useMutation({
    mutationFn: (failureIds: string[]) => api.retryFailures(failureIds),
    onSuccess: () => {
      setSelectedFailureIds(new Set());
      invalidateQueryKeys(queryClient, [
        "failures",
        "queue",
        "operations",
        "media",
      ]);
    },
  });
  const setLanePaused = useMutation({
    mutationFn: ({
      lane,
      paused,
    }: {
      lane: "local" | "embedding";
      paused: boolean;
    }) => api.setLanePaused(lane, paused),
    onSuccess: (snapshot) => queryClient.setQueryData(["queue"], snapshot),
  });
  const embeddingBatches = useQuery({
    queryKey: ["embedding-batches"],
    queryFn: api.embeddingBatches,
    refetchInterval: 30_000,
  });
  const mediaType = libraryFilter === "all" ? undefined : libraryFilter;
  const media = useInfiniteQuery({
    queryKey: ["media", selectedSource, selectedGroup, mediaType, showMissing],
    queryFn: ({ pageParam }) =>
      loadLibraryMedia(
        showMissing,
        selectedSource,
        mediaType,
        pageParam,
        MEDIA_PAGE_SIZE,
        selectedGroup
      ),
    initialPageParam: 0,
    getNextPageParam: (lastPage) => {
      const nextOffset = lastPage.offset + lastPage.items.length;
      return nextOffset < lastPage.total ? nextOffset : undefined;
    },
  });
  const searchResults = useQuery({
    queryKey: ["search", activeQuery, mediaType, selectedGroup],
    queryFn: () => api.search(activeQuery, mediaType, selectedGroup),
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
  const createGroup = useMutation({
    mutationFn: (name: string) => api.createGroup(name),
    onSuccess: (group) => {
      setGroupName("");
      setSelectedGroup(group.id);
      setSelectedSource(undefined);
      queryClient.invalidateQueries({ queryKey: ["groups"] });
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

  const openItem = useCallback((item: MediaSummary) => {
    setSelectedItemId(item.id);
    setSelectedItem(item);
    api
      .openOriginal(item.id)
      .then(() => setCommandStatus("Opened original"))
      .catch((error) => setCommandStatus(errorMessage(error)));
  }, []);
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
    mandatorySetup: false,
    settings: showShortcuts || showSettings,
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
    onCloseScope: () => {
      if (sourceToRemove) {
        setSourceToRemove(null);
      } else if (showShortcuts) {
        setShowShortcuts(false);
      } else if (showSettings) {
        setShowSettings(false);
      } else if (selectedItem) {
        closeInspector();
      }
    },
    openOriginal: (id) => {
      runItemCommand(api.openOriginal, id, () => "Opened original").catch(
        () => undefined
      );
    },
    openPreview: inspectItem,
    openSettings: () => setShowSettings(true),
    openShortcuts: () => setShowShortcuts(true),
    revealOriginal: (id) => {
      runItemCommand(api.revealOriginal, id, () => "Revealed original").catch(
        () => undefined
      );
    },
    scope: keyboardScope,
    searchRef,
    selectItem: (id) => {
      setSelectedItemId(id);
      if (selectedItem) {
        const item = items.find((candidate) => candidate.id === id);
        if (item) {
          inspectItem(item);
        }
      }
    },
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
        groupName={groupName}
        groupPending={createGroup.isPending}
        groups={groups.data ?? []}
        issueCount={queue.data?.activeIssueCount ?? 0}
        mediaCount={status.data?.mediaCount ?? 0}
        onAddSource={() => addSource.mutate()}
        onCreateGroup={(name) => createGroup.mutate(name)}
        onGroupNameChange={setGroupName}
        onOpenSettings={() => setShowSettings(true)}
        onRemoveSource={setSourceToRemove}
        onSelectGroup={(groupId) => {
          setSelectedGroup(groupId);
          setSelectedSource(undefined);
          setShowMissing(false);
          setShowIssues(false);
        }}
        onSelectIssues={() => {
          setActiveQuery("");
          setSelectedSource(undefined);
          setSelectedGroup(undefined);
          setShowMissing(false);
          setShowIssues(true);
          setSelectedItem(null);
          setSelectedItemId(null);
        }}
        onSelectMissing={() => {
          setActiveQuery("");
          setSelectedSource(undefined);
          setShowMissing(true);
          setShowIssues(false);
        }}
        onSelectSource={(sourceId) => {
          setSelectedSource(sourceId);
          setSelectedGroup(undefined);
          setShowMissing(false);
          setShowIssues(false);
        }}
        selectedGroup={selectedGroup}
        selectedSource={selectedSource}
        showIssues={showIssues}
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
              disabled={!isConfigured}
              onChange={(event) => setQueryText(event.target.value)}
              placeholder={
                isConfigured
                  ? "Describe a scene, sound, artist, date, or folder…"
                  : "Configure Gemini to search"
              }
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
            disabled={addSource.isPending}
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
          onOpenIssues={() => setShowIssues(true)}
          retryable={retryableOperation}
        />
        {queue.data && hasQueueActivity(queue.data) ? (
          <QueueControls
            onToggle={(lane, paused) => setLanePaused.mutate({ lane, paused })}
            pending={setLanePaused.isPending}
            snapshot={queue.data}
          />
        ) : null}
        {addSource.error ? <ErrorBanner error={addSource.error} /> : null}
        {showIssues ? (
          <IssuesView
            category={issueCategory}
            failures={failures.data ?? []}
            includeResolved={includeResolvedIssues}
            loading={failures.isLoading}
            onCategoryChange={setIssueCategory}
            onIncludeResolvedChange={setIncludeResolvedIssues}
            onRetry={(ids) => retryFailures.mutate(ids)}
            onReveal={(mediaId) => api.revealOriginal(mediaId)}
            onSelectionChange={setSelectedFailureIds}
            onSourceChange={setIssueSource}
            onStageChange={setIssueStage}
            retryPending={retryFailures.isPending}
            selectedIds={selectedFailureIds}
            source={issueSource}
            sources={sources.data ?? []}
            stage={issueStage}
          />
        ) : (
          <>
            <PartialSearchNotice
              active={Boolean(activeQuery)}
              incomplete={Boolean(searchResults.data?.incomplete)}
            />

            <div className="content-header">
              <h1>{contentHeader.title}</h1>
              <div className="header-actions">
                <span className="result-count">{contentHeader.subtitle}</span>
                {selectedSource ? (
                  <button
                    className="rescan-button"
                    disabled={
                      Boolean(activeOperation) || rescanSource.isPending
                    }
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
                  {(["all", "image", "video", "audio"] as const).map(
                    (filter) => (
                      <button
                        className={libraryFilter === filter ? "active" : ""}
                        key={filter}
                        onClick={() => setLibraryFilter(filter)}
                        type="button"
                      >
                        {filterLabel(filter)}
                      </button>
                    )
                  )}
                </fieldset>
              </div>
            </div>

            <MediaContent
              error={activeQuery ? searchResults.error : media.error}
              gridRef={gridRef}
              hasMore={!activeQuery && media.hasNextPage}
              items={items}
              loading={activeQuery ? searchResults.isLoading : media.isLoading}
              loadingMore={media.isFetchingNextPage}
              onAdd={addSource.mutate}
              onLoadMore={loadMoreMedia}
              onOpen={openItem}
              onSelect={inspectItem}
              selectedItemId={selectedItemId}
            />
          </>
        )}
      </section>

      {selectedItem ? (
        <SideInspector
          failure={failures.data?.find(
            (failure) =>
              failure.mediaId === selectedItem.id && !failure.resolvedAt
          )}
          item={selectedItem}
          onClose={closeInspector}
          onRetry={(failureId) => retryFailures.mutate([failureId])}
          onSaved={(item) => {
            setSelectedItem(item);
            queryClient.invalidateQueries({ queryKey: ["media"] });
            queryClient.invalidateQueries({ queryKey: ["search"] });
          }}
          retryPending={retryFailures.isPending}
          side={inspectorSide}
        />
      ) : null}

      <div aria-live="polite" className="command-status" role="status">
        {commandStatus}
      </div>

      <WorkspaceDialogs
        cadenceEnabled={cadenceEnabled}
        cadenceWindowMs={cadenceWindowMs}
        credentialStatus={credentialStatus}
        embeddingDimensionOptions={embeddingSettings.options}
        embeddingDimensions={embeddingSettings.dimensions}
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
        onConfirmRemove={(sourceId) => removeSource.mutate(sourceId)}
        onDismissRemove={() => setSourceToRemove(null)}
        removePending={removeSource.isPending}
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
  onCloseSettings,
  onCadenceEnabledChange,
  onCadenceWindowChange,
  onConfirmRemove,
  onDismissRemove,
  removePending,
  showSettings,
  sourceToRemove,
}: {
  cadenceEnabled: boolean;
  cadenceWindowMs: number;
  credentialStatus: CredentialStatus | undefined;
  embeddingDimensionOptions: number[];
  embeddingDimensions: number;
  mediaRuntime: MediaRuntimeInfo | undefined;
  onCloseSettings: () => void;
  onCadenceEnabledChange: (enabled: boolean) => void;
  onCadenceWindowChange: (milliseconds: number) => void;
  onConfirmRemove: (sourceId: string) => void;
  onDismissRemove: () => void;
  removePending: boolean;
  showSettings: boolean;
  sourceToRemove: Source | null;
}) {
  const configured = credentialStatus === "configured";

  return (
    <>
      {showSettings ? (
        <SettingsDialog
          cadenceEnabled={cadenceEnabled}
          cadenceWindowMs={cadenceWindowMs}
          configured={configured}
          dismissible
          embeddingDimensionOptions={embeddingDimensionOptions}
          embeddingDimensions={embeddingDimensions}
          mediaRuntime={mediaRuntime}
          onCadenceEnabledChange={onCadenceEnabledChange}
          onCadenceWindowChange={onCadenceWindowChange}
          onClose={onCloseSettings}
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
  onOpenIssues,
  retryable,
}: {
  active: Operation | undefined;
  batch: EmbeddingBatchJob | undefined;
  onOpenIssues: () => void;
  retryable: Operation | undefined;
}) {
  if (active) {
    return <OperationBanner operation={active} />;
  }
  if (retryable) {
    return (
      <RetryOperationBanner onOpenIssues={onOpenIssues} operation={retryable} />
    );
  }
  if (batch) {
    return <EmbeddingBatchBanner batch={batch} />;
  }
  return null;
}

function QueueControls({
  onToggle,
  pending,
  snapshot,
}: {
  onToggle: (lane: "local" | "embedding", paused: boolean) => void;
  pending: boolean;
  snapshot: QueueSnapshot;
}) {
  return (
    <section aria-label="Indexing queue" className="queue-controls">
      {(["local", "embedding"] as const).map((lane) => {
        const state = snapshot[lane];
        return (
          <div key={lane}>
            <strong>
              {lane === "local" ? "Local indexing" : "Embeddings"}
            </strong>
            <span>
              {state.active} active · {state.queued} queued · {state.failed}{" "}
              failed
            </span>
            <button
              disabled={pending}
              onClick={() => onToggle(lane, !state.paused)}
              type="button"
            >
              {state.paused ? "Resume" : "Pause"}
            </button>
          </div>
        );
      })}
    </section>
  );
}

function hasQueueActivity(snapshot: QueueSnapshot) {
  return (["local", "embedding"] as const).some((lane) => {
    const state = snapshot[lane];
    return (
      state.active > 0 || state.queued > 0 || state.failed > 0 || state.paused
    );
  });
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
  groupName,
  groupPending,
  groups,
  issueCount,
  mediaCount,
  onAddSource,
  onCreateGroup,
  onGroupNameChange,
  onOpenSettings,
  onRemoveSource,
  onSelectIssues,
  onSelectMissing,
  onSelectSource,
  onSelectGroup,
  selectedGroup,
  selectedSource,
  showIssues,
  showMissing,
  sources,
  sourcesLoading,
}: {
  addingSource: boolean;
  configured: boolean;
  groupName: string;
  groupPending: boolean;
  groups: FolderGroup[];
  issueCount: number;
  mediaCount: number;
  onAddSource: () => void;
  onCreateGroup: (name: string) => void;
  onGroupNameChange: (name: string) => void;
  onOpenSettings: () => void;
  onRemoveSource: (source: Source) => void;
  onSelectIssues: () => void;
  onSelectMissing: () => void;
  onSelectSource: (sourceId: string | undefined) => void;
  onSelectGroup: (groupId: string) => void;
  selectedGroup: string | undefined;
  selectedSource: string | undefined;
  showIssues: boolean;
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
          className={`nav-item ${selectedSource || selectedGroup || showMissing || showIssues ? "" : "active"}`}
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
        <button
          className={`nav-item ${showIssues ? "active" : ""}`}
          onClick={onSelectIssues}
          type="button"
        >
          <AlertTriangle size={16} /> Issues
          {issueCount > 0 ? <span>{issueCount}</span> : null}
        </button>
      </nav>
      <nav aria-label="Groups" className="nav-section">
        <div className="nav-heading-row">
          <p className="nav-heading">Groups</p>
          <button
            aria-label="Create group"
            className="icon-button"
            disabled={groupPending || !groupName.trim()}
            onClick={() => onCreateGroup(groupName.trim())}
            type="button"
          >
            <FolderPlus size={15} />
          </button>
        </div>
        <input
          aria-label="Group name"
          onChange={(event) => onGroupNameChange(event.target.value)}
          placeholder="New group"
          value={groupName}
        />
        {groups.map((group) => (
          <button
            className={`nav-item ${selectedGroup === group.id ? "active" : ""}`}
            key={group.id}
            onClick={() => onSelectGroup(group.id)}
            type="button"
          >
            <Folder size={16} />
            <span className="source-name">{group.name}</span>
          </button>
        ))}
      </nav>
      <nav aria-label="Sources" className="nav-section source-list">
        <div className="nav-heading-row">
          <p className="nav-heading">Sources</p>
          <button
            aria-label="Add source"
            className="icon-button"
            disabled={addingSource}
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

function IssuesView({
  category,
  failures,
  includeResolved,
  loading,
  onCategoryChange,
  onIncludeResolvedChange,
  onRetry,
  onReveal,
  onSelectionChange,
  onSourceChange,
  onStageChange,
  retryPending,
  selectedIds,
  source,
  sources,
  stage,
}: {
  category: string;
  failures: IndexFailure[];
  includeResolved: boolean;
  loading: boolean;
  onCategoryChange: (value: string) => void;
  onIncludeResolvedChange: (value: boolean) => void;
  onRetry: (ids: string[]) => void;
  onReveal: (mediaId: string) => Promise<void>;
  onSelectionChange: (ids: Set<string>) => void;
  onSourceChange: (value: string) => void;
  onStageChange: (value: string) => void;
  retryPending: boolean;
  selectedIds: Set<string>;
  source: string;
  sources: Source[];
  stage: string;
}) {
  const activeFailures = failures.filter((failure) => !failure.resolvedAt);
  const toggle = (id: string) => {
    const next = new Set(selectedIds);
    if (next.has(id)) {
      next.delete(id);
    } else {
      next.add(id);
    }
    onSelectionChange(next);
  };
  return (
    <section className="issues-view">
      <header className="issues-header">
        <h1>Issues</h1>
        <span className="result-count">{activeFailures.length} active</span>
      </header>
      <div className="issues-toolbar">
        <select
          aria-label="Issue source"
          onChange={(event) => onSourceChange(event.target.value)}
          value={source}
        >
          <option value="">All sources</option>
          {sources.map((item) => (
            <option key={item.id} value={item.id}>
              {item.name}
            </option>
          ))}
        </select>
        <select
          aria-label="Issue category"
          onChange={(event) => onCategoryChange(event.target.value)}
          value={category}
        >
          <option value="">All categories</option>
          <option value="unreadable_file">Unreadable file</option>
          <option value="unsupported_format">Unsupported format</option>
          <option value="filesystem">Filesystem</option>
          <option value="provider">Provider</option>
          <option value="runtime">Runtime</option>
        </select>
        <select
          aria-label="Issue stage"
          onChange={(event) => onStageChange(event.target.value)}
          value={stage}
        >
          <option value="">All stages</option>
          <option value="local">Local</option>
          <option value="embedding">Embedding</option>
        </select>
        <label className="resolved-toggle">
          <input
            checked={includeResolved}
            onChange={(event) => onIncludeResolvedChange(event.target.checked)}
            type="checkbox"
          />
          Resolved
        </label>
        <button
          className="primary-button"
          disabled={selectedIds.size === 0 || retryPending}
          onClick={() => onRetry([...selectedIds])}
          type="button"
        >
          {retryPending ? <LoaderCircle className="spin" size={16} /> : null}
          Retry selected
        </button>
      </div>
      {loading ? (
        <div className="issues-empty">
          <LoaderCircle className="spin" />
        </div>
      ) : null}
      {!loading && failures.length === 0 ? (
        <div className="issues-empty">
          <CheckCircle2 size={28} />
          <h2>No issues</h2>
        </div>
      ) : null}
      {failures.length > 0 ? (
        <ul className="issues-list">
          {failures.map((failure) => (
            <li
              className={failure.resolvedAt ? "resolved" : ""}
              key={failure.id}
            >
              <input
                aria-label={`Select ${failure.relativePath ?? "issue"}`}
                checked={selectedIds.has(failure.id)}
                disabled={Boolean(failure.resolvedAt)}
                onChange={() => toggle(failure.id)}
                type="checkbox"
              />
              <div className="issue-main">
                <strong>{failureReason(failure)}</strong>
                <span>{failure.relativePath ?? failure.sourceName}</span>
                <small>
                  {failure.sourceName} · {failure.stage} ·{" "}
                  {failure.occurrenceCount}{" "}
                  {failure.occurrenceCount === 1 ? "attempt" : "attempts"}
                </small>
                <details>
                  <summary>Technical details</summary>
                  <code>{failure.error}</code>
                </details>
              </div>
              <div className="issue-actions">
                {failure.mediaId ? (
                  <button
                    className="secondary-button"
                    onClick={() => onReveal(failure.mediaId as string)}
                    type="button"
                  >
                    Reveal
                  </button>
                ) : null}
                {failure.resolvedAt ? null : (
                  <button
                    className="secondary-button"
                    disabled={retryPending}
                    onClick={() => onRetry([failure.id])}
                    type="button"
                  >
                    Retry
                  </button>
                )}
              </div>
            </li>
          ))}
        </ul>
      ) : null}
    </section>
  );
}

const MediaContent = memo(function MediaContent({
  error,
  hasMore,
  items,
  loading,
  loadingMore,
  onAdd,
  onLoadMore,
  onOpen,
  onSelect,
  selectedItemId,
  gridRef,
}: {
  error: unknown;
  hasMore: boolean;
  items: MediaSummary[];
  loading: boolean;
  loadingMore: boolean;
  onAdd: () => void;
  onLoadMore: () => void;
  onOpen: (item: MediaSummary) => void;
  onSelect: (item: MediaSummary) => void;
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
        <h2>Add your first media folder</h2>
        <button className="primary-button" onClick={onAdd} type="button">
          <FolderPlus size={16} />
          Choose folder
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
  onSelect: (item: MediaSummary) => void;
  selected: boolean;
}) {
  const thumbnail = thumbnailSource(item.thumbnailUrl);
  return (
    <button
      aria-pressed={selected}
      className={`media-card ${selected ? "selected" : ""}`}
      data-media-id={item.id}
      onClick={() => onSelect(item)}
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

function RetryOperationBanner({
  onOpenIssues,
  operation,
}: {
  onOpenIssues: () => void;
  operation: Operation;
}) {
  return (
    <div className="operation-banner operation-failed">
      <AlertTriangle size={17} />
      <div>
        <strong>Indexing finished with {operation.failedItems} failed</strong>
      </div>
      <div />
      <span className="operation-count">
        {operation.completedItems}/{operation.totalItems} processed
      </span>
      <button
        aria-label="View indexing issues"
        onClick={onOpenIssues}
        type="button"
      >
        View issues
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

function SideInspector({
  failure,
  item,
  onClose,
  onRetry,
  onSaved,
  retryPending,
  side,
}: {
  failure: IndexFailure | undefined;
  item: MediaSummary;
  onClose: () => void;
  onRetry: (failureId: string) => void;
  onSaved: (item: MediaSummary) => void;
  retryPending: boolean;
  side: "left" | "right";
}) {
  const [note, setNote] = useState(item.userNote);
  const saveNote = useMutation({
    mutationFn: () => api.saveMediaNote(item.id, note),
    onSuccess: onSaved,
  });
  useEffect(() => setNote(item.userNote), [item.userNote]);
  return (
    <aside
      aria-label={`${item.filename} inspector`}
      className={`side-inspector ${side}`}
    >
      <header>
        <h2 title={item.filename}>{item.filename}</h2>
        <button aria-label="Close inspector" onClick={onClose} type="button">
          <X size={18} />
        </button>
      </header>
      <dl>
        <dt>Status</dt>
        <dd>{statusLabel(item.indexStatus)}</dd>
        <dt>Availability</dt>
        <dd>{item.availability}</dd>
        <dt>Format</dt>
        <dd>{item.sourceFormat.toUpperCase()}</dd>
        <dt>Dimensions</dt>
        <dd>{mediaDetailsLabel(item)}</dd>
        <dt>Path</dt>
        <dd>{item.relativePath}</dd>
      </dl>
      {failure ? (
        <section className="inspector-issue">
          <strong>{failureReason(failure)}</strong>
          <span>
            {failure.occurrenceCount}{" "}
            {failure.occurrenceCount === 1 ? "attempt" : "attempts"}
          </span>
          <details>
            <summary>Technical details</summary>
            <code>{failure.error}</code>
          </details>
          <button
            className="secondary-button full-button"
            disabled={retryPending}
            onClick={() => onRetry(failure.id)}
            type="button"
          >
            {retryPending ? <LoaderCircle className="spin" size={16} /> : null}
            Retry indexing
          </button>
        </section>
      ) : null}
      {!failure && item.indexError ? (
        <p className="error-banner">{item.indexError}</p>
      ) : null}
      <label htmlFor={`note-${item.id}`}>Note</label>
      <textarea
        id={`note-${item.id}`}
        maxLength={4000}
        onChange={(event) => setNote(event.target.value)}
        rows={5}
        value={note}
      />
      {item.noteEmbeddingState === "current" ? null : (
        <div className="note-state">{item.noteEmbeddingState}</div>
      )}
      {saveNote.error ? <ErrorBanner error={saveNote.error} /> : null}
      <button
        className="primary-button full-button"
        disabled={saveNote.isPending || note.trim() === item.userNote}
        onClick={() => saveNote.mutate()}
        type="button"
      >
        {saveNote.isPending ? (
          <LoaderCircle className="spin" size={16} />
        ) : null}
        Save note
      </button>
      <button
        className="secondary-button full-button"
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
  limit: number,
  groupId?: string
) {
  if (showMissing) {
    return api.missingMedia(sourceId, mediaType, offset, limit);
  }
  return api.media(sourceId, mediaType, offset, limit, groupId);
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
      subtitle: `${mediaCount} missing items`,
      title: "Missing media",
    };
  }
  if (query) {
    return {
      subtitle: `${searchCount} semantic matches`,
      title: `“${query}”`,
    };
  }
  return {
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

function failureReason(failure: IndexFailure) {
  const labels: Record<string, string> = {
    credentials_missing: "Gemini credentials missing",
    decode_failed: "Couldn’t decode file",
    empty_file: "Empty file",
    filesystem_error: "Filesystem error",
    metadata_unreadable: "Couldn’t read metadata",
    network_error: "Network error",
    provider_error: "Provider error",
    quota_exceeded: "Provider quota exceeded",
    runtime_error: "Runtime error",
    runtime_unavailable: "Media runtime unavailable",
    unsupported_format: "Unsupported format",
  };
  return labels[failure.diagnosticCode] ?? "Couldn’t index file";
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

export const Component = HomePage;
