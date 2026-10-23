import { Component, type ErrorInfo, type ReactNode } from "react";
import { command, inTauri } from "../lib/backend";

interface Props {
  children: ReactNode;
}

interface State {
  error: Error | null;
}

export class AppErrorBoundary extends Component<Props, State> {
  state: State = { error: null };

  static getDerivedStateFromError(error: Error): State {
    return { error };
  }

  componentDidCatch(error: Error, info: ErrorInfo) {
    console.error("Unhandled application error", error, info.componentStack);
    if (inTauri()) {
      void command("client_error_log", {
        module: "application",
        message: error.message,
        componentStack: info.componentStack ?? "",
      }).catch(() => undefined);
    }
  }

  render() {
    if (!this.state.error) return this.props.children;
    return (
      <main className="fatal-error-page">
        <div>
          <h1>界面发生异常</h1>
          <p>数据仍保存在本地。请先复制下面的错误信息，再重新启动应用。</p>
          <pre>{this.state.error.message}</pre>
          <button className="button" type="button" onClick={() => window.location.reload()}>
            重新加载界面
          </button>
        </div>
      </main>
    );
  }
}
