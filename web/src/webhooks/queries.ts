/** react-query options of the webhook pages (task 9.2). After a change invalidate `webhookKeys.all`. */
import { queryOptions } from "@tanstack/react-query";
import { webhooks } from "../api";

export const webhookKeys = {
  all: ["webhooks"] as const,
  list: () => ["webhooks", "list"] as const,
  one: (key: string) => ["webhooks", "one", key] as const,
  log: (key?: string) => ["webhooks", "log", key ?? null] as const,
};

export const webhookList = () => queryOptions({ queryKey: webhookKeys.list(), queryFn: ({ signal }) => webhooks.list(signal) });
export const webhookOne = (key: string) => queryOptions({ queryKey: webhookKeys.one(key), queryFn: ({ signal }) => webhooks.get(key, signal) });
export const webhookLog = (key?: string) => queryOptions({ queryKey: webhookKeys.log(key), queryFn: ({ signal }) => webhooks.troubleshooting(key, signal) });
