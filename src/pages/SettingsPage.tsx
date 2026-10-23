import { useCallback, useEffect, useMemo, useState } from "react";
import {
  ArchiveRestore,
  Database,
  Download,
  FileCheck2,
  FileText,
  FolderSync,
  HardDrive,
  Info,
  Keyboard,
  Palette,
  RefreshCw,
  Save,
  Settings2,
  ShieldAlert,
  Stethoscope,
  Trash2,
} from "lucide-react";
import { open } from "@tauri-apps/plugin-dialog";
import { CriticalErrorModal } from "../components/CriticalErrorModal";
import { Modal } from "../components/Modal";
import { PageHeader } from "../components/PageHeader";
import { TransientNotice } from "../components/TransientNotice";
import { command } from "../lib/backend";
import { requestConfirm } from "../lib/confirm";
import { formatBeijingDateTime } from "../lib/timezone";
import { useUiStore } from "../store/ui";
import type {
  AppSettings,
  BackupVerificationReport,
  BootstrapState,
  HealthCleanupResult,
  ExportRecord,
  ExportResult,
  ProjectChoice,
  SystemHealthReport,
} from "../types";

const sections = [
  ["appearance", "外观", Palette],
  ["reminders", "提醒", Settings2],
  ["storage", "数据与存储", Database],
  ["backup", "备份与恢复", ArchiveRestore],
  ["monitor", "文件监控", FolderSync],
  ["export", "数据导出", Download],
  ["diagnostics", "系统健康", Stethoscope],
  ["shortcuts", "快捷键", Keyboard],
  ["about", "关于软件", Info],
] as const;

type SectionKey = (typeof sections)[number][0];

type ReportTemplate = "formal" | "review";

type CriticalErrorState = {
  title: string;
  message: string;
  advice: string;
};

const healthGroups = [
  ["database", "数据库"],
  ["filesystem", "文件系统"],
  ["pdf", "PDF / OCR"],
  ["mail", "邮件"],
  ["system", "备份与运行"],
] as const;

const cleanupTargets = [
  ["ocr_cache", "清理 OCR 缓存", "可重新生成"],
  ["pdf_temp_cache", "清理 PDF 临时缓存", "识别临时文件"],
  ["temp_files", "清理应用临时文件", "超过 1 小时的应用临时文件"],
  ["diagnostic_logs", "清理过期诊断日志", "30 天前或超限日志"],
] as const;

const exportLabels: Record<string, string> = {
  full_data: "完整业务数据",
  project_data: "项目数据",
  project_report_formal: "正式项目报告",
  project_report_review: "个人复盘报告",
  diagnostics: "诊断报告",
};

const formatBytes = (value: number) => {
  if (!Number.isFinite(value) || value <= 0) return "0 B";
  const units = ["B", "KB", "MB", "GB", "TB"];
  const index = Math.min(Math.floor(Math.log(value) / Math.log(1024)), units.length - 1);
  const amount = value / 1024 ** index;
  return `${amount >= 100 || index === 0 ? amount.toFixed(0) : amount.toFixed(1)} ${units[index]}`;
};

