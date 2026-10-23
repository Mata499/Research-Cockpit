import { Component, type ErrorInfo, type ReactNode } from "react";
import { AlertTriangle, Home, RefreshCw } from "lucide-react";
import { command, inTauri } from "../lib/backend";

interface Props {
  children: ReactNode;
  name: string;
}

interface State {
  error: Error | null;
}

export class ModuleErrorBoundary extends Component<Props, State> {
  state: State = { error: null };

  static getDerivedStateFromError(error: Error): State {
    return { error };
  }

  componentDidCatch(error: Error, info: ErrorInfo) {
    console.error(`Unhandled ${this.props.name} error`, error, info.componentStack);
    if (inTauri()) {
      void command("client_error_log", {
        module: this.props.name,
        message: error.message,
        componentStack: info.componentStack ?? "",
      }).catch(() => undefined);
    }
  }

  render() {
    if (!this.state.error) return this.props.children;
    return (
      <section className="module-error-boundary" role="alert">
        <AlertTriangle size={28} />
        <div>
          <h2>{this.props.name}暂时无法显示</h2>
          <p>当前模块发生了未处理异常，其他模块和本地数据不受影响。错误摘要已写入诊断日志。</p>
          <code>{this.state.error.message}</code>
          <div className="module-error-actions">
            <button className="button button--secondary" type="button" onClick={() => { window.location.hash = "#/"; }}>
              <Home size={15} />返回首页
            </button>
            <button className="button" type="button" onClick={() => window.location.reload()}>
              <RefreshCw size={15} />重新加载界面
            </button>
          </div>
        </div>
      </section>
    );
  }
}
