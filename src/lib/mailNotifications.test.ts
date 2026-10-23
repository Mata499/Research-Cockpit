import { describe, expect, it } from "vitest";
import { mailQuietHoursActive, notificationClockMinutes } from "./mailNotifications";

describe("mail notification quiet hours", () => {
  it("parses HH:MM values strictly", () => {
    expect(notificationClockMinutes("22:30")).toBe(22 * 60 + 30);
    expect(notificationClockMinutes("7:30")).toBeNull();
    expect(notificationClockMinutes("24:00")).toBeNull();
  });

  it("supports overnight quiet hours", () => {
    const settings = {
      notificationQuietHoursEnabled: true,
      notificationQuietHoursStart: "22:00",
      notificationQuietHoursEnd: "08:00",
    };
    expect(mailQuietHoursActive(settings, new Date(2026, 7, 24, 23, 0))).toBe(true);
    expect(mailQuietHoursActive(settings, new Date(2026, 7, 24, 7, 59))).toBe(true);
    expect(mailQuietHoursActive(settings, new Date(2026, 7, 24, 8, 0))).toBe(false);
    expect(mailQuietHoursActive(settings, new Date(2026, 7, 24, 12, 0))).toBe(false);
  });

  it("treats equal start and end as all-day quiet", () => {
    const settings = {
      notificationQuietHoursEnabled: true,
      notificationQuietHoursStart: "00:00",
      notificationQuietHoursEnd: "00:00",
    };
    expect(mailQuietHoursActive(settings, new Date(2026, 7, 24, 12, 0))).toBe(true);
  });
});
