import {
  Award,
  Trophy,
  BookOpen,
  CalendarDays,
  FlaskConical,
  Home,
  Mail,
  FolderOpen,
  RotateCcw,
  Settings,
  StickyNote,
  Trash2,
} from "lucide-react";
import { NavLink } from "react-router";
import { useState, type MouseEvent } from "react";
import { useUiStore } from "../store/ui";

const navGroups = [
  {
    key: "daily",
    label: "每日工作台",
    items: [
      { to: "/", label: "首页", icon: Home },
      { to: "/mail", label: "邮件管家", icon: Mail },
      { to: "/quick-captures", label: "快速记录", icon: StickyNote },
      { to: "/calendar", label: "日历", icon: CalendarDays },
      { to: "/reviews", label: "日复盘", icon: RotateCcw },
    ],
  },
  {
    key: "research",
    label: "科研与资产",
    items: [
      { to: "/projects", label: "科研项目", icon: FlaskConical },
      { to: "/knowledge", label: "知识库", icon: BookOpen },
      { to: "/competitions", label: "竞赛项目", icon: Trophy },
      { to: "/personal-files", label: "个人文件", icon: FolderOpen },
      { to: "/achievements", label: "成果墙", icon: Award },
    ],
  },
] as const;

const utilityItems = [
  { to: "/trash", label: "回收站", icon: Trash2 },
  { to: "/settings", label: "设置", icon: Settings },
] as const;

export function Sidebar() {
  const pinned = useUiStore((state) => state.sidebarPinned);
  const togglePinned = useUiStore((state) => state.toggleSidebarPinned);
  const [dismissed, setDismissed] = useState(false);

  function selectPage(event: MouseEvent<HTMLAnchorElement>) {
    if (!pinned && !event.defaultPrevented && event.button === 0 && !event.ctrlKey && !event.metaKey && !event.shiftKey && !event.altKey) {
      setDismissed(true);
    }
  }

  return (
    <aside
      className={`app-sidebar${pinned ? " app-sidebar--pinned" : ""}${dismissed ? " app-sidebar--dismissed" : ""}`}
      onPointerEnter={() => setDismissed(false)}
      onFocusCapture={() => setDismissed(false)}
    >
      <button className="brand" aria-label={pinned ? "取消固定侧栏" : "固定侧栏"} aria-pressed={pinned} data-tooltip={pinned ? "取消固定侧栏" : "固定侧栏"} onClick={() => { setDismissed(pinned); togglePinned(); }}>
        <span>G</span>
        <strong>Research Cockpit</strong>
      </button>
      <nav aria-label="主导航">
        {navGroups.map((group, index) => (
          <div key={group.key} className={`sidebar-nav-group${index > 0 ? " sidebar-nav-group--section" : ""}`} role="group" aria-label={group.label}>
            <span className="sidebar-nav-label" aria-hidden="true">{group.label}</span>
            {group.items.map(({ to, label, icon: Icon }) => (
              <NavLink key={to} to={to} aria-label={label} end={to === "/"} onClick={selectPage} className={({ isActive }) => (isActive ? "nav-item nav-item--active" : "nav-item")}>
                <Icon size={19} strokeWidth={1.65} />
                <span>{label}</span>
              </NavLink>
            ))}
          </div>
        ))}
        <div className="sidebar-nav-group sidebar-nav-group--utility">
          {utilityItems.map(({ to, label, icon: Icon }) => (
            <NavLink key={to} to={to} aria-label={label} onClick={selectPage} className={({ isActive }) => (isActive ? "nav-item nav-item--active" : "nav-item")}>
              <Icon size={19} strokeWidth={1.65} />
              <span>{label}</span>
            </NavLink>
          ))}
        </div>
      </nav>
    </aside>
  );
}
