import type { ShortcutBinding } from "./command-types";

const APPLE_PLATFORM = /Mac|iPhone|iPad/;

export const shortcutBindings: ShortcutBinding[] = [
  {
    commandId: "search.focus",
    description: "Focus and select the search draft",
    gesture: "Mod+K",
    group: "Search",
    label: "Focus search",
  },
  {
    commandId: "search.focus",
    description: "Focus and select search outside editors",
    gesture: "/",
    group: "Search",
    label: "Focus search",
  },
  {
    commandId: "filter.all",
    description: "Show every media type",
    gesture: "Mod+1",
    group: "Library",
    label: "All media",
  },
  {
    commandId: "filter.image",
    description: "Show images",
    gesture: "Mod+2",
    group: "Library",
    label: "Images",
  },
  {
    commandId: "filter.video",
    description: "Show videos",
    gesture: "Mod+3",
    group: "Library",
    label: "Videos",
  },
  {
    commandId: "filter.audio",
    description: "Show audio",
    gesture: "Mod+4",
    group: "Library",
    label: "Audio",
  },
  {
    commandId: "source.add",
    description: "Choose a media folder",
    gesture: "Mod+O",
    group: "Library",
    label: "Add folder",
  },
  {
    commandId: "settings.open",
    description: "Open settings",
    gesture: "Mod+,",
    group: "Library",
    label: "Settings",
  },
  {
    commandId: "shortcuts.open",
    description: "Open this reference",
    gesture: "Mod+/",
    group: "Library",
    label: "Keyboard shortcuts",
  },
  {
    commandId: "item.preview",
    description: "Open the Recall viewer",
    gesture: "Enter / Space",
    group: "Selected item",
    label: "Preview",
  },
  {
    commandId: "item.copyFile",
    description: "Copy the original file",
    gesture: "Mod+C",
    group: "Selected item",
    label: "Copy file",
  },
  {
    commandId: "item.copyPath",
    description: "Copy the absolute path",
    gesture: "Mod+Shift+C",
    group: "Selected item",
    label: "Copy path",
  },
  {
    commandId: "item.openOriginal",
    description: "Open in the default application",
    gesture: "Mod+Enter",
    group: "Selected item",
    label: "Open original",
  },
  {
    commandId: "item.revealOriginal",
    description: "Reveal in the file browser",
    gesture: "Shift+Enter",
    group: "Selected item",
    label: "Reveal original",
  },
];

export function displayGesture(gesture: string) {
  const modifier = APPLE_PLATFORM.test(navigator.platform) ? "⌘" : "Ctrl";
  return gesture.replace("Mod", modifier);
}
