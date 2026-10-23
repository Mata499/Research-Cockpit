export function topmostDesktopDialogLayer(): HTMLElement | null {
  const layers = document.querySelectorAll<HTMLElement>("[data-desktop-dialog-layer='true']");
  return layers.item(layers.length - 1);
}

export function findDialogDefaultButton(layer: ParentNode | null): HTMLButtonElement | null {
  if (!layer) return null;
  const explicit = layer.querySelector<HTMLButtonElement>("[data-dialog-default='true']:not(:disabled)");
  if (explicit) return explicit;

  const candidates = Array.from(layer.querySelectorAll<HTMLButtonElement>("footer button:not(:disabled)"));
  return candidates.reverse().find((button) => {
    if (!button.classList.contains("button")) return false;
    if (button.classList.contains("button--secondary")) return false;
    if (button.classList.contains("button--danger")) return false;
    if (button.classList.contains("button--ghost")) return false;
    return true;
  }) ?? null;
}

export function activateTopmostDialogDefaultButton(): boolean {
  const button = findDialogDefaultButton(topmostDesktopDialogLayer());
  if (!button) return false;
  button.click();
  return true;
}
