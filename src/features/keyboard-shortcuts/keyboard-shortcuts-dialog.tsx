import { X } from "lucide-react";
import { displayGesture, shortcutBindings } from "./bindings";

export function KeyboardShortcutsDialog({ onClose }: { onClose: () => void }) {
  return (
    <div className="modal-backdrop" role="presentation">
      <section
        aria-labelledby="keyboard-shortcuts-title"
        aria-modal="true"
        className="settings-card shortcuts-card"
        role="dialog"
      >
        <button
          aria-label="Close keyboard shortcuts"
          className="modal-close"
          onClick={onClose}
          type="button"
        >
          <X />
        </button>
        <h2 id="keyboard-shortcuts-title">Keyboard shortcuts</h2>
        {["Search", "Library", "Selected item"].map((group) => (
          <div className="shortcut-group" key={group}>
            <h3>{group}</h3>
            <dl>
              {shortcutBindings
                .filter((binding) => binding.group === group)
                .map((binding) => (
                  <div
                    className="shortcut-row"
                    key={`${binding.commandId}-${binding.gesture}`}
                  >
                    <dt>{binding.label}</dt>
                    <dd>
                      <kbd>{displayGesture(binding.gesture)}</kbd>
                    </dd>
                  </div>
                ))}
            </dl>
          </div>
        ))}
      </section>
    </div>
  );
}
