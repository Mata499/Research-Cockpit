import { useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { Database, FolderOpen } from "lucide-react";
import { command } from "../lib/backend";
import type { BootstrapState } from "../types";

export function OnboardingPage({ initial, onReady }: { initial: BootstrapState; onReady: (state: BootstrapState) => void }) {
  const [path, setPath] = useState(initial.dataRoot);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");

  const choose = async () => {
    const selected = await open({ directory: true, multiple: false, title: "选择 G Research Cockpit 数据目录" });
    if (typeof selected === "string") setPath(selected);
  };

  const start = async () => {
    setSaving(true);
    setError("");
    try {
      const state = await command<BootstrapState>("set_data_root", { path });
      onReady(state);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setSaving(false);
    }
  };

  return (
    <main className="onboarding">
      <section className="onboarding-card">
        <div className="onboarding-mark"><Database size={28} /></div>
        <p className="eyebrow">G Research Cockpit</p>
        <h1>把科研资料留在自己的电脑里</h1>
          <p>所有科研数据保存在你选择的本地目录。</p>
        <label className="path-picker">
          <span>数据存储位置</span>
          <div><input value={path} onChange={(event) => setPath(event.target.value)} /><button className="button button--secondary" onClick={() => void choose()}><FolderOpen size={16} />更改位置</button></div>
        </label>
        {error ? <div className="inline-error">{error}</div> : null}
        <button className="button onboarding-start" disabled={!path.trim() || saving} onClick={() => void start()}>{saving ? "正在初始化…" : "开始使用"}</button>
      </section>
    </main>
  );
}