export function SettingsPage() {
  const [active, setActive] = useState<SectionKey>("appearance");
  const [settings, setSettings] = useState<AppSettings | null>(null);
  const [bootstrap, setBootstrap] = useState<BootstrapState | null>(null);
  const [projects, setProjects] = useState<ProjectChoice[]>([]);
  const [exports, setExports] = useState<ExportRecord[]>([]);
  const [health, setHealth] = useState<SystemHealthReport | null>(null);
  const [backupVerification, setBackupVerification] = useState<BackupVerificationReport | null>(null);
  const [selectedProject, setSelectedProject] = useState("");
  const [reportTemplate, setReportTemplate] = useState<ReportTemplate>("formal");
  const [saved, setSaved] = useState(true);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [criticalError, setCriticalError] = useState<CriticalErrorState | null>(null);
  const [resetOpen, setResetOpen] = useState(false);
  const [resetText, setResetText] = useState("");
  const theme = useUiStore((state) => state.theme);
  const setTheme = useUiStore((state) => state.setTheme);
  const fontSize = useUiStore((state) => state.fontSize);
  const setFontSize = useUiStore((state) => state.setFontSize);

  const loadBase = useCallback(async () => {
    const [loadedSettings, loadedBootstrap, projectChoices] = await Promise.all([
      command<AppSettings>("settings_get"),
      command<BootstrapState>("bootstrap_get"),
      command<ProjectChoice[]>("project_choices"),
    ]);
    setSettings(loadedSettings);
    setBootstrap(loadedBootstrap);
    setProjects(projectChoices);
    setSelectedProject((current) => current || projectChoices[0]?.id || "");
  }, []);

  const loadExports = useCallback(async () => {
    setExports(await command<ExportRecord[]>("export_records_list", { limit: 50 }));
  }, []);

  const loadHealth = useCallback(async () => {
    setHealth(await command<SystemHealthReport>("system_health_get"));
  }, []);

  useEffect(() => {
    void loadBase().catch((cause) => {
      setError(cause instanceof Error ? cause.message : String(cause));
    });
  }, [loadBase]);

  useEffect(() => {
    if (active === "export") {
      void loadExports().catch((cause) => {
        setError(cause instanceof Error ? cause.message : String(cause));
      });
    }
    if (active === "diagnostics") {
      void loadHealth().catch((cause) => {
        setError(cause instanceof Error ? cause.message : String(cause));
      });
    }
  }, [active, loadExports, loadHealth]);

  const update = <K extends keyof AppSettings>(key: K, value: AppSettings[K]) => {
    setSettings((current) => (current ? { ...current, [key]: value } : current));
    setSaved(false);
  };

  const run = async (operation: () => Promise<void>) => {
    if (busy) return;
    setBusy(true);
    setError("");
    setNotice("");
    try {
      await operation();
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setBusy(false);
    }
  };

  const runCritical = async (
    title: string,
    advice: string,
    operation: () => Promise<void>,
  ) => {
    if (busy) return;
    setBusy(true);
    setError("");
    setNotice("");
    setCriticalError(null);
    try {
      await operation();
    } catch (cause) {
      setCriticalError({
        title,
        message: cause instanceof Error ? cause.message : String(cause),
        advice,
      });
    } finally {
      setBusy(false);
    }
  };

  const persistSettings = async () => {
    if (!settings) return;
    await command("settings_save", {
      settings: { ...settings, theme, fontSize },
    });
    setSaved(true);
    setNotice("设置已保存。");
  };

  const changeBackupLocation = async () => {
    const selected = await open({
      directory: true,
      multiple: false,
      title: "选择备份目录",
    });
    if (typeof selected === "string") update("backupLocation", selected);
  };

  const createBackup = async () => {
    await run(async () => {
      if (!saved) await persistSettings();
      const report = await command<BackupVerificationReport>("backup_create", { label: "manual" });
      setBackupVerification(report);
      setNotice(`备份已创建并通过完整性验证：${report.archivePath}`);
    });
  };

  const verifyBackup = async () => {
    const selected = await open({
      multiple: false,
      filters: [{ name: "G Research Cockpit Backup", extensions: ["zip"] }],
      title: "验证已有备份",
    });
    if (typeof selected !== "string") return;
    await run(async () => {
      const report = await command<BackupVerificationReport>("backup_verify", { archivePath: selected });
      setBackupVerification(report);
      setNotice(
        report.overallStatus === "ok"
          ? "备份完整性验证通过。"
          : "备份基础完整性验证通过，但旧格式缺少逐文件 SHA-256 清单。",
      );
    });
  };

  const restoreBackup = async () => {
    const selected = await open({
      multiple: false,
      filters: [{ name: "G Research Cockpit Backup", extensions: ["zip"] }],
    });
    if (typeof selected !== "string") return;
    const confirmed = await requestConfirm({
      title: "恢复备份",
      message:
        "应用会先创建一份恢复前备份，再检查所选压缩包。恢复将在重新启动应用后生效。确认继续吗？",
      confirmLabel: "检查并准备恢复",
      danger: true,
    });
    if (!confirmed) return;
    await runCritical(
      "备份恢复准备失败",
      "当前数据不会因为准备失败而被替换。请先使用“验证已有备份”检查 ZIP，确认数据目录可写且磁盘空间充足，再重新尝试恢复。",
      async () => {
        if (!saved) await persistSettings();
        await command("backup_prepare_restore", { archivePath: selected });
        setNotice("备份已通过完整性检查。请重新启动应用以应用恢复。");
      },
    );
  };

  const migrateDataRoot = async () => {
    const selected = await open({
      directory: true,
      multiple: false,
      title: "选择新的空数据目录",
    });
    if (typeof selected !== "string" || selected === bootstrap?.dataRoot) return;
    const confirmed = await requestConfirm({
      title: "迁移数据目录",
      message: `确认将全部数据复制到以下空目录吗？\n\n${selected}\n\n迁移成功前不会删除原目录。`,
      confirmLabel: "开始迁移",
      danger: true,
    });
    if (!confirmed) return;
    await runCritical(
      "数据目录迁移失败",
      "原数据目录不会因为迁移失败而被删除。请确认目标目录为空且可写、磁盘空间充足，并检查是否有安全软件或其他进程占用目标路径。",
      async () => {
        const migrated = await command<BootstrapState>("migrate_data_root", {
          path: selected,
        });
        setBootstrap(migrated);
        setSettings(await command<AppSettings>("settings_get"));
        setNotice("数据目录迁移完成。原目录仍保留，请确认新目录正常后再手动归档。");
      },
    );
  };

  const scanManagedFiles = async () => {
    await run(async () => {
      if (!saved) await persistSettings();
      const changed = await command<number>("managed_files_scan_all");
      setNotice(
        changed > 0
          ? `扫描完成，已同步 ${changed} 个发生外部变化的受管文件。`
          : "扫描完成，未发现外部文件变化。",
      );
    });
  };

  const revealPath = async (path: string) => {
    if (!path) return;
    await run(async () => {
      await command("reveal_external_path", { path });
    });
  };

  const runExport = async (
    operation: () => Promise<ExportResult>,
    successLabel: string,
  ) => {
    await run(async () => {
      const result = await operation();
      await loadExports();
      setNotice(
        result.warning
          ? `${successLabel}已生成，但有提示：${result.warning}`
          : `${successLabel}已生成：${result.filePath}`,
      );
      await command("reveal_external_path", { path: result.filePath });
    });
  };

  const exportFullData = async () => {
    await runExport(
      () => command<ExportResult>("data_export", { input: { exportKind: "full_data", projectId: null } }),
      "完整业务数据",
    );
  };

  const exportProjectData = async () => {
    if (!selectedProject) {
      setError("请先选择科研项目。");
      return;
    }
    await runExport(
      () =>
        command<ExportResult>("data_export", {
          input: { exportKind: "project_data", projectId: selectedProject },
        }),
      "项目数据",
    );
  };

  const exportProjectReport = async () => {
    if (!selectedProject) {
      setError("请先选择科研项目。");
      return;
    }
    await runExport(
      () =>
        command<ExportResult>("project_report_export", {
          input: { projectId: selectedProject, template: reportTemplate },
        }),
      reportTemplate === "formal" ? "正式项目报告" : "个人复盘报告",
    );
  };

  const exportDiagnostics = async () => {
    await runExport(
      () => command<ExportResult>("diagnostics_export"),
      "脱敏诊断信息",
    );
  };

  const cleanupHealthTarget = async (target: (typeof cleanupTargets)[number][0], label: string) => {
    const confirmed = await requestConfirm({
      title: label,
      message: `${label}只会处理可重新生成的缓存、临时文件或过期运行日志，不会删除原始科研文件、PDF、邮件正文、高亮、书签、笔记或知识卡片。确认继续吗？`,
      confirmLabel: label,
    });
    if (!confirmed) return;
    await run(async () => {
      const result = await command<HealthCleanupResult>("system_health_cleanup", { target });
      await loadHealth();
      const pieces = [
        result.freedBytes > 0 ? `释放 ${formatBytes(result.freedBytes)}` : "未占用额外磁盘空间",
        result.removedFiles > 0 ? `删除 ${result.removedFiles} 个临时/缓存文件` : "无文件需要删除",
        result.removedRecords > 0 ? `清理 ${result.removedRecords} 条缓存/日志记录` : "无记录需要清理",
      ];
      setNotice(`${result.label}完成：${pieces.join("；")}。`);
    });
  };

  const executeReset = async () => {
    if (resetText !== "DELETE ALL DATA") return;
    const confirmed = await requestConfirm({
      title: "最终确认删除所有数据",
      message:
        "系统会先创建删除前备份，然后清空项目、任务、实验、文献、知识卡片、日程、复盘、成果及其工作区文件。设置和备份记录会保留。此操作不可直接撤销。",
      confirmLabel: "创建备份并清空",
      danger: true,
    });
    if (!confirmed) return;
    await runCritical(
      "安全清空未完成",
      "不要重复手工删除数据目录。系统会在真正清空前创建删除前备份；请先确认备份目录和数据目录可写，再重新执行。若仍失败，可在“系统健康”中导出脱敏诊断信息。",
      async () => {
        await command("data_delete_all", { confirmationText: resetText });
        setResetOpen(false);
        setResetText("");
        setNotice("业务数据已经清空。删除前备份已保留，请重新进入各页面刷新状态。");
        await Promise.all([loadBase(), loadExports(), loadHealth()]);
      },
    );
  };

  const selectedProjectName = useMemo(
    () => projects.find((project) => project.id === selectedProject)?.name ?? "",
    [projects, selectedProject],
  );

  return (
    <div className="page workspace-page settings-page">
      <PageHeader
        title="设置"
        actions={!saved ? (
          <button
            className="button"
            disabled={busy || !settings}
            onClick={() => void run(persistSettings)}
          >
            <Save size={16} />
            {busy ? "处理中…" : "保存"}
          </button>
        ) : null}
      />
      <TransientNotice
        message={error || notice}
        tone={error ? "error" : "success"}
        onClose={() => { setError(""); setNotice(""); }}
      />
      <CriticalErrorModal
        open={Boolean(criticalError)}
        title={criticalError?.title ?? "关键操作失败"}
        message={criticalError?.message ?? ""}
        advice={criticalError?.advice ?? "请检查系统健康状态后重试。"}
        onClose={() => setCriticalError(null)}
      />

      <div className="settings-layout">
        <aside>
          {sections.map(([key, label, Icon]) => (
            <button
              key={key}
              className={active === key ? "active" : ""}
              onClick={() => setActive(key)}
            >
              <Icon size={17} />
              {label}
            </button>
          ))}
        </aside>

        <section className="settings-content">
          {active === "appearance" ? (
            <>
              <h2>外观</h2>
              <div className="setting-row">
                <div><strong>主题</strong></div>
                <div className="segmented">
                  <button className={theme === "light" ? "active" : ""} onClick={() => { setTheme("light"); setSaved(false); }}>浅色</button>
                  <button className={theme === "dark" ? "active" : ""} onClick={() => { setTheme("dark"); setSaved(false); }}>深色</button>
                </div>
              </div>
              <div className="setting-row">
                <div><strong>界面字号</strong></div>
                <select value={fontSize} onChange={(event) => { setFontSize(event.target.value as typeof fontSize); setSaved(false); }}>
                  <option value="small">小</option>
                  <option value="medium">中</option>
                  <option value="large">大</option>
                </select>
              </div>
            </>
          ) : null}

          {active === "reminders" && settings ? (
            <>
              <h2>提醒</h2>
              <div className="setting-row">
                <div><strong>日复盘提醒</strong></div>
                <label className="switch-row">
                  <input type="checkbox" checked={settings.reviewReminderEnabled} onChange={(event) => update("reviewReminderEnabled", event.target.checked)} />
                  <input type="time" value={settings.reviewReminderTime} onChange={(event) => update("reviewReminderTime", event.target.value)} />
                </label>
              </div>
              <div className="setting-row">
                <div><strong>时间标准</strong></div>
                <code>Asia/Shanghai · UTC+8</code>
              </div>
            </>
          ) : null}

          {active === "storage" ? (
            <>
              <h2>数据与存储</h2>
              <div className="storage-card">
                <HardDrive size={23} />
                <div><strong>当前数据目录</strong><p>{bootstrap?.dataRoot}</p><small>数据库：{bootstrap?.databasePath}</small></div>
              </div>
              <div className="backup-actions">
                <button className="button button--secondary" disabled={busy} onClick={() => void migrateDataRoot()}>迁移数据目录</button>
              </div>
              <p className="setting-note">迁移完成前不会删除原目录。</p>
              <div className="danger-zone">
                <div><ShieldAlert size={22} /><div><strong>危险操作</strong><p>清空全部业务数据前会强制创建一份完整备份。</p></div></div>
                <button className="button button--danger" disabled={busy} onClick={() => setResetOpen(true)}><Trash2 size={16} />删除所有数据</button>
              </div>
            </>
          ) : null}

          {active === "backup" && settings ? (
            <>
              <h2>备份与恢复</h2>
              <div className="setting-row">
                <div><strong>自动备份</strong><p>保留最近 10 份自动备份。</p></div>
                <select value={settings.backupMode} onChange={(event) => update("backupMode", event.target.value as AppSettings["backupMode"])}>
                  <option value="manual">仅手动</option>
                  <option value="daily">每天</option>
                  <option value="weekly">每周</option>
                </select>
              </div>
              <div className="setting-row">
                <div><strong>备份位置</strong><p>{settings.backupLocation}</p></div>
                <button className="button button--secondary" disabled={busy} onClick={() => void changeBackupLocation()}>更改位置</button>
              </div>
              <div className="backup-actions">
                <button className="button" disabled={busy} onClick={() => void createBackup()}>立即备份并验证</button>
                <button className="button button--secondary" disabled={busy} onClick={() => void verifyBackup()}><FileCheck2 size={16} />验证已有备份</button>
                <button className="button button--secondary" disabled={busy} onClick={() => void restoreBackup()}>恢复备份</button>
              </div>
              <p className="setting-note">新建备份会自动校验完整性。</p>
              {backupVerification ? (
                <section className={`backup-verification backup-verification--${backupVerification.overallStatus}`}>
                  <div className="backup-verification__summary">
                    <FileCheck2 size={22} />
                    <div>
                      <strong>{backupVerification.overallStatus === "ok" ? "备份验证通过" : "备份兼容验证通过"}</strong>
                      <p>{backupVerification.archivePath}</p>
                    </div>
                  </div>
                  <div className="backup-verification__stats">
                    <span>格式 v{backupVerification.formatVersion}</span>
                    <span>{backupVerification.dataFileCount} 个数据文件</span>
                    <span>{formatBytes(backupVerification.dataBytes)}</span>
                    <span>SHA-256 {backupVerification.checksumVerifiedCount} 项</span>
                    <span>{formatBeijingDateTime(backupVerification.verifiedAt)}</span>
                  </div>
                  <div className="health-checks">
                    {backupVerification.checks.map((check) => (
                      <article key={check.key} className={`health-check health-check--${check.status}`}>
                        <span />
                        <div><strong>{check.label}</strong><p>{check.detail}</p></div>
                      </article>
                    ))}
                  </div>
                </section>
              ) : null}
            </>
          ) : null}

          {active === "monitor" && settings ? (
            <>
              <h2>文件监控</h2>
              <div className="setting-row">
                <div><strong>外部修改监控</strong><p>检测外部修改并创建新版本。</p></div>
                <label className="switch-row"><input type="checkbox" checked={settings.fileWatchEnabled} onChange={(event) => update("fileWatchEnabled", event.target.checked)} />启用</label>
              </div>
              <div className="setting-row">
                <div><strong>扫描间隔</strong></div>
                <select value={settings.fileWatchIntervalMinutes} onChange={(event) => update("fileWatchIntervalMinutes", Number(event.target.value))}>
                  <option value={1}>1 分钟</option>
                  <option value={5}>5 分钟</option>
                  <option value={15}>15 分钟</option>
                  <option value={30}>30 分钟</option>
                  <option value={60}>1 小时</option>
                </select>
              </div>
              <div className="backup-actions">
                <button className="button" disabled={busy} onClick={() => void scanManagedFiles()}><RefreshCw size={16} />立即扫描</button>
              </div>
              <p className="setting-note">仅监控已导入的受管文件。</p>
            </>
          ) : null}

          {active === "export" ? (
            <>
              <h2>数据导出与项目报告</h2>
              <div className="export-grid">
                <article className="setting-panel">
                  <FileCheck2 size={22} />
                  <div><strong>完整业务数据</strong><p>CSV + manifest.json</p></div>
                  <button className="button" disabled={busy} onClick={() => void exportFullData()}>导出 ZIP</button>
                </article>
                <article className="setting-panel">
                  <Database size={22} />
                  <div><strong>单个项目数据</strong><p>导出项目完整数据</p></div>
                  <select value={selectedProject} onChange={(event) => setSelectedProject(event.target.value)}>
                    <option value="">选择科研项目</option>
                    {projects.map((project) => <option key={project.id} value={project.id}>{project.name}</option>)}
                  </select>
                  <button className="button" disabled={busy || !selectedProject} onClick={() => void exportProjectData()}>导出项目 ZIP</button>
                </article>
                <article className="setting-panel setting-panel--wide">
                  <FileText size={22} />
                  <div><strong>项目报告</strong><p>正式报告 / 个人复盘 · 优先 PDF</p></div>
                  <div className="export-controls">
                    <select value={selectedProject} onChange={(event) => setSelectedProject(event.target.value)}>
                      <option value="">选择科研项目</option>
                      {projects.map((project) => <option key={project.id} value={project.id}>{project.name}</option>)}
                    </select>
                    <select value={reportTemplate} onChange={(event) => setReportTemplate(event.target.value as ReportTemplate)}>
                      <option value="formal">正式研究报告</option>
                      <option value="review">个人复盘报告</option>
                    </select>
                    <button className="button" disabled={busy || !selectedProject} onClick={() => void exportProjectReport()}>生成报告</button>
                  </div>
                  {selectedProjectName ? <small>当前项目：{selectedProjectName}</small> : null}
                </article>
              </div>

              <div className="section-heading"><h3>最近导出</h3><button className="button button--ghost button--small" disabled={busy} onClick={() => void run(loadExports)}><RefreshCw size={15} />刷新</button></div>
              {exports.length ? (
                <div className="export-history">
                  {exports.map((record) => (
                    <article key={record.id}>
                      <div><strong>{exportLabels[record.exportKind] ?? record.exportKind}</strong><small>{formatBeijingDateTime(record.createdAt)} · {record.status}</small></div>
                      <p>{record.errorMessage || record.warningMessage || record.filePath || "正在生成…"}</p>
                      {record.filePath ? <button className="button button--ghost button--small" onClick={() => void revealPath(record.filePath)}>定位文件</button> : null}
                    </article>
                  ))}
                </div>
              ) : <p className="setting-note">暂无导出记录。</p>}
            </>
          ) : null}

          {active === "diagnostics" ? (
            <>
              <div className="section-heading">
                <div><h2>系统健康中心</h2></div>
                <div className="header-actions">
                  <button className="button button--secondary" disabled={busy} onClick={() => void run(loadHealth)}><RefreshCw size={16} />重新检查</button>
                  <button className="button" disabled={busy} onClick={() => void exportDiagnostics()}>导出脱敏诊断信息</button>
                </div>
              </div>
              <p className="setting-note">诊断不读取正文，不导出凭据或真实数据目录。</p>
              {health ? (
                <>
                  <div className={`health-summary health-summary--${health.overallStatus}`}>
                    <Stethoscope size={22} />
                    <div><strong>{health.overallStatus === "ok" ? "系统状态正常" : health.overallStatus === "warning" ? "存在需要关注的项目" : "发现阻断性问题"}</strong><p>检查时间：{formatBeijingDateTime(health.generatedAt)}</p></div>
                  </div>

                  <div className="section-heading health-section-heading"><div><h3>存储占用</h3></div></div>
                  <div className="health-storage-grid">
                    {health.storage.map((item) => (
                      <article key={item.key} className="health-storage-card">
                        <div><strong>{item.label}</strong><span>{formatBytes(item.bytes)}</span></div>
                        <p>{item.fileCount} 个文件 · {item.detail}</p>
                      </article>
                    ))}
                  </div>

                  <div className="health-groups">
                    {healthGroups.map(([group, label]) => {
                      const items = health.checks.filter((item) => item.group === group);
                      if (!items.length) return null;
                      return (
                        <section key={group} className="health-group">
                          <div className="health-group__title"><h3>{label}</h3><span>{items.filter((item) => item.status === "ok").length}/{items.length} 正常</span></div>
                          <div className="health-checks">
                            {items.map((item) => (
                              <article key={item.key} className={`health-check health-check--${item.status}`}>
                                <span aria-hidden="true" />
                                <div><strong>{item.label}</strong><p>{item.detail}</p></div>
                              </article>
                            ))}
                          </div>
                        </section>
                      );
                    })}
                  </div>

                  <div className="section-heading health-section-heading"><div><h3>安全清理</h3><p>仅清理可重建缓存与临时文件。</p></div></div>
                  <div className="health-cleanup-grid">
                    {cleanupTargets.map(([target, label, description]) => (
                      <article key={target} className="health-cleanup-card">
                        <div><strong>{label}</strong><p>{description}</p></div>
                        <button className="button button--secondary button--small" disabled={busy} onClick={() => void cleanupHealthTarget(target, label)}><Trash2 size={15} />执行</button>
                      </article>
                    ))}
                  </div>
                  <p className="setting-note">不会删除原始科研文件、PDF、邮件正文或附件。</p>
                </>
              ) : <p className="setting-note">正在等待健康检查结果。</p>}
            </>
          ) : null}

          {active === "shortcuts" ? (
            <><h2>快捷键</h2><dl className="shortcut-list"><div><dt>Ctrl + K</dt><dd>全局搜索</dd></div><div><dt>Ctrl + N</dt><dd>快速记录</dd></div><div><dt>Ctrl + S</dt><dd>保存当前编辑内容</dd></div><div><dt>Esc</dt><dd>关闭最上层弹窗或抽屉</dd></div></dl></>
          ) : null}


          {active === "about" && settings ? (
            <><h2>关于软件</h2><p>G Research Cockpit · 本地优先科研工作台</p><p>版本：{bootstrap?.appVersion}</p><p>发布通道：{settings.releaseChannel === "stable" ? "稳定版" : "预览版"}</p><div className="setting-row"><div><strong>发布通道</strong></div><select value={settings.releaseChannel} onChange={(event) => update("releaseChannel", event.target.value as AppSettings["releaseChannel"])}><option value="stable">稳定版</option><option value="preview">预览版</option></select></div></>
          ) : null}
        </section>
      </div>

      <Modal
        open={resetOpen}
        title="删除所有业务数据"
        onClose={() => { if (!busy) { setResetOpen(false); setResetText(""); } }}
        footer={
          <>
            <button className="button button--secondary" disabled={busy} onClick={() => { setResetOpen(false); setResetText(""); }}>取消</button>
            <button className="button button--danger" disabled={busy || resetText !== "DELETE ALL DATA"} onClick={() => void executeReset()}>{busy ? "正在处理…" : "创建备份并清空"}</button>
          </>
        }
      >
        <div className="danger-copy">
          <ShieldAlert size={28} />
          <p>该操作会清空项目、任务、实验、项目文件、文献、知识卡片、日程、待办、复盘、成果、快速记录和回收站。备份目录与应用设置会保留。</p>
        </div>
        <label className="form-field"><span>输入确认口令 <code>DELETE ALL DATA</code></span><input autoFocus value={resetText} onChange={(event) => setResetText(event.target.value)} autoComplete="off" /></label>
      </Modal>
    </div>
  );
}
