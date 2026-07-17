export type KeyboardScope =
  | "mandatory-setup"
  | "settings"
  | "confirmation"
  | "viewer"
  | "workspace";

export type CommandId =
  | "search.focus"
  | "search.submit"
  | "filter.all"
  | "filter.image"
  | "filter.video"
  | "filter.audio"
  | "source.add"
  | "item.preview"
  | "item.copyFile"
  | "item.copyPath"
  | "item.openOriginal"
  | "item.revealOriginal"
  | "settings.open"
  | "shortcuts.open";

export interface ShortcutBinding {
  commandId: CommandId;
  description: string;
  gesture: string;
  group: "Search" | "Library" | "Selected item";
  label: string;
}
