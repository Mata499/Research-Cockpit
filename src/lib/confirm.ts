export interface ConfirmRequest {
  title: string;
  message: string;
  confirmLabel: string;
  cancelLabel: string;
  danger: boolean;
  resolve: (confirmed: boolean) => void;
}

type ConfirmListener = (request: ConfirmRequest | null) => void;

let listener: ConfirmListener | null = null;
let activeRequest: ConfirmRequest | null = null;

export function subscribeConfirm(next: ConfirmListener) {
  listener = next;
  next(activeRequest);
  return () => {
    if (listener === next) listener = null;
  };
}

export function settleConfirm(confirmed: boolean) {
  const request = activeRequest;
  if (!request) return;
  activeRequest = null;
  listener?.(null);
  request.resolve(confirmed);
}

export function requestConfirm(options: {
  title?: string;
  message: string;
  confirmLabel?: string;
  cancelLabel?: string;
  danger?: boolean;
}): Promise<boolean> {
  if (activeRequest) {
    activeRequest.resolve(false);
    activeRequest = null;
  }

  return new Promise<boolean>((resolve) => {
    activeRequest = {
      title: options.title ?? "请确认操作",
      message: options.message,
      confirmLabel: options.confirmLabel ?? "确认",
      cancelLabel: options.cancelLabel ?? "取消",
      danger: options.danger ?? false,
      resolve,
    };
    listener?.(activeRequest);
  });
}

export function confirmDelete(message: string): Promise<boolean> {
  return requestConfirm({
    title: "确认删除",
    message,
    confirmLabel: "确认删除",
    danger: true,
  });
}

export async function confirmPermanentDelete(message: string): Promise<boolean> {
  const first = await requestConfirm({
    title: "确认永久删除",
    message,
    confirmLabel: "继续",
    danger: true,
  });
  if (!first) return false;
  return requestConfirm({
    title: "再次确认永久删除",
    message: "此操作将永久删除所选内容，且无法恢复。请再次确认。",
    confirmLabel: "永久删除",
    danger: true,
  });
}
