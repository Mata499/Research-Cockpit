export function Skeleton({ lines = 4 }: { lines?: number }) {
  return (
    <div className="skeleton" aria-label="加载中" aria-busy="true" role="status">
      {Array.from({ length: lines }, (_, index) => (
        <span key={index} style={{ width: `${88 - (index % 3) * 12}%` }} />
      ))}
    </div>
  );
}
