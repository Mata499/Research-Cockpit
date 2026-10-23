import { invoke } from "@tauri-apps/api/core";

const isTauriRuntime = () => typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

export type CommandArguments = Record<string, unknown>;

export interface CommandAdapter {
  invoke<T>(name: string, args?: CommandArguments): Promise<T>;
}

export async function command<T>(name: string, args?: CommandArguments): Promise<T> {
  if (!isTauriRuntime()) {
    throw new Error("当前运行在浏览器预览模式。请使用 npm run tauri:dev 连接 Rust 后端。");
  }
  return invoke<T>(name, args);
}

export const tauriCommandAdapter: CommandAdapter = {
  invoke: command,
};

export function inTauri(): boolean {
  return isTauriRuntime();
}
