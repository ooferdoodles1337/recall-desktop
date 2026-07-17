import { type RefObject, useEffect, useRef } from "react";
import type { MediaSummary } from "@/lib/recall-api";
import type { KeyboardScope } from "./command-types";
import { focusResult, resultDestination } from "./use-result-navigation";

const NAVIGATION_KEYS = new Set([
  "ArrowLeft",
  "ArrowRight",
  "ArrowUp",
  "ArrowDown",
  "Home",
  "End",
  "PageUp",
  "PageDown",
]);
const APPLE_PLATFORM = /Mac|iPhone|iPad/;
const FILTER_KEY = /^[1-4]$/;

function lastItem<T>(items: T[]) {
  let last: T | undefined;
  for (const item of items) {
    last = item;
  }
  return last;
}

function isEditable(target: EventTarget | null) {
  const element = target instanceof HTMLElement ? target : null;
  return Boolean(
    element?.isContentEditable ||
      element?.matches("input, textarea, select") ||
      element?.closest("audio, video")
  );
}

function isMediaControl(target: EventTarget | null) {
  return (
    target instanceof HTMLElement && Boolean(target.closest("audio, video"))
  );
}

function isPrintable(event: KeyboardEvent) {
  return (
    event.key.length === 1 &&
    !event.isComposing &&
    !["Dead", "Process", "Unidentified"].includes(event.key)
  );
}

function trapModalTab(event: KeyboardEvent) {
  const modal = document.querySelector<HTMLElement>(
    "[aria-modal='true']:last-of-type"
  );
  if (!modal) {
    return;
  }
  const focusable = [
    ...modal.querySelectorAll<HTMLElement>(
      "button:not(:disabled), input:not(:disabled), select:not(:disabled), textarea:not(:disabled), [tabindex]:not([tabindex='-1'])"
    ),
  ];
  if (focusable.length === 0) {
    return;
  }
  const first = focusable[0];
  const last = lastItem(focusable);
  if (!modal.contains(document.activeElement)) {
    event.preventDefault();
    (event.shiftKey ? last : first)?.focus();
  } else if (event.shiftKey && document.activeElement === first) {
    event.preventDefault();
    last?.focus();
  } else if (!event.shiftKey && document.activeElement === last) {
    event.preventDefault();
    first.focus();
  }
}

interface KeyboardRouterOptions {
  addFolder: () => void;
  cadenceEnabled: boolean;
  cadenceWindowMs: number;
  clearSearch: () => void;
  copyFile: (id: string) => void;
  copyPath: (id: string) => void;
  draftQuery: string;
  enabled: boolean;
  gridRef: RefObject<HTMLUListElement | null>;
  items: MediaSummary[];
  navigateViewer: (direction: -1 | 1) => void;
  onCloseScope: () => void;
  openOriginal: (id: string) => void;
  openPreview: (item: MediaSummary) => void;
  openSettings: () => void;
  openShortcuts: () => void;
  revealOriginal: (id: string) => void;
  scope: KeyboardScope;
  searchRef: RefObject<HTMLInputElement | null>;
  selectedItemId: string | null;
  selectItem: (id: string) => void;
  setDraftQuery: (query: string) => void;
  setFilter: (filter: "all" | "image" | "video" | "audio") => void;
  submitSearch: (focusAfter?: "first" | "last") => void;
  submittedQuery: string;
}

