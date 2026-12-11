import { lazy, Suspense, useCallback, useEffect, useState, type ReactNode } from "react";
import { LoaderCircle, RefreshCw } from "lucide-react";
import { Route, Routes } from "react-router";
import { AppLayout } from "./components/AppLayout";
import { AppErrorBoundary } from "./components/AppErrorBoundary";
import { ConfirmHost } from "./components/ConfirmHost";
import { DesktopBehaviorHost } from "./components/DesktopBehaviorHost";
import { GlobalTooltip } from "./components/GlobalTooltip";
import { ModuleErrorBoundary } from "./components/ModuleErrorBoundary";
import { ReminderHost } from "./components/ReminderHost";
import { Skeleton } from "./components/Skeleton";
import { command, inTauri } from "./lib/backend";
import { AchievementsPage } from "./pages/AchievementsPage";
import { CalendarPage } from "./pages/CalendarPage";
import { DashboardPage } from "./pages/DashboardPage";
import { OnboardingPage } from "./pages/OnboardingPage";
import { ProjectsPage } from "./pages/ProjectsPage";
import { QuickCapturesPage } from "./pages/QuickCapturesPage";
import { ReviewPage } from "./pages/ReviewPage";
import { TrashPage } from "./pages/TrashPage";
import type { BootstrapState } from "./types";

const LazyMailManagerPage = lazy(() =>
  import("./pages/MailManagerPage").then((module) => ({ default: module.MailManagerPage })),
);
const LazyProjectDetailPage = lazy(() =>
  import("./pages/ProjectDetailPage").then((module) => ({ default: module.ProjectDetailPage })),
);
const LazyCompetitionProjectsPage = lazy(() =>
  import("./pages/CompetitionProjectsPage").then((module) => ({
    default: module.CompetitionProjectsPage,
  })),
);
const LazyPersonalFilesPage = lazy(() =>
  import("./pages/PersonalFilesPage").then((module) => ({ default: module.PersonalFilesPage })),
);
const LazyKnowledgePage = lazy(() =>
  import("./pages/ZoteroKnowledgePage").then((module) => ({ default: module.ZoteroKnowledgePage })),
);
const LazyPdfReaderPage = lazy(() =>
  import("./pages/PdfReaderPage").then((module) => ({ default: module.PdfReaderPage })),
);
const LazySettingsPage = lazy(() =>
  import("./pages/SettingsPage").then((module) => ({ default: module.SettingsPage })),
);

function RouteFallback() {
  return (
    <div className="page">
      <Skeleton lines={8} />
    </div>
  );
}

function LazyPage({ children }: { children: ReactNode }) {
  return <Suspense fallback={<RouteFallback />}>{children}</Suspense>;
}

export default function App() {
  const [bootstrap, setBootstrap] = useState<BootstrapState | null>(null);
  const [error, setError] = useState("");
  const loadBootstrap = useCallback(() => {
    if (!inTauri()) {
      setError("浏览器预览只能检查前端布局。完整数据功能请运行 npm run tauri:dev。");
      return;
    }
    setError("");
    void command<BootstrapState>("bootstrap_get")
      .then(setBootstrap)
      .catch((cause) => setError(cause instanceof Error ? cause.message : String(cause)));
  }, []);

  useEffect(() => {
    loadBootstrap();
  }, [loadBootstrap]);

  let content: ReactNode;
  if (error && !bootstrap) {
    content = (
      <main className="startup-error" data-tauri-drag-region>
        <section className="startup-card" data-tauri-drag-region="false">
          <div className="startup-card__brand" aria-hidden="true">G</div>
          <h1>G Research Cockpit</h1>
          <p role="alert">{error}</p>
          {inTauri() ? (
            <button type="button" className="button" onClick={loadBootstrap}>
              <RefreshCw size={15} />重试初始化
            </button>
          ) : null}
        </section>
      </main>
    );
  } else if (!bootstrap) {
    content = (
      <main className="startup-error" data-tauri-drag-region>
        <section className="startup-card" data-tauri-drag-region="false">
          <div className="startup-card__brand" aria-hidden="true">G</div>
          <h1>G Research Cockpit</h1>
          <div className="startup-card__status" role="status" aria-live="polite">
            <LoaderCircle className="spin" size={16} />
            <span>正在初始化本地数据库…</span>
          </div>
        </section>
      </main>
    );
  } else if (!bootstrap.configured) {
    content = <OnboardingPage initial={bootstrap} onReady={setBootstrap} />;
  } else {
    content = (
      <Routes>
        <Route element={<AppLayout />}>
          <Route index element={<DashboardPage />} />
          <Route
            path="mail"
            element={
              <ModuleErrorBoundary name="邮件管家">
                <LazyPage>
                  <LazyMailManagerPage />
                </LazyPage>
              </ModuleErrorBoundary>
            }
          />
          <Route path="projects" element={<ProjectsPage />} />
          <Route
            path="projects/:id"
            element={
              <ModuleErrorBoundary name="科研项目">
                <LazyPage>
                  <LazyProjectDetailPage />
                </LazyPage>
              </ModuleErrorBoundary>
            }
          />
          <Route
            path="competitions"
            element={
              <ModuleErrorBoundary name="竞赛项目">
                <LazyPage>
                  <LazyCompetitionProjectsPage />
                </LazyPage>
              </ModuleErrorBoundary>
            }
          />
          <Route
            path="personal-files"
            element={
              <ModuleErrorBoundary name="个人文件">
                <LazyPage>
                  <LazyPersonalFilesPage />
                </LazyPage>
              </ModuleErrorBoundary>
            }
          />
          <Route
            path="knowledge"
            element={
              <ModuleErrorBoundary name="知识库">
                <LazyPage>
                  <LazyKnowledgePage />
                </LazyPage>
              </ModuleErrorBoundary>
            }
          />
          <Route
            path="knowledge/:id/read"
            element={
              <ModuleErrorBoundary name="PDF 阅读器">
                <LazyPage>
                  <LazyPdfReaderPage />
                </LazyPage>
              </ModuleErrorBoundary>
            }
          />
          <Route path="calendar" element={<CalendarPage />} />
          <Route path="achievements" element={<AchievementsPage />} />
          <Route path="quick-captures" element={<QuickCapturesPage />} />
          <Route path="reviews" element={<ReviewPage />} />
          <Route path="trash" element={<TrashPage />} />
          <Route
            path="settings"
            element={
              <LazyPage>
                <LazySettingsPage />
              </LazyPage>
            }
          />
          <Route path="*" element={<DashboardPage />} />
        </Route>
      </Routes>
    );
  }

  return (
    <AppErrorBoundary>
      {content}
      <ReminderHost />
      <DesktopBehaviorHost />
      <ConfirmHost />
      <GlobalTooltip />
    </AppErrorBoundary>
  );
}
