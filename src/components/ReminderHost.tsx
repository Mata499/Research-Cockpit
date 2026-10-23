import { useEffect, useRef } from "react";
import { useNavigate } from "react-router";
import { listen } from "@tauri-apps/api/event";
import {
  isPermissionGranted,
  onAction,
  registerActionTypes,
  requestPermission,
  sendNotification,
} from "@tauri-apps/plugin-notification";
import { command, inTauri } from "../lib/backend";
import { mailQuietHoursActive } from "../lib/mailNotifications";
import type { DueReminder, MailRuntimeSettings } from "../types";

const POLL_INTERVAL_MS = 60_000;
const OPEN_ACTION_TYPE = "grc-open";

export function ReminderHost() {
  const runningRef = useRef(false);
  const permissionPromptAttemptedRef = useRef(false);
  const deliveredSessionRef = useRef(new Set<string>());
  const navigate = useNavigate();

  useEffect(() => {
    if (!inTauri()) return;
    let cancelled = false;
    let actionListener: Awaited<ReturnType<typeof onAction>> | null = null;
    let syncUnlisten: (() => void) | null = null;

    const installActions = async () => {
      try {
        await registerActionTypes([
          {
            id: OPEN_ACTION_TYPE,
            actions: [{ id: "open", title: "打开", foreground: true }],
          },
        ]);
        const listener = await onAction((notification) => {
          const routed = notification as { data?: Record<string, string> };
          const path = routed.data?.actionPath;
          if (path) navigate(path);
        });
        if (cancelled) {
          await listener.unregister();
          return;
        }
        actionListener = listener;
      } catch (error) {
        console.warn("Notification action registration failed", error);
      }
    };

    const resolvePermission = async () => {
      let granted = await isPermissionGranted();
      if (!granted && !permissionPromptAttemptedRef.current) {
        permissionPromptAttemptedRef.current = true;
        granted = (await requestPermission()) === "granted";
      }
      return granted;
    };

    const acknowledgeDelivered = async (ids: string[]) => {
      if (!ids.length || cancelled) return;
      try {
        await command<number>("notifications_mark_delivered", { ids });
        for (const id of ids) deliveredSessionRef.current.delete(id);
      } catch (error) {
        // Keep successfully displayed notification IDs in memory so an ACK retry
        // does not show the same Windows notification again during this session.
        console.warn("Notification delivery acknowledgement failed", error);
      }
    };

    const poll = async () => {
      if (runningRef.current || cancelled) return;
      runningRef.current = true;
      try {
        const reminders = await command<DueReminder[]>("reminders_due");
        if (reminders.length === 0 || cancelled) return;

        // reminders_due also creates the durable in-app notification record.
        // Refresh the notification panel even when Windows notifications are unavailable.
        window.dispatchEvent(new CustomEvent("notifications:changed"));

        let deliverableReminders = reminders;
        const mailReminders = reminders.filter((item) => item.category === "mail");
        if (mailReminders.length > 0) {
          try {
            const mailSettings = await command<MailRuntimeSettings>("mail_settings_get");
            if (mailQuietHoursActive(mailSettings)) {
              const suppressedIds = mailReminders.map((item) => item.notificationId);
              await acknowledgeDelivered(suppressedIds);
              const suppressed = new Set(suppressedIds);
              deliverableReminders = reminders.filter((item) => !suppressed.has(item.notificationId));
            }
          } catch (error) {
            console.warn("Mail notification quiet-hours check failed", error);
          }
        }
        if (deliverableReminders.length === 0 || cancelled) return;

        const granted = await resolvePermission();
        if (!granted || cancelled) return;

        const deliveredIds: string[] = [];
        for (const reminder of deliverableReminders) {
          if (cancelled) return;
          if (deliveredSessionRef.current.has(reminder.notificationId)) {
            deliveredIds.push(reminder.notificationId);
            continue;
          }
          const notification = {
            title: reminder.title,
            body: reminder.body,
            actionTypeId: OPEN_ACTION_TYPE,
            autoCancel: true,
            data: { actionPath: reminder.actionPath ?? "" },
          } as Parameters<typeof sendNotification>[0];
          try {
            await sendNotification(notification);
            deliveredSessionRef.current.add(reminder.notificationId);
            deliveredIds.push(reminder.notificationId);
          } catch (error) {
            console.warn(`Notification delivery failed: ${reminder.notificationId}`, error);
          }
        }
        await acknowledgeDelivered(deliveredIds);
      } catch (error) {
        console.warn("Reminder polling failed", error);
      } finally {
        runningRef.current = false;
      }
    };

    void installActions();
    void listen("mail-background-sync-finished", () => void poll())
      .then((unlisten) => {
        if (cancelled) {
          unlisten();
          return;
        }
        syncUnlisten = unlisten;
      })
      .catch((error) => console.warn("Mail notification sync listener failed", error));
    void poll();
    const timer = window.setInterval(() => void poll(), POLL_INTERVAL_MS);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
      syncUnlisten?.();
      if (actionListener) void actionListener.unregister();
    };
  }, [navigate]);

  return null;
}
