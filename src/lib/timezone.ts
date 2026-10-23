export const BEIJING_TIME_ZONE = "Asia/Shanghai";

const dateFormatter = new Intl.DateTimeFormat("zh-CN", {
  timeZone: BEIJING_TIME_ZONE,
  year: "numeric",
  month: "2-digit",
  day: "2-digit",
});

const dateTimeFormatter = new Intl.DateTimeFormat("zh-CN", {
  timeZone: BEIJING_TIME_ZONE,
  year: "numeric",
  month: "2-digit",
  day: "2-digit",
  hour: "2-digit",
  minute: "2-digit",
  hourCycle: "h23",
});

const timeFormatter = new Intl.DateTimeFormat("zh-CN", {
  timeZone: BEIJING_TIME_ZONE,
  hour: "2-digit",
  minute: "2-digit",
  hourCycle: "h23",
});

function parts(date: Date) {
  return Object.fromEntries(
    new Intl.DateTimeFormat("en-CA", {
      timeZone: BEIJING_TIME_ZONE,
      year: "numeric",
      month: "2-digit",
      day: "2-digit",
      hour: "2-digit",
      minute: "2-digit",
      second: "2-digit",
      hourCycle: "h23",
    }).formatToParts(date).map((part) => [part.type, part.value]),
  );
}

/**
 * SQLite-generated timestamps are stored as UTC strings without a timezone suffix.
 * Calendar/user-entered `YYYY-MM-DDTHH:mm:ss` values are Beijing wall-clock values.
 */
export function parseAppDateTime(value: string | null | undefined): Date | null {
  const raw = value?.trim();
  if (!raw) return null;
  if (/^\d{4}-\d{2}-\d{2}$/.test(raw)) return new Date(`${raw}T00:00:00+08:00`);
  if (/^\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}(?:\.\d+)?$/.test(raw)) {
    return new Date(`${raw.replace(" ", "T")}Z`);
  }
  if (/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}(?::\d{2}(?:\.\d+)?)?$/.test(raw)) {
    return new Date(`${raw}+08:00`);
  }
  const parsed = new Date(raw);
  return Number.isNaN(parsed.getTime()) ? null : parsed;
}

export function formatBeijingDate(value: string | Date | null | undefined, fallback = "—") {
  const date = value instanceof Date ? value : parseAppDateTime(value);
  if (!date || Number.isNaN(date.getTime())) return fallback;
  return dateFormatter.format(date).replaceAll("/", "-");
}

export function formatBeijingDateTime(value: string | Date | null | undefined, fallback = "—") {
  const date = value instanceof Date ? value : parseAppDateTime(value);
  if (!date || Number.isNaN(date.getTime())) return fallback;
  return dateTimeFormatter.format(date).replaceAll("/", "-");
}

export function formatBeijingTime(value: string | Date | null | undefined, fallback = "—") {
  const date = value instanceof Date ? value : parseAppDateTime(value);
  if (!date || Number.isNaN(date.getTime())) return fallback;
  return timeFormatter.format(date);
}

export function beijingToday(date = new Date()) {
  const value = parts(date);
  return `${value.year}-${value.month}-${value.day}`;
}

export function beijingCurrentYear(date = new Date()) {
  return Number(parts(date).year);
}


export function beijingNowIso(date = new Date()) {
  const value = parts(date);
  return `${value.year}-${value.month}-${value.day}T${value.hour}:${value.minute}:${value.second}+08:00`;
}

export function beijingDateLabel(date = new Date()) {
  return new Intl.DateTimeFormat("zh-CN", {
    timeZone: BEIJING_TIME_ZONE,
    month: "long",
    day: "numeric",
    weekday: "long",
  }).format(date);
}

export function daysUntilBeijing(targetDate: string, now = new Date()) {
  const target = parseAppDateTime(targetDate);
  const today = parseAppDateTime(beijingToday(now));
  if (!target || !today) return 0;
  return Math.max(0, Math.ceil((target.getTime() - today.getTime()) / 86_400_000));
}
