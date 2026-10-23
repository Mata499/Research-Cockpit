import type { MailRuntimeSettings } from "../types";

type QuietHoursSettings = Pick<
  MailRuntimeSettings,
  "notificationQuietHoursEnabled" | "notificationQuietHoursStart" | "notificationQuietHoursEnd"
>;

export function notificationClockMinutes(value: string): number | null {
  const match = /^(\d{2}):(\d{2})$/.exec(value.trim());
  if (!match) return null;
  const hour = Number(match[1]);
  const minute = Number(match[2]);
  if (!Number.isInteger(hour) || !Number.isInteger(minute) || hour < 0 || hour > 23 || minute < 0 || minute > 59) return null;
  return hour * 60 + minute;
}

export function mailQuietHoursActive(settings: QuietHoursSettings, now = new Date()): boolean {
  if (!settings.notificationQuietHoursEnabled) return false;
  const start = notificationClockMinutes(settings.notificationQuietHoursStart);
  const end = notificationClockMinutes(settings.notificationQuietHoursEnd);
  if (start === null || end === null) return false;
  const current = now.getHours() * 60 + now.getMinutes();
  if (start === end) return true;
  if (start < end) return current >= start && current < end;
  return current >= start || current < end;
}
