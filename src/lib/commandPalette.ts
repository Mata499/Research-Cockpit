export type QuickCommandIcon =
  | "capture"
  | "locate"
  | "theme"
  | "sidebar"
  | "home"
  | "mail"
  | "calendar"
  | "review"
  | "projects"
  | "knowledge"
  | "competitions"
  | "files"
  | "achievements"
  | "trash"
  | "settings";

export interface QuickCommand {
  id: string;
  title: string;
  subtitle: string;
  group: "action" | "navigate";
  icon: QuickCommandIcon;
  shortcut?: string;
  keywords: string[];
  featured?: boolean;
  run: () => void;
}

export interface QuickCommandContext {
  theme: "light" | "dark";
  sidebarPinned: boolean;
  navigate: (path: string) => void;
  openQuickCapture: () => void;
  openLocateAssistant: () => void;
  toggleTheme: () => void;
  toggleSidebarPinned: () => void;
}

export function buildQuickCommands(ctx: QuickCommandContext): QuickCommand[] {
  return [
    {
      id: "action-quick-capture",
      title: "新建快速记录",
      subtitle: "随时记下灵感、待办或实验想法",
      group: "action",
      icon: "capture",
      shortcut: "Ctrl N",
      keywords: ["快速记录", "灵感", "笔记", "capture", "note", "new"],
      featured: true,
      run: ctx.openQuickCapture,
    },
    {
      id: "action-locate",
      title: "打开定位助手（这东西在哪）",
      subtitle: "用自然语言快速定位文件、任务与文献",
      group: "action",
      icon: "locate",
      keywords: ["定位助手", "这东西在哪", "找文件", "locate", "where", "find"],
      featured: true,
      run: ctx.openLocateAssistant,
    },
    {
      id: "action-theme",
      title: ctx.theme === "light" ? "切换为深色模式" : "切换为浅色模式",
      subtitle: ctx.theme === "light" ? "护眼深色科研界面" : "柔和浅色纸感界面",
      group: "action",
      icon: "theme",
      keywords: ["主题", "深色", "浅色", "暗色", "夜间", "theme", "dark", "light"],
      featured: true,
      run: ctx.toggleTheme,
    },
    {
      id: "action-sidebar",
      title: ctx.sidebarPinned ? "取消固定侧边栏" : "固定展开侧边栏",
      subtitle: "切换左侧导航栏自动折叠或常驻展开",
      group: "action",
      icon: "sidebar",
      keywords: ["侧边栏", "导航栏", "折叠", "固定", "sidebar", "pin"],
      featured: true,
      run: ctx.toggleSidebarPinned,
    },
    {
      id: "nav-home",
      title: "前往：首页工作台",
      subtitle: "今日三件事、倒计时、日程、待办与项目概览",
      group: "navigate",
      icon: "home",
      keywords: ["首页", "工作台", "仪表盘", "今日三件事", "dashboard", "home"],
      featured: true,
      run: () => ctx.navigate("/"),
    },
    {
      id: "nav-projects",
      title: "前往：科研项目",
      subtitle: "管理项目阶段、任务、实验记录与项目文件",
      group: "navigate",
      icon: "projects",
      keywords: ["科研项目", "项目", "实验", "任务", "projects", "research"],
      featured: true,
      run: () => ctx.navigate("/projects"),
    },
    {
      id: "nav-knowledge",
      title: "前往：Zotero 知识库",
      subtitle: "浏览文献元数据、复制引用、关联项目与知识卡片",
      group: "navigate",
      icon: "knowledge",
      keywords: ["知识库", "文献", "论文", "引用", "zotero", "knowledge", "paper", "bibtex"],
      featured: true,
      run: () => ctx.navigate("/knowledge"),
    },
    {
      id: "nav-mail",
      title: "前往：邮件管家",
      subtitle: "收发邮件、会话时间线与附件归档",
      group: "navigate",
      icon: "mail",
      keywords: ["邮件", "邮箱", "邮件管家", "mail", "email", "inbox"],
      featured: true,
      run: () => ctx.navigate("/mail"),
    },
    {
      id: "nav-reviews",
      title: "前往：日复盘",
      subtitle: "查看或撰写今日科研复盘",
      group: "navigate",
      icon: "review",
      keywords: ["日复盘", "复盘", "总结", "review", "daily"],
      featured: true,
      run: () => ctx.navigate("/reviews"),
    },
    {
      id: "nav-calendar",
      title: "前往：日历",
      subtitle: "日程视图与 QQ 日历同步",
      group: "navigate",
      icon: "calendar",
      keywords: ["日历", "日程", "qq", "calendar", "schedule"],
      featured: true,
      run: () => ctx.navigate("/calendar"),
    },
    {
      id: "nav-quick-captures",
      title: "前往：快速记录收件箱",
      subtitle: "整理并转化收集的灵感与片段",
      group: "navigate",
      icon: "capture",
      keywords: ["快速记录", "收件箱", "inbox", "quick-captures"],
      run: () => ctx.navigate("/quick-captures"),
    },
    {
      id: "nav-competitions",
      title: "前往：竞赛项目",
      subtitle: "管理竞赛代码目录与获奖证书",
      group: "navigate",
      icon: "competitions",
      keywords: ["竞赛", "比赛", "证书", "competitions"],
      run: () => ctx.navigate("/competitions"),
    },
    {
      id: "nav-personal-files",
      title: "前往：个人文件",
      subtitle: "独立个人资料与历史版本管理",
      group: "navigate",
      icon: "files",
      keywords: ["个人文件", "资料", "文件", "personal", "files"],
      run: () => ctx.navigate("/personal-files"),
    },
    {
      id: "nav-achievements",
      title: "前往：成果墙",
      subtitle: "已完成的科研成果归档与展示",
      group: "navigate",
      icon: "achievements",
      keywords: ["成果墙", "成果", "论文", "专利", "achievements"],
      run: () => ctx.navigate("/achievements"),
    },
    {
      id: "nav-trash",
      title: "前往：回收站",
      subtitle: "恢复或彻底清理 10 天内删除的项目与文件",
      group: "navigate",
      icon: "trash",
      keywords: ["回收站", "删除", "恢复", "trash"],
      run: () => ctx.navigate("/trash"),
    },
    {
      id: "nav-settings",
      title: "前往：设置",
      subtitle: "外观、备份验证、存储健康与数据管理",
      group: "navigate",
      icon: "settings",
      keywords: ["设置", "备份", "诊断", "存储", "settings", "preferences"],
      run: () => ctx.navigate("/settings"),
    },
  ];
}

export function filterQuickCommands(commands: QuickCommand[], rawQuery: string): QuickCommand[] {
  const normalized = rawQuery.trim().toLowerCase();
  if (!normalized) {
    return commands.filter((item) => item.featured);
  }
  const tokens = normalized.split(/\s+/).filter(Boolean);
  return commands
    .filter((item) => {
      const haystack = `${item.title} ${item.subtitle} ${item.keywords.join(" ")}`.toLowerCase();
      return tokens.every((token) => haystack.includes(token));
    })
    .slice(0, 6);
}
