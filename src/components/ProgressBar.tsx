export function ProgressBar({ value, label }: { value: number; label?: string }) {
  const safe = Math.max(0, Math.min(100, Number.isFinite(value) ? value : 0));
  return (
    <div className="progress-wrap">
      {label ? <div className="progress-label"><span>{label}</span><span>{safe.toFixed(0)}%</span></div> : null}
      <div className="progress" role="progressbar" aria-valuemin={0} aria-valuemax={100} aria-valuenow={Math.round(safe)} aria-label={label ?? "进度"}><span style={{ width: `${safe}%` }} /></div>
    </div>
  );
}
