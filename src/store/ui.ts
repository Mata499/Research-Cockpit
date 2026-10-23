import { create } from "zustand";

interface UiState {
  theme: "light" | "dark";
  fontSize: "small" | "medium" | "large";
  sidebarPinned: boolean;
  quickCaptureOpen: boolean;
  setTheme: (theme: "light" | "dark") => void;
  setFontSize: (size: "small" | "medium" | "large") => void;
  toggleSidebarPinned: () => void;
  setQuickCaptureOpen: (open: boolean) => void;
}

const storedTheme = (localStorage.getItem("g-theme") as "light" | "dark" | null) ?? "light";
const storedFont = (localStorage.getItem("g-font-size") as "small" | "medium" | "large" | null) ?? "medium";

export const useUiStore = create<UiState>((set) => ({
  theme: storedTheme,
  fontSize: storedFont,
  sidebarPinned: false,
  quickCaptureOpen: false,
  setTheme: (theme) => {
    localStorage.setItem("g-theme", theme);
    set({ theme });
  },
  setFontSize: (fontSize) => {
    localStorage.setItem("g-font-size", fontSize);
    set({ fontSize });
  },
  toggleSidebarPinned: () => set((state) => ({ sidebarPinned: !state.sidebarPinned })),
  setQuickCaptureOpen: (quickCaptureOpen) => set({ quickCaptureOpen }),
}));
