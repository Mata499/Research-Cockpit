import type { HTMLAttributes, ReactNode } from "react";

interface CardProps extends HTMLAttributes<HTMLDivElement> {
  title?: string;
  action?: ReactNode;
  tone?: "plain" | "blue" | "yellow" | "green";
}

export function Card({ title, action, tone = "plain", className = "", children, ...rest }: CardProps) {
  return (
    <section className={`card card--${tone} ${className}`} {...rest}>
      {title || action ? (
        <div className="card__header">
          {title ? <h2>{title}</h2> : <span />}
          {action}
        </div>
      ) : null}
      {children}
    </section>
  );
}
