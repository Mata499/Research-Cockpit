import type { ReactNode } from "react";
import { ChevronLeft } from "lucide-react";
import { useNavigate } from "react-router";

interface PageHeaderProps {
  title?: string;
  breadcrumbs?: string[];
  actions?: ReactNode;
  back?: boolean;
  onBack?: () => void;
}

export function PageHeader({
  title = "",
  breadcrumbs = [],
  actions,
  back = false,
  onBack,
}: PageHeaderProps) {
  const navigate = useNavigate();
  const hasNavigationContext = back || breadcrumbs.length > 0;

  return (
    <header className="page-header">
      <div className="page-header__top">
        <div className="page-header__main">
          {hasNavigationContext ? (
            <div className="page-header__crumb-row">
              {back ? (
                <button className="icon-button" data-tooltip="返回" onClick={() => onBack ? onBack() : navigate(-1)} aria-label="返回">
                  <ChevronLeft size={18} />
                </button>
              ) : null}
              {breadcrumbs.length > 0 ? (
                <nav className="breadcrumbs" aria-label="面包屑">
                  {breadcrumbs.map((item, index) => (
                    <span key={`${item}-${index}`}>
                      {index > 0 ? <i>/</i> : null}
                      {item}
                    </span>
                  ))}
                </nav>
              ) : null}
            </div>
          ) : null}
          {title ? <h1>{title}</h1> : null}
        </div>
        {actions ? <div className="page-header__actions">{actions}</div> : null}
      </div>
    </header>
  );
}
