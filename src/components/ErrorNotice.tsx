type ErrorNoticeProps = {
  message: string;
  onRetry?: () => void;
  onClose?: () => void;
};

export function ErrorNotice({ message, onRetry, onClose }: ErrorNoticeProps) {
  return (
    <div className="error-notice" role="alert">
      <div>
        <strong>加载失败</strong>
        <p>{message}</p>
      </div>
      {onRetry || onClose ? (
        <div className="error-notice__actions">
          {onRetry ? <button className="button button--secondary" onClick={onRetry}>重试</button> : null}
          {onClose ? <button className="button button--secondary" onClick={onClose}>关闭</button> : null}
        </div>
      ) : null}
    </div>
  );
}
