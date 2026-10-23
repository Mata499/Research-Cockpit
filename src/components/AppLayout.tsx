import { Outlet } from "react-router";
import { Sidebar } from "./Sidebar";
import { Topbar } from "./Topbar";
import { useUiStore } from "../store/ui";

export function AppLayout() {
  const fontSize = useUiStore((state) => state.fontSize);
  const sidebarPinned = useUiStore((state) => state.sidebarPinned);
  return (
    <div className={`app-shell font-${fontSize}${sidebarPinned ? " app-shell--sidebar-pinned" : ""}`}>
      <Topbar />
      <Sidebar />
      <main className="main-content">
        <Outlet />
      </main>
    </div>
  );
}
