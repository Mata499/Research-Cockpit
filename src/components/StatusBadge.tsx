const labels: Record<string, string> = {
  active: "进行中",
  paused: "已暂停",
  completed: "已完成",
  cancelled: "已取消",
  not_started: "未开始",
  in_progress: "进行中",
  waiting: "等待反馈",
  blocked: "已阻塞",
  unread: "未读",
  read: "已读",
};

export function StatusBadge({ status }: { status: string }) {
  return <span className={`status status--${status}`}>{labels[status] ?? status}</span>;
}