export function useKeyboardRouter(options: KeyboardRouterOptions) {
  const latest = useRef(options);
  const pendingSlash = useRef<number | null>(null);
  latest.current = options;

  useEffect(() => {
    const cancelPending = () => {
      if (pendingSlash.current !== null) {
        window.clearTimeout(pendingSlash.current);
      }
      pendingSlash.current = null;
    };
    const focusSearch = (select = false) => {
      const { searchRef } = latest.current;
      searchRef.current?.focus();
      if (select) {
        searchRef.current?.select();
      }
    };
    const insertSearch = (text: string) => {
      const current = latest.current;
      current.setDraftQuery(current.draftQuery + text);
      focusSearch();
      requestAnimationFrame(() => {
        const input = current.searchRef.current;
        input?.setSelectionRange(input.value.length, input.value.length);
      });
    };
    // The router is intentionally a single precedence-ordered state machine.
    // biome-ignore lint/complexity/noExcessiveCognitiveComplexity: splitting key precedence across handlers risks shortcut leakage between scopes
    const handle = (event: KeyboardEvent) => {
      const current = latest.current;
      if (!current.enabled || event.defaultPrevented) {
        return;
      }
      const mod = APPLE_PLATFORM.test(navigator.platform)
        ? event.metaKey
        : event.ctrlKey;
      const editable = isEditable(event.target);
      const altGraph = event.getModifierState?.("AltGraph") ?? false;

      if (event.key === "Tab" && current.scope !== "workspace") {
        trapModalTab(event);
        return;
      }
      if (event.key === "Escape" && pendingSlash.current !== null) {
        cancelPending();
        event.preventDefault();
        return;
      }
      if (event.key === "Backspace" && pendingSlash.current !== null) {
        cancelPending();
        event.preventDefault();
        return;
      }
      if (event.key === "Escape") {
        if (current.scope !== "workspace") {
          if (current.scope !== "mandatory-setup") {
            event.preventDefault();
            current.onCloseScope();
          }
          return;
        }
        if (editable && event.target === current.searchRef.current) {
          event.preventDefault();
          if (current.draftQuery !== current.submittedQuery) {
            current.setDraftQuery(current.submittedQuery);
          } else if (current.submittedQuery) {
            current.clearSearch();
          } else if (current.selectedItemId) {
            focusResult(current.gridRef, current.selectedItemId);
          }
          return;
        }
        if (current.selectedItemId) {
          event.preventDefault();
          focusSearch();
        }
        return;
      }
      if (mod && event.key.toLowerCase() === "k") {
        cancelPending();
        event.preventDefault();
        focusSearch(true);
        return;
      }
      if (mod && event.key === ",") {
        cancelPending();
        event.preventDefault();
        if (!event.repeat) {
          current.openSettings();
        }
        return;
      }
      if (mod && event.key === "/") {
        cancelPending();
        event.preventDefault();
        if (!event.repeat) {
          current.openShortcuts();
        }
        return;
      }
      if (current.scope !== "workspace" && current.scope !== "viewer") {
        return;
      }
      if (isMediaControl(event.target)) {
        return;
      }

      const selected =
        current.items.find((item) => item.id === current.selectedItemId) ??
        null;
      if (selected && !editable && mod && event.key.toLowerCase() === "c") {
        cancelPending();
        event.preventDefault();
        if (!event.repeat) {
          (event.shiftKey ? current.copyPath : current.copyFile)(selected.id);
        }
        return;
      }
      if (
        selected &&
        !editable &&
        event.key === "Enter" &&
        (mod || event.shiftKey)
      ) {
        cancelPending();
        event.preventDefault();
        if (!event.repeat) {
          (mod ? current.openOriginal : current.revealOriginal)(selected.id);
        }
        return;
      }
      if (current.scope === "viewer") {
        if (
          !editable &&
          (event.key === "ArrowLeft" || event.key === "ArrowRight")
        ) {
          event.preventDefault();
          current.navigateViewer(event.key === "ArrowLeft" ? -1 : 1);
        } else if (
          !editable &&
          event.key === " " &&
          !(
            event.target instanceof HTMLElement &&
            event.target.closest("button")
          )
        ) {
          const media = document.querySelector<HTMLMediaElement>(
            ".viewer-stage audio, .viewer-stage video"
          );
          if (media) {
            event.preventDefault();
            if (media.paused) {
              media.play().catch(() => undefined);
            } else {
              media.pause();
            }
          }
        }
        return;
      }
      if (mod && FILTER_KEY.test(event.key)) {
        cancelPending();
        event.preventDefault();
        current.setFilter(
          (["all", "image", "video", "audio"] as const)[Number(event.key) - 1]
        );
        return;
      }
      if (mod && event.key.toLowerCase() === "o") {
        cancelPending();
        event.preventDefault();
        if (!event.repeat) {
          current.addFolder();
        }
        return;
      }
      if (event.target === current.searchRef.current) {
        if (event.key === "Enter") {
          event.preventDefault();
          current.submitSearch();
        } else if (event.key === "ArrowDown" || event.key === "ArrowUp") {
          event.preventDefault();
          if (current.draftQuery === current.submittedQuery) {
            const item =
              event.key === "ArrowDown"
                ? (selected ?? current.items[0])
                : lastItem(current.items);
            if (item) {
              current.selectItem(item.id);
              focusResult(current.gridRef, item.id);
            }
          } else {
            current.submitSearch(event.key === "ArrowDown" ? "first" : "last");
          }
        }
        return;
      }
      const activeCard = (
        event.target as HTMLElement | null
      )?.closest<HTMLElement>("[data-media-id]");
      if (activeCard && selected) {
        if (NAVIGATION_KEYS.has(event.key)) {
          cancelPending();
          event.preventDefault();
          const index = current.items.findIndex(
            (item) => item.id === selected.id
          );
          const destination = current.gridRef.current
            ? resultDestination(
                event.key,
                index,
                current.items.length,
                current.gridRef.current,
                mod
              )
            : index;
          if (destination < 0 && event.key === "ArrowUp") {
            focusSearch();
          } else if (destination !== index) {
            const item = current.items[destination];
            current.selectItem(item.id);
            focusResult(current.gridRef, item.id);
          }
          return;
        }
        if (event.key === "Enter" || event.key === " ") {
          cancelPending();
          event.preventDefault();
          if (!event.repeat) {
            current.openPreview(selected);
          }
          return;
        }
      }
      if (
        editable ||
        event.metaKey ||
        (!altGraph && event.ctrlKey) ||
        (!altGraph && event.altKey) ||
        !isPrintable(event)
      ) {
        return;
      }
      if (altGraph) {
        cancelPending();
        event.preventDefault();
        insertSearch(event.key);
        return;
      }
      if (event.repeat && pendingSlash.current !== null) {
        event.preventDefault();
        return;
      }
      if (pendingSlash.current !== null && !event.repeat) {
        cancelPending();
        event.preventDefault();
        insertSearch(`/${event.key}`);
        return;
      }
      if (event.key === "/") {
        event.preventDefault();
        if (!current.cadenceEnabled) {
          insertSearch("/");
          return;
        }
        pendingSlash.current = window.setTimeout(() => {
          pendingSlash.current = null;
          if (
            latest.current.scope === "workspace" &&
            !isEditable(document.activeElement)
          ) {
            focusSearch(true);
          }
        }, current.cadenceWindowMs);
        return;
      }
      event.preventDefault();
      insertSearch(event.key);
    };
    const blur = () => cancelPending();
    window.addEventListener("keydown", handle, true);
    window.addEventListener("blur", blur);
    return () => {
      cancelPending();
      window.removeEventListener("keydown", handle, true);
      window.removeEventListener("blur", blur);
    };
  }, []);
}
